mod client;
use crate::{
	config::{Prepared, authority},
	net::{Network, check_forward_target},
};
use anyhow::{Context, Result, bail, ensure};
use aws_lc_rs::agreement;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use beam_core::{
	reality::{RealityAuthConfig, RealityClientConfig, authenticate},
	tls::{
		ClientHello, MAX_CLIENT_HELLO_RECORDS, MAX_RECORD_LEN, TlsStream, client_hello_message_len,
	},
};
use ring::hmac;
use serde::Deserialize;
use std::{
	collections::{HashSet, VecDeque},
	net::SocketAddr,
	sync::{Arc, Mutex},
	time::{Duration, Instant},
};
use tokio::{
	io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional},
	net::TcpStream,
	time::{timeout, timeout_at},
};
use tokio_rustls::rustls::{
	self, ClientConnection, ServerConnection,
	pki_types::{DnsName, PrivatePkcs8KeyDer},
	sign::{CertifiedKey, SigningKey, SingleCertAndKey},
};
use zeroize::Zeroizing;

const FALLBACK_IDLE: Duration = Duration::from_secs(60);
const MAX_FALLBACKS: usize = 64;
const CLOCK_WINDOW: Duration = Duration::from_secs(60);
const MAX_REPLAYS: usize = 65536;

#[derive(Clone, Deserialize)]
#[serde(try_from = "String")]
struct Key(Zeroizing<[u8; 32]>);

impl std::hash::Hash for Key {
	fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
		self.0.hash(state)
	}
}
impl TryFrom<String> for Key {
	type Error = &'static str;
	fn try_from(value: String) -> Result<Self, Self::Error> {
		let value = Zeroizing::new(value);
		let mut key = Zeroizing::new([0u8; 32]);
		if value.len() != 43
			|| URL_SAFE_NO_PAD
				.decode_slice(value.as_bytes(), &mut *key)
				.ok()
				!= Some(32)
			|| *key == [0; 32]
		{
			return Err("expected a nonzero REALITY key (32 bytes, unpadded base64url)");
		}
		Ok(Self(key))
	}
}

#[derive(Clone, Deserialize, Hash)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Outbound {
	public_key: Key,
	short_id: String,
	#[serde(skip)]
	cfg: Prepared<Arc<RealityClientConfig>>,
}

impl Outbound {
	pub(super) fn validate(&self, name: &str) -> Result<()> {
		let cfg = RealityClientConfig::new(*self.public_key.0, &self.short_id, name)?;
		let _ = self.cfg.set(Arc::new(cfg));
		Ok(())
	}
	pub(super) fn connect(&self) -> Result<ClientConnection> {
		client::connect(self.cfg.get().context("missing REALITY config")?)
	}
}

#[derive(Clone, Deserialize, Hash)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Inbound {
	private_key: Key,
	server_name: String,
	short_id: String,
	target: String,
	#[serde(skip)]
	state: Prepared<Arc<State>>,
}

struct State {
	key: agreement::PrivateKey,
	id: [u8; 8],
	target: (String, u16),
	listen: SocketAddr,
	fallbacks: Mutex<HashSet<[u8; 32]>>,
	recent: Mutex<Recent>,
}

#[derive(Default)]
struct Recent {
	queue: VecDeque<(Instant, [u8; 32])>,
	ids: HashSet<[u8; 32]>,
}
impl Recent {
	fn admit(&mut self, now: Instant, session: [u8; 32]) -> bool {
		while self.queue.front().is_some_and(|(t, _)| {
			now.duration_since(*t) > CLOCK_WINDOW * 2 + Duration::from_secs(1)
		}) {
			if let Some((_, id)) = self.queue.pop_front() {
				self.ids.remove(&id);
			}
		}
		if self.ids.len() >= MAX_REPLAYS || !self.ids.insert(session) {
			return false;
		}
		self.queue.push_back((now, session));
		true
	}
}

pub(super) enum Session {
	Authorized(Box<TlsStream>),
	Fallback(Fallback),
}

pub(super) struct Fallback {
	io: TcpStream,
	prefix: Vec<u8>,
	state: Arc<State>,
	hello: [u8; 32],
}
impl Drop for Fallback {
	fn drop(&mut self) {
		self.state.fallbacks.lock().unwrap().remove(&self.hello);
	}
}

impl Fallback {
	pub(super) async fn relay(mut self, net: Arc<Network>) -> Result<()> {
		let (host, port) = &self.state.target;
		let mut target =
			timeout(FALLBACK_IDLE, net.fallback(host, *port, self.state.listen)).await??;
		timeout(FALLBACK_IDLE, target.write_all(&self.prefix)).await??;
		copy_while_active(&mut self.io, &mut target, FALLBACK_IDLE).await
	}
}

async fn copy_while_active(a: impl crate::Io, b: impl crate::Io, idle: Duration) -> Result<()> {
	use tokio::time::Instant;
	use tokio_util::io::{InspectReader, InspectWriter};
	let active = Mutex::new(Instant::now());
	let progress = |bytes: &[u8]| {
		if !bytes.is_empty() {
			*active.lock().unwrap() = Instant::now();
		}
	};
	let mut left = InspectWriter::new(InspectReader::new(a, progress), progress);
	let mut right = InspectWriter::new(InspectReader::new(b, progress), progress);
	let transfer = copy_bidirectional(&mut left, &mut right);
	tokio::pin!(transfer);
	loop {
		let deadline = *active.lock().unwrap() + idle;
		if let Ok(done) = timeout_at(deadline, transfer.as_mut()).await {
			done?;
			return Ok(());
		}
		ensure!(
			active.lock().unwrap().elapsed() < idle,
			"REALITY site idle timeout"
		);
	}
}

impl Inbound {
	pub(super) fn validate(&self, listen: SocketAddr) -> Result<()> {
		DnsName::try_from(self.server_name.as_str())?;
		ensure!(
			(2..=16).contains(&self.short_id.len()) && self.short_id.len().is_multiple_of(2),
			"invalid REALITY shortId"
		);
		let mut id = [0; 8];
		base16ct::mixed::decode(self.short_id.as_bytes(), &mut id[..self.short_id.len() / 2])
			.map_err(|_| anyhow::anyhow!("invalid REALITY shortId"))?;
		let target = authority(&self.target)?;
		if target.1 == listen.port() {
			let host = target.0.trim_end_matches('.');
			if host.eq_ignore_ascii_case("localhost") {
				ensure!(
					!(listen.ip().is_unspecified() || listen.ip().to_canonical().is_loopback()),
					"REALITY target points to own listener"
				);
			} else if let Ok(ip) = host.parse() {
				check_forward_target(listen, &[ip])?;
			}
		}
		let key = agreement::PrivateKey::from_private_key(&agreement::X25519, &*self.private_key.0)
			.map_err(|_| anyhow::anyhow!("invalid REALITY private key"))?;
		let _ = self.state.set(Arc::new(State {
			key,
			id,
			target,
			listen,
			fallbacks: Mutex::default(),
			recent: Default::default(),
		}));
		Ok(())
	}

	pub(super) async fn accept(&self, mut socket: TcpStream) -> Result<Option<Session>> {
		let state = self.state.get().context("missing REALITY config")?;
		let (wire, assembled) = read_hello(&mut socket).await?;
		let hello = ClientHello::parse(&assembled)?;
		ensure!(
			hello.server_name == Some(&self.server_name),
			"unrecognized REALITY server name"
		);
		let cfg = RealityAuthConfig {
			static_key: &state.key,
			short_ids: std::slice::from_ref(&state.id),
			server_names: std::slice::from_ref(&self.server_name),
			min_client_version: [0; 3],
			max_client_version: [255; 3],
			max_time_diff: Some(CLOCK_WINDOW),
		};
		let Ok(auth) = authenticate(&hello, &cfg) else {
			// Удалённый DNS или NAT могут вернуть пересланное соединение обратно
			// на этот вход. Не пересылаем повторно тот же активный ClientHello.
			let mut active = state.fallbacks.lock().unwrap();
			ensure!(
				active.len() < MAX_FALLBACKS && active.insert(hello.random),
				"recursive REALITY fallback or too many site connections"
			);
			return Ok(Some(Session::Fallback(Fallback {
				io: socket,
				prefix: wire,
				state: state.clone(),
				hello: hello.random,
			})));
		};
		ensure!(
			state
				.recent
				.lock()
				.unwrap()
				.admit(Instant::now(), auth.session_id),
			"repeated REALITY hello or replay cache full"
		);
		let conn = server(&auth.auth_key)?;
		let io = TlsStream::accept(socket, conn, wire).await?;
		Ok(Some(Session::Authorized(Box::new(io))))
	}
}

async fn read_hello(
	socket: &mut (impl tokio::io::AsyncRead + Unpin),
) -> Result<(Vec<u8>, Vec<u8>)> {
	let mut wire = Vec::new();
	let mut joined = vec![22, 3, 3, 0, 0];
	for _ in 0..MAX_CLIENT_HELLO_RECORDS {
		let mut header = [0; 5];
		socket.read_exact(&mut header).await?;
		let n = usize::from(u16::from_be_bytes([header[3], header[4]]));
		ensure!(
			matches!(header, [22, 3, 1 | 3, _, _])
				&& n > 0
				&& n + joined.len() <= MAX_RECORD_LEN + 5,
			"invalid REALITY handshake record"
		);
		wire.extend_from_slice(&header);
		let start = wire.len();
		wire.resize(start + n, 0);
		socket.read_exact(&mut wire[start..]).await?;
		joined.extend_from_slice(&wire[start..]);
		let length = joined.len() - 5;
		if length >= 4 && length >= client_hello_message_len(&joined[5..])? {
			joined[3..5].copy_from_slice(&u16::try_from(length)?.to_be_bytes());
			return Ok((wire, joined));
		}
	}
	bail!("too many REALITY handshake records")
}

// В REALITY временная привязка ключа к сессии проверяется по HMAC.
// Подпись самого рукопожатия TLS выполняет провайдер rustls.
struct Identity<'a> {
	keys: &'a rcgen::KeyPair,
	auth: &'a [u8; 32],
}
impl rcgen::PublicKeyData for Identity<'_> {
	fn der_bytes(&self) -> &[u8] {
		self.keys.public_key_raw()
	}
	fn algorithm(&self) -> &'static rcgen::SignatureAlgorithm {
		&rcgen::PKCS_ED25519
	}
}
impl rcgen::SigningKey for Identity<'_> {
	fn sign(&self, _: &[u8]) -> Result<Vec<u8>, rcgen::Error> {
		let mac = hmac::Key::new(hmac::HMAC_SHA512, self.auth);
		Ok(hmac::sign(&mac, self.keys.public_key_raw())
			.as_ref()
			.to_vec())
	}
}

// Для уже авторизованного REALITY-соединения тип ключа задан протоколом.
// В списке TLS-алгоритмов сторонних клиентов Ed25519 может отсутствовать.
#[derive(Debug)]
struct SessionSigner(Arc<dyn SigningKey>);
impl SigningKey for SessionSigner {
	fn choose_scheme(
		&self,
		_: &[rustls::SignatureScheme],
	) -> Option<Box<dyn rustls::sign::Signer>> {
		self.0.choose_scheme(&[rustls::SignatureScheme::ED25519])
	}
	fn algorithm(&self) -> rustls::SignatureAlgorithm {
		self.0.algorithm()
	}
	fn public_key(&self) -> Option<rustls::pki_types::SubjectPublicKeyInfoDer<'_>> {
		self.0.public_key()
	}
}

fn server(auth: &[u8; 32]) -> Result<ServerConnection> {
	let keys = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519)?;
	let cert = rcgen::CertificateParams::new(Vec::<String>::new())?
		.self_signed(&Identity { keys: &keys, auth })?;
	let private = PrivatePkcs8KeyDer::from(keys.serialize_der());
	let signer: Arc<dyn SigningKey> = rustls::crypto::aws_lc_rs::sign::any_eddsa_type(&private)?;
	let identity = CertifiedKey::new(vec![cert.der().clone()], Arc::new(SessionSigner(signer)));
	let mut cfg = rustls::ServerConfig::builder_with_provider(crate::provider())
		.with_protocol_versions(&[&rustls::version::TLS13])?
		.with_no_client_auth()
		.with_cert_resolver(Arc::new(SingleCertAndKey::from(identity)));
	cfg.send_tls13_tickets = 0;
	cfg.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
	Ok(ServerConnection::new(Arc::new(cfg))?)
}

#[cfg(test)]
mod tests {
	use super::*;
	use tokio::net::TcpListener;

	fn pair() -> Result<(Inbound, Outbound)> {
		let mut private = Zeroizing::new([0; 32]);
		aws_lc_rs::rand::fill(&mut *private).unwrap();
		let key = agreement::PrivateKey::from_private_key(&agreement::X25519, &*private).unwrap();
		let public = key.compute_public_key().unwrap();
		let server = Inbound {
			private_key: Key(private),
			server_name: "service.test".into(),
			short_id: "0011aa22".into(),
			target: "127.0.0.1:8443".into(),
			state: Prepared::default(),
		};
		let client = Outbound {
			public_key: Key(Zeroizing::new(public.as_ref().try_into()?)),
			short_id: server.short_id.clone(),
			cfg: Prepared::default(),
		};
		Ok((server, client))
	}

	fn record(client: &Outbound) -> Result<Vec<u8>> {
		let mut conn = client.connect()?;
		let mut record = Vec::new();
		while conn.wants_write() {
			assert!(conn.write_tls(&mut record)? > 0);
		}
		Ok(record)
	}

	#[tokio::test]
	async fn fresh_offers_are_bound_to_server_and_session() -> Result<()> {
		let (inbound, outbound) = pair()?;
		inbound.validate("127.0.0.1:443".parse()?)?;
		outbound.validate(&inbound.server_name)?;
		let state = inbound.state.get().unwrap();
		let names = [inbound.server_name.clone()];
		let cfg = RealityAuthConfig {
			static_key: &state.key,
			short_ids: std::slice::from_ref(&state.id),
			server_names: &names,
			min_client_version: [0; 3],
			max_client_version: [255; 3],
			max_time_diff: Some(CLOCK_WINDOW),
		};
		let wire = record(&outbound)?;
		let next = record(&outbound)?;
		let auth = authenticate(&ClientHello::parse(&wire)?, &cfg)?;
		let other = authenticate(&ClientHello::parse(&next)?, &cfg)?;
		assert_ne!(auth.session_id, other.session_id);
		let now = Instant::now();
		let mut seen = Recent::default();
		assert!(seen.admit(now, auth.session_id));
		assert!(!seen.admit(now, auth.session_id));
		assert!(seen.admit(now, other.session_id));
		assert!(seen.admit(now + CLOCK_WINDOW * 2 + Duration::from_secs(2), [0; 32]));
		assert_eq!(seen.ids.len(), 1);
		let mut chunks = Vec::new();
		for piece in [&wire[5..7], &wire[7..128], &wire[128..]] {
			chunks.extend_from_slice(&wire[..3]);
			chunks.extend_from_slice(&(piece.len() as u16).to_be_bytes());
			chunks.extend_from_slice(piece);
		}
		let mut data = chunks.as_slice();
		let (original, assembled) = read_hello(&mut data).await?;
		assert!(data.is_empty() && original == chunks);
		assert_eq!(
			authenticate(&ClientHello::parse(&assembled)?, &cfg)?.session_id,
			auth.session_id
		);
		for invalid in [
			vec![22, 3, 3, 0, 0],
			vec![22, 3, 3, 255, 255],
			vec![23, 3, 3, 0, 1, 1],
			wire[..19].to_vec(),
		] {
			assert!(read_hello(&mut invalid.as_slice()).await.is_err());
		}
		Ok(())
	}

	#[tokio::test]
	async fn wrong_id_key_or_name_cannot_open_an_authenticated_stream() -> Result<()> {
		let (server, client) = pair()?;
		let (_, other) = pair()?;
		let addr = TcpListener::bind("127.0.0.1:0").await?;
		server.validate(addr.local_addr()?)?;
		let mut bad_id = client.clone();
		bad_id.short_id = "ff".into();
		for (c, name, fallback) in [
			(client, "other.test", false),
			(other, "service.test", true),
			(bad_id, "service.test", true),
		] {
			c.validate(name)?;
			let mut socket = TcpStream::connect(addr.local_addr()?).await?;
			socket.write_all(&record(&c)?).await?;
			let res = server.accept(addr.accept().await?.0).await;
			if fallback {
				assert!(matches!(res, Ok(Some(Session::Fallback(_)))))
			} else {
				assert!(res.is_err())
			}
		}
		Ok(())
	}

	#[tokio::test(start_paused = true)]
	async fn fallback_idle_timer_tracks_both_directions() -> Result<()> {
		use tokio::time::advance;
		let (mut client, left) = tokio::io::duplex(16);
		let (mut site, right) = tokio::io::duplex(16);
		let relay = tokio::spawn(copy_while_active(left, right, FALLBACK_IDLE));
		for n in 0..4 {
			if n % 2 == 0 {
				client.write_u8(n).await?;
				assert_eq!(site.read_u8().await?, n);
			} else {
				site.write_u8(n).await?;
				assert_eq!(client.read_u8().await?, n);
			}
			advance(Duration::from_secs(50)).await;
			tokio::task::yield_now().await;
			assert!(!relay.is_finished());
		}
		advance(Duration::from_secs(11)).await;
		assert!(
			relay
				.await?
				.unwrap_err()
				.to_string()
				.contains("idle timeout")
		);
		Ok(())
	}

	#[tokio::test]
	async fn returning_fallback_is_rejected_only_while_active() -> Result<()> {
		let (server, mut client) = pair()?;
		let listener = TcpListener::bind("127.0.0.1:0").await?;
		server.validate(listener.local_addr()?)?;
		client.short_id = "ff".into();
		client.validate(&server.server_name)?;
		let hello = record(&client)?;
		let attempt = || async {
			let mut stream = TcpStream::connect(listener.local_addr()?).await?;
			stream.write_all(&hello).await?;
			server.accept(listener.accept().await?.0).await
		};
		let first = attempt().await?;
		assert!(matches!(&first, Some(Session::Fallback(_))));
		assert!(attempt().await.is_err());
		drop(first);
		assert!(matches!(attempt().await?, Some(Session::Fallback(_))));
		Ok(())
	}
}
