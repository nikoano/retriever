mod pool;
mod server;
#[cfg(test)]
pub(crate) mod tests;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use russh::{
	ChannelOpenFailure, client,
	keys::{self, PrivateKey, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate},
};
use serde::{Deserialize, Deserializer};
use tokio::{io::copy_bidirectional, net::TcpStream, time::timeout};
use zeroize::Zeroizing;

pub use pool::Pool;
pub use server::{Server, serve};

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Ssh {
	pub host: String,
	#[serde(default, deserialize_with = "crate::config::supplied")]
	pub(crate) https_relay: Option<Box<crate::config::HttpsRelay>>,
	#[serde(
		rename = "turnRelay",
		default,
		deserialize_with = "crate::config::supplied"
	)]
	pub(crate) turn_relay: Option<Box<crate::turn::Relay>>,
	#[serde(default = "ssh_port")]
	pub port: u16,
	pub username: String,
	#[serde(default, deserialize_with = "supplied")]
	pub private_key: Option<PathBuf>,
	#[serde(default, deserialize_with = "supplied")]
	pub private_key_content: Option<Zeroizing<String>>,
	#[serde(default, deserialize_with = "supplied")]
	pub private_key_passphrase: Option<Zeroizing<String>>,
	#[serde(default)]
	pub agent: bool,
	#[serde(default, deserialize_with = "supplied")]
	pub known_hosts: Option<PathBuf>,
	#[serde(default, deserialize_with = "supplied")]
	pub known_hosts_content: Option<String>,
	#[serde(default, deserialize_with = "supplied")]
	pub server_host_key: Option<String>,
	#[serde(default)]
	pub pool: Limits,
	#[serde(default)]
	pub reverse: Vec<Reverse>,
}

impl std::hash::Hash for Ssh {
	fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
		let Self {
			host,
			https_relay,
			turn_relay,
			port,
			username,
			private_key,
			private_key_content,
			private_key_passphrase,
			agent,
			known_hosts,
			known_hosts_content,
			server_host_key,
			pool,
			reverse,
		} = self;
		https_relay.hash(state);
		turn_relay.hash(state);
		(
			host,
			port,
			username,
			private_key,
			private_key_content.as_deref(),
			private_key_passphrase.as_deref(),
			agent,
			known_hosts,
			known_hosts_content,
			server_host_key,
			pool,
			reverse,
		)
			.hash(state)
	}
}

// Явный null не должен включать поиск в домашнем каталоге.
fn supplied<'de, D: Deserializer<'de>, T: From<String>>(d: D) -> Result<Option<T>, D::Error> {
	String::deserialize(d)
		.map(|s| Some(T::from(s)))
		.map_err(|_| serde::de::Error::custom("SSH key settings must be strings"))
}

fn key_text<'a>(
	path: Option<&Path>,
	content: Option<&'a str>,
	field: &str,
) -> Result<std::borrow::Cow<'a, str>> {
	match (path, content) {
		(Some(path), None) => {
			ensure!(!path.as_os_str().is_empty(), "empty SSH {field}");
			Ok(std::fs::read_to_string(path)
				.with_context(|| format!("reading SSH {field}"))?
				.into())
		}
		(None, Some(text)) => {
			ensure!(!text.trim().is_empty(), "empty SSH {field}Content");
			Ok(text.into())
		}
		_ => anyhow::bail!("set exactly one of SSH {field} and {field}Content"),
	}
}

fn secret_key(
	path: Option<&Path>,
	content: Option<&Zeroizing<String>>,
	field: &str,
	passphrase: Option<&str>,
) -> Result<PrivateKey> {
	let text = key_text(path, content.map(|s| s.as_str()), field)?;
	let decode = |key: &str| {
		keys::decode_secret_key(key, passphrase).map_err(|_| {
			anyhow::anyhow!("invalid SSH {field}: check private key format and passphrase")
		})
	};
	match text {
		std::borrow::Cow::Owned(key) => decode(&Zeroizing::new(key)),
		std::borrow::Cow::Borrowed(key) => decode(key),
	}
}

impl Ssh {
	pub(crate) fn validate_options(&self) -> Result<()> {
		ensure!(
			!self.agent
				|| (self.private_key.is_none()
					&& self.private_key_content.is_none()
					&& self.private_key_passphrase.is_none()),
			"SSH agent conflicts with private key settings"
		);
		let p = &self.pool;
		ensure!(
			!self.username.is_empty() && !self.host.is_empty() && self.port != 0,
			"SSH requires host, port and username"
		);
		ensure!(
			p.max_connections > 0 && p.min_connections <= p.max_connections,
			"invalid SSH connection limits"
		);
		ensure!(
			p.target_channels_per_connection > 0
				&& p.target_channels_per_connection <= p.max_channels_per_connection
				&& p.max_channels_per_connection <= tokio::sync::Semaphore::MAX_PERMITS,
			"invalid SSH channel limits"
		);
		ensure!(
			p.max_queue > 0
				&& p.max_queue <= tokio::sync::Semaphore::MAX_PERMITS
				&& p.max_concurrent_handshakes > 0
				&& !p.timeout.is_zero(),
			"invalid SSH queue, handshake limit or timeout"
		);
		for (i, reverse) in self.reverse.iter().enumerate() {
			ensure!(
				reverse.listen.port() != 0
					&& !self.reverse[..i]
						.iter()
						.any(|r| r.listen.port() == reverse.listen.port()),
				"SSH reverse ports must be unique and nonzero"
			);
			crate::config::authority(&reverse.target)
				.context("invalid reverse target, expected host:port")?;
		}
		Ok(())
	}

	fn trusted_keys(&self) -> Result<Vec<PublicKey>> {
		if let Some(pin) = &self.server_host_key {
			ensure!(
				self.known_hosts.is_none() && self.known_hosts_content.is_none(),
				"serverHostKey conflicts with knownHosts and knownHostsContent"
			);
			let key = pin.trim();
			ensure!(
				!key.is_empty() && !key.contains(['\n', '\r']),
				"expected one SSH serverHostKey"
			);
			return Ok(vec![
				PublicKey::from_openssh(key)
					.map_err(|_| anyhow::anyhow!("invalid SSH serverHostKey"))?,
			]);
		}
		let default;
		let path = if self.known_hosts.is_none() && self.known_hosts_content.is_none() {
			default = std::env::home_dir()
				.filter(|dir| dir.is_absolute())
				.context("no home directory: set knownHosts, knownHostsContent or serverHostKey")?
				.join(".ssh/known_hosts");
			Some(default.as_path())
		} else {
			self.known_hosts.as_deref()
		};
		let hosts = key_text(path, self.known_hosts_content.as_deref(), "knownHosts")?;
		let verified = known_host_keys(&hosts, &self.host, self.port)?;
		ensure!(
			!verified.is_empty(),
			"no trusted key for {}:{} in knownHosts",
			self.host,
			self.port
		);
		Ok(verified)
	}
}

// Путь и текст known_hosts проходят одну и ту же проверку без промежуточного файла.
fn known_host_keys(hosts: &str, host: &str, port: u16) -> Result<Vec<PublicKey>> {
	use keys::ssh_key::known_hosts::{Entry, HostPatterns};
	let target = if port == 22 {
		host.to_owned()
	} else {
		format!("[{host}]:{port}")
	};
	let mut trusted = Vec::new();
	for (i, line) in hosts.lines().enumerate() {
		let line = line.trim_start_matches('\u{feff}').trim();
		if line.is_empty() || line.starts_with('#') {
			continue;
		}
		let names = line.split_whitespace().next().unwrap_or_default();
		if names.starts_with('@') {
			let marker = match names {
				"@revoked" | "@cert-authority" => names,
				_ => "unknown",
			};
			anyhow::bail!(
				"unsupported SSH knownHosts marker {marker} on line {}. Use a dedicated file of trusted public keys",
				i + 1
			);
		}
		let invalid = || anyhow::anyhow!("invalid SSH knownHosts entry on line {}", i + 1);
		let matches = match names.parse::<HostPatterns>().map_err(|_| invalid())? {
			HostPatterns::Patterns(names) => names.contains(&target),
			HostPatterns::HashedName { salt, hash } => {
				// Формат |1| из ssh-keygen -H.
				let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &salt);
				ring::hmac::verify(&key, target.as_bytes(), &hash).is_ok()
			}
		};
		if matches {
			let entry = line.parse::<Entry>().map_err(|_| invalid())?;
			trusted.push(PublicKey::from(entry));
		}
	}
	Ok(trusted)
}

// Первый контакт заканчивается до аутентификации. Мастер сохраняет полученный ключ в черновике.
pub async fn inspect_host(host: &str, port: u16) -> Result<(String, String)> {
	struct Inspect(Option<tokio::sync::oneshot::Sender<PublicKey>>);
	impl client::Handler for Inspect {
		type Error = anyhow::Error;
		async fn check_server_key(&mut self, received: &PublicKeyOrCertificate) -> Result<bool> {
			if let PublicKeyOrCertificate::PublicKey { key, .. } = received
				&& let Some(tx) = self.0.take()
			{
				let _ = tx.send(key.clone());
			}
			Ok(false)
		}
	}
	ensure!(
		port > 0 && !host.is_empty() && !host.chars().any(|c| c.is_control() || c.is_whitespace()),
		"Проверьте хост и порт SSH"
	);
	let (tx, rx) = tokio::sync::oneshot::channel();
	let _ = timeout(
		Duration::from_secs(12),
		client::connect(
			Arc::new(client::Config::default()),
			(host, port),
			Inspect(Some(tx)),
		),
	)
	.await
	.context("SSH timeout")?;
	let key = rx
		.await
		.context("Не удалось прочитать открытый ключ SSH-сервера")?;
	if let Some(home) = std::env::home_dir() {
		let file = home.join(".ssh/known_hosts");
		if file.try_exists()? {
			let known = known_host_keys(&std::fs::read_to_string(file)?, host, port)?;
			ensure!(
				known.is_empty() || known.iter().any(|p| p.key_data() == key.key_data()),
				"Ключ SSH не совпадает с known_hosts"
			);
		}
	}
	Ok((
		key.fingerprint(keys::HashAlg::Sha256).to_string(),
		key.to_openssh()?,
	))
}

pub(crate) fn ssh_port() -> u16 {
	2222
}

#[derive(Clone, Deserialize, Hash)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Reverse {
	pub listen: SocketAddr,
	pub target: String,
}

#[derive(Clone, Deserialize, Hash)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Limits {
	pub min_connections: usize,
	pub max_connections: usize,
	pub target_channels_per_connection: usize,
	pub max_channels_per_connection: usize,
	pub max_concurrent_handshakes: usize,
	pub max_queue: usize,
	#[serde(with = "awhile::serde")]
	pub idle_timeout: Duration,
	#[serde(with = "awhile::serde")]
	pub timeout: Duration,
}

impl Default for Limits {
	fn default() -> Self {
		Self {
			min_connections: 0,
			max_connections: 16,
			target_channels_per_connection: 8,
			max_channels_per_connection: 128,
			max_concurrent_handshakes: 2,
			max_queue: 256,
			idle_timeout: Duration::from_secs(300),
			timeout: Duration::from_secs(15),
		}
	}
}

struct Identity {
	shutdown: crate::net::Shutdown,
	pinned: Option<SocketAddr>,
	wake: Arc<tokio::sync::Notify>,
	cfg: Ssh,
	private_key: Option<Arc<PrivateKey>>,
	host_keys: Vec<PublicKey>,
}

impl Identity {
	fn load(mut cfg: Ssh, shutdown: crate::net::Shutdown) -> Result<Self> {
		cfg.validate_options()?;
		let private_key = if cfg.agent {
			None
		} else {
			Some(Arc::new(secret_key(
				cfg.private_key.as_deref(),
				cfg.private_key_content.take().as_ref(),
				"privateKey",
				cfg.private_key_passphrase
					.take()
					.as_ref()
					.map(|s| s.as_str()),
			)?))
		};
		let host_keys = cfg.trusted_keys()?;
		cfg.known_hosts_content = None;
		cfg.server_host_key = None;
		Ok(Self {
			shutdown,
			pinned: None,
			wake: Arc::default(),
			cfg,
			private_key,
			host_keys,
		})
	}

	async fn login(
		self: Arc<Self>,
		reverse: bool,
		link: Arc<pool::Link>,
	) -> Result<client::Handle<Client>> {
		let cfg = &self.cfg;
		let mut options = client::Config::default();
		options.nodelay = true;
		options.keepalive_interval = Some(Duration::from_secs(30));
		options.max_channels = cfg.pool.max_channels_per_connection;
		let handler = Client {
			link,
			identity: self.clone(),
			reverse,
		};
		let options = Arc::new(options);
		let mut session = if let Some(relay) = &cfg.turn_relay {
			let (io, lease) = relay.tracked_stream(self.pinned).await?;
			if let Some(lease) = lease {
				let _ = handler.link.turn_lease.set(lease);
			}
			client::connect_stream(options, io, handler).await?
		} else if let Some(relay) = &cfg.https_relay {
			let io = relay.connect(self.pinned, &cfg.host, cfg.port).await?;
			client::connect_stream(options, io, handler).await?
		} else if let Some(addr) = self.pinned {
			client::connect(options, addr, handler).await?
		} else {
			client::connect(options, (cfg.host.as_str(), cfg.port), handler).await?
		};
		let accepted = if let Some(private_key) = &self.private_key {
			let hash = if matches!(private_key.algorithm(), keys::Algorithm::Rsa { .. }) {
				session.best_supported_rsa_hash().await?.flatten()
			} else {
				None
			};
			let key = PrivateKeyWithHashAlg::new(private_key.clone(), hash);
			session
				.authenticate_publickey(&cfg.username, key)
				.await?
				.success()
		} else {
			// Агент подписывает запрос локально, на сервер его сокет не передаётся.
			use keys::agent::client::AgentClient;
			#[cfg(unix)]
			let mut agent = AgentClient::connect_env().await?;
			#[cfg(windows)]
			let mut agent = AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent").await?;
			let mut success = false;
			for identity in agent.request_identities().await? {
				let public = identity.public_key().into_owned();
				let hash = if matches!(public.algorithm(), keys::Algorithm::Rsa { .. }) {
					session.best_supported_rsa_hash().await?.flatten()
				} else {
					None
				};
				if session
					.authenticate_publickey_with(&cfg.username, public, hash, &mut agent)
					.await?
					.success()
				{
					success = true;
					break;
				}
			}
			success
		};
		ensure!(accepted, "SSH public key rejected");
		if reverse {
			for r in &cfg.reverse {
				session
					.tcpip_forward(r.listen.ip().to_string(), r.listen.port().into())
					.await
					.context("SSH remote port forwarding denied")?;
			}
		}
		Ok(session)
	}
}

struct Client {
	link: Arc<pool::Link>,
	identity: Arc<Identity>,
	reverse: bool,
}

impl client::Handler for Client {
	type Error = anyhow::Error;
	async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool> {
		Ok(matches!(key, PublicKeyOrCertificate::PublicKey{key,..}
			if self.identity.host_keys.iter().any(|trusted| trusted.key_data() == key.key_data())))
	}

	async fn server_channel_open_forwarded_tcpip(
		&mut self,
		channel: russh::Channel<client::Msg>,
		_address: &str,
		port: u32,
		_origin: &str,
		_origin_port: u32,
		reply: client::ChannelOpenHandle,
		_session: &mut client::Session,
	) -> Result<()> {
		let shutdown = &self.identity.shutdown;
		if shutdown.stop.is_cancelled() {
			return Ok(());
		}
		let cfg = &self.identity.cfg;
		// OpenSSH может вернуть конкретный IP вместо wildcard. Порты уникальны для одного выхода.
		let Some(rule) = cfg
			.reverse
			.iter()
			.find(|r| self.reverse && u32::from(r.listen.port()) == port)
		else {
			return Ok(());
		};
		let Ok(permit) = self.link.slots.clone().try_acquire_owned() else {
			reply.reject(ChannelOpenFailure::ResourceShortage).await;
			return Ok(());
		};
		let target = rule.target.clone();
		let link = self.link.clone();
		let wake = self.identity.wake.clone();
		let deadline = cfg.pool.timeout;
		shutdown.spawn(async move {
			if let Ok(Ok(mut socket)) = timeout(deadline, TcpStream::connect(target)).await {
				reply.accept().await;
				let _ =
					copy_bidirectional(&mut socket, &mut link.tracked(channel.into_stream())).await;
			} else {
				reply.reject(ChannelOpenFailure::ConnectFailed).await;
			}
			drop(permit);
			wake.notify_one();
		});
		Ok(())
	}
}
