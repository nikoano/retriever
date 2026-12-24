//! Адаптеры теста получают только локальные адреса. Автоматический тест не входит в звонки.
#[path = "../src/turn/test_server.rs"]
mod test_server;

use anyhow::{Context, Result, ensure};
use retriever_core::{
	BoxIo, credentials,
	engine::{self, Engine},
	meeting::{Client, Error, Provider, Session, Transport},
	profile,
};
use serde_json::{Value, json};
use std::{
	net::SocketAddr,
	sync::{
		Arc,
		atomic::{AtomicUsize, Ordering::Relaxed},
	},
	time::Duration,
};
use tokio::{net::UdpSocket, time::timeout};
use tokio_util::sync::CancellationToken;

fn provider() -> Arc<tokio_rustls::rustls::crypto::CryptoProvider> {
	Arc::new(tokio_rustls::rustls::crypto::aws_lc_rs::default_provider())
}

struct LocalMeeting {
	server: SocketAddr,
	next: std::sync::Mutex<Option<(SocketAddr, Transport)>>,
	untrusted: SocketAddr,
	transport: Transport,
	receiver: SocketAddr,
	invitation: &'static str,
	requests: AtomicUsize,
	ttl: AtomicUsize,
	ended: std::sync::Mutex<Option<CancellationToken>>,
}

#[async_trait::async_trait]
impl Client for LocalMeeting {
	async fn join(
		&self,
		invitation: &str,
		peer: SocketAddr,
		ended: CancellationToken,
	) -> Result<Session, Error> {
		if peer == self.receiver && invitation == "https://vk.com/call/join/untrusted" {
			return Session::new(
				self.untrusted,
				Transport::Tls,
				Some("turn.invalid"),
				"user".into(),
				"password".into(),
				Duration::from_secs(60),
			);
		}
		if peer != self.receiver || invitation != self.invitation {
			return Err(Error::Denied);
		}
		self.requests.fetch_add(1, Relaxed);
		*self.ended.lock().unwrap() = Some(ended);
		let (addr, transport) = self
			.next
			.lock()
			.unwrap()
			.unwrap_or((self.server, self.transport));
		Session::new(
			addr,
			transport,
			None,
			"user".into(),
			"password".into(),
			Duration::from_secs(self.ttl.load(Relaxed) as u64),
		)
	}
}

fn keys() -> Result<(String, String)> {
	let pair = credentials::turn_keypair()?;
	let mut fields = pair
		.lines()
		.map(|line| line.split_once('=').unwrap().1.to_owned());
	Ok((fields.next().unwrap(), fields.next().unwrap()))
}

async fn free_port() -> Result<SocketAddr> {
	Ok(UdpSocket::bind("127.0.0.1:0").await?.local_addr()?)
}

async fn roundtrip(
	provider: Provider,
	invitation: &'static str,
	transport: Transport,
	turn: &test_server::Server,
) -> Result<()> {
	let service = UdpSocket::bind("127.0.0.1:0").await?;
	let receiver = free_port().await?;
	let (server_secret, server_key) = keys()?;
	let (client_secret, client_key) = keys()?;
	let sink = json!({"listeners":[{"name":"vps","type":"turnServer","protocol":"udp",
		"listen":receiver, "target":service.local_addr()?, "privateKeyContent":server_secret,"publicKey":client_key}]});
	let remote = Engine::start(engine::document(&sink.to_string())?).await?;
	let listen = free_port().await?;
	let settings = json!({"provider":provider,"meetingLink":invitation,"peer":receiver,
		"privateKeyContent":client_secret,"publicKey":server_key});
	let local = |settings: &Value| {
		engine::document(&json!({"listeners":[{"name":"client","type":"turnUdp","listen":listen,"turnRelay":settings}]}).to_string())
	};
	let doc = local(&settings)?;
	engine::validate(&doc)?;
	let link = profile::export(&noyalib::to_value(
		&json!({"type":"socks5","address":"origin.invalid:1080","turnRelay":settings}),
	)?)?;
	ensure!(!link.label.contains(invitation) && !link.label.contains(&client_secret));
	ensure!(!profile::connection_available(&link.link)?);
	let err = Engine::start(doc.clone())
		.await
		.err()
		.context("missing adapter accepted")?;
	ensure!(format!("{err:#}").contains("meeting provider unavailable"));
	let dir = tempfile::tempdir()?;
	let untrusted = test_server::start_tls(dir.path()).await?;
	let client = Arc::new(LocalMeeting {
		untrusted: untrusted.addr,
		server: turn.addr,
		next: Default::default(),
		transport,
		receiver,
		invitation,
		requests: AtomicUsize::new(0),
		ttl: AtomicUsize::new(60),
		ended: Default::default(),
	});
	provider.install(client.clone())?;
	ensure!(provider.install(client.clone()).is_err());
	ensure!(profile::connection_available(&link.link)?);
	if provider == Provider::Vk {
		let mut invalid = settings.clone();
		invalid["meetingLink"] = json!("https://vk.com/call/join/untrusted");
		let result = engine::diagnose(&local(&invalid)?).await?;
		ensure!(result == ["client · TURN unavailable"]);
	}
	let mut denied = settings.clone();
	denied["peer"] = json!(free_port().await?);
	let reason = engine::diagnose(&local(&denied)?).await?;
	assert_eq!(
		reason,
		["client · TURN meeting does not permit this destination"]
	);
	let sender = Engine::start(doc).await?;
	assert_eq!(client.requests.load(Relaxed), 0);
	turn.impair(0, 3);
	for byte in 1..=2 {
		let app = UdpSocket::bind("127.0.0.1:0").await?;
		app.send_to(&[byte; 2400], listen).await?;
		let mut buf = [0; 2500];
		let (n, from) = service.recv_from(&mut buf).await?;
		assert_eq!(&buf[..n], &[byte; 2400]);
		service.send_to(&buf[..n], from).await?;
		let n = app.recv(&mut buf).await?;
		assert_eq!(&buf[..n], &[byte; 2400]);
	}
	client
		.ended
		.lock()
		.unwrap()
		.take()
		.context("missing termination handle")?
		.cancel();
	let late = UdpSocket::bind("127.0.0.1:0").await?;
	late.send_to(b"after hangup", listen).await?;
	assert!(
		timeout(Duration::from_millis(150), service.recv(&mut [0; 16]))
			.await
			.is_err()
	);
	assert_eq!(client.requests.load(Relaxed), 1);
	sender.stop().await?;
	remote.stop().await?;
	turn.impair(0, 0);
	tcp_session(&client, sink.clone(), &settings).await?;
	ssh_session(&client, sink.clone(), &settings).await?;
	vpn_session(&client, sink, &settings).await
}

#[tokio::test]
async fn meeting_api_routes_two_local_clients_without_an_issuer() -> Result<()> {
	retriever_core::init();
	timeout(Duration::from_secs(25), async {
		let udp = test_server::start().await?;
		roundtrip(
			Provider::Vk,
			"https://vk.com/call/join/test-invite",
			Transport::Udp,
			&udp,
		)
		.await?;
		let tcp = test_server::start_tcp().await?;
		roundtrip(
			Provider::Telemost,
			"https://telemost.yandex.ru/j/12345678901234",
			Transport::Tcp,
			&tcp,
		)
		.await?;
		Ok::<_, anyhow::Error>(())
	})
	.await?
}

async fn tcp_session(client: &LocalMeeting, mut sink: Value, settings: &Value) -> Result<()> {
	use tokio::{
		io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
		net::{TcpListener, TcpStream},
	};
	let service = TcpListener::bind("127.0.0.1:0").await?;
	sink["listeners"][0]["target"] = json!(service.local_addr()?);
	sink["listeners"][0]["protocol"] = json!("tcp");
	let remote = Engine::start(engine::document(&sink.to_string())?).await?;
	let listen = TcpListener::bind("127.0.0.1:0").await?.local_addr()?;
	let doc = engine::document(
		&json!({
			"tunnels":[{"listen":listen,"target":"site.invalid:443"}],
			"upstreams":[{"type":"http","address":"origin.invalid:8080","turnRelay":settings}]
		})
		.to_string(),
	)?;
	client.ttl.store(2, Relaxed);
	let before = client.requests.load(Relaxed);
	let sender = Engine::start(doc).await?;
	let exchange = async || -> Result<(TcpStream, TcpStream)> {
		let mut app = TcpStream::connect(listen).await?;
		let mut backend = BufReader::new(service.accept().await?.0);
		let mut line = String::new();
		backend.read_line(&mut line).await?;
		ensure!(line == "CONNECT site.invalid:443 HTTP/1.1\r\n");
		loop {
			line.clear();
			ensure!(backend.read_line(&mut line).await? > 0);
			if line == "\r\n" {
				break;
			}
		}
		let mut backend = backend.into_inner();
		backend.write_all(b"HTTP/1.1 200 OK\r\n\r\nhello").await?;
		let mut msg = [0; 5];
		app.read_exact(&mut msg).await?;
		assert_eq!(&msg, b"hello");
		app.write_all(b"reply").await?;
		backend.read_exact(&mut msg).await?;
		assert_eq!(&msg, b"reply");
		Ok((app, backend))
	};
	let (mut app, backend) = exchange().await?;
	let (mut other, other_backend) = exchange().await?;
	assert_eq!(client.requests.load(Relaxed), before + 1);
	// Истечение доступа закрывает все потоки одного сеанса, следующий запрос открывает новый.
	ensure!(app.read_u8().await.is_err());
	ensure!(other.read_u8().await.is_err());
	drop((app, backend, other, other_backend));
	client.ttl.store(60, Relaxed);
	let (mut fresh, backend) = exchange().await?;
	assert_eq!(client.requests.load(Relaxed), before + 2);
	client
		.ended
		.lock()
		.unwrap()
		.take()
		.context("missing hangup")?
		.cancel();
	ensure!(fresh.read_u8().await.is_err());
	drop((fresh, backend));
	let mut late = TcpStream::connect(listen).await?;
	ensure!(late.read_u8().await.is_err());
	assert_eq!(client.requests.load(Relaxed), before + 2);
	sender.stop().await?;
	remote.stop().await
}

async fn ssh_session(client: &LocalMeeting, mut sink: Value, settings: &Value) -> Result<()> {
	use russh::keys::{Algorithm, PrivateKey, ssh_key::LineEnding};
	use tokio::{
		io::{AsyncReadExt, AsyncWriteExt},
		net::{TcpListener, TcpStream},
	};
	let host = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)?;
	let user = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)?;
	let service = TcpListener::bind("127.0.0.1:0").await?;
	let published = TcpListener::bind("127.0.0.1:0").await?;
	let reverse = published.local_addr()?;
	let ssh = TcpListener::bind("127.0.0.1:0").await?.local_addr()?;
	let server = Engine::start(engine::document(
		&json!({"server":{
			"listen":ssh, "username":"relay", "allowReverse":true,
			"hostKeyContent":host.to_openssh(LineEnding::LF)?.as_str(),
			"authorizedKeysContent":user.public_key().to_openssh()?
		}})
		.to_string(),
	)?)
	.await?;
	sink["listeners"][0]["target"] = json!(ssh);
	sink["listeners"][0]["protocol"] = json!("tcp");
	let remote = Engine::start(engine::document(&sink.to_string())?).await?;
	let doc = engine::document(
		&json!({"upstreams":[{
			"type":"ssh","host":"origin.invalid","username":"relay","turnRelay":settings,
			"privateKeyContent":user.to_openssh(LineEnding::LF)?.as_str(),
			"serverHostKey":host.public_key().to_openssh()?,
			"pool":{"maxConnections":1},
			"reverse":[{"listen":reverse,"target":service.local_addr()?}]
		}]})
		.to_string(),
	)?;
	let before = client.requests.load(Relaxed);
	client.ttl.store(2, Relaxed);
	drop(published);
	let sender = Engine::start(doc).await?;
	for n in 1..=2 {
		let mut app = loop {
			if client.requests.load(Relaxed) >= before + n
				&& let Ok(stream) = TcpStream::connect(reverse).await
			{
				break stream;
			}
			tokio::time::sleep(Duration::from_millis(10)).await;
		};
		let (mut endpoint, _) = service.accept().await?;
		app.write_all(b"ping").await?;
		let mut buf = [0; 4];
		endpoint.read_exact(&mut buf).await?;
		ensure!(&buf == b"ping");
		endpoint.write_all(b"pong").await?;
		app.read_exact(&mut buf).await?;
		ensure!(&buf == b"pong");
		assert_eq!(client.requests.load(Relaxed), before + n);
		if n == 1 {
			// После истечения доступа обратный порт должен открыться в новом сеансе.
			client.ttl.store(60, Relaxed);
		} else {
			client
				.ended
				.lock()
				.unwrap()
				.take()
				.context("missing hangup")?
				.cancel();
		}
		ensure!(app.read_u8().await.is_err());
	}
	tokio::time::sleep(Duration::from_millis(200)).await;
	ensure!(TcpStream::connect(reverse).await.is_err());
	assert_eq!(client.requests.load(Relaxed), before + 2);
	sender.stop().await?;
	remote.stop().await?;
	server.stop().await
}

async fn vpn_session(client: &LocalMeeting, mut sink: Value, settings: &Value) -> Result<()> {
	use etherparse::{IpSlice, PacketBuilder, UdpSlice};
	use retriever_core::tun::{Options, Vpn};
	use tokio::{
		io::{AsyncReadExt, AsyncWriteExt, duplex},
		net::TcpListener,
	};
	let service = UdpSocket::bind("127.0.0.1:0").await?;
	let origin = TcpListener::bind("127.0.0.1:0").await?;
	let socks = TcpListener::bind("127.0.0.1:0").await?.local_addr()?;
	let proxy = Engine::start(engine::document(
		&json!({"socks":{"listen":socks,"udp":true},"upstreams":[{"type":"direct"}]}).to_string(),
	)?)
	.await?;
	sink["listeners"][0]["target"] = json!(socks);
	sink["listeners"][0]["protocol"] = json!("socks5");
	let remote = Engine::start(engine::document(&sink.to_string())?).await?;
	let doc = engine::document(
		&json!({
			"listeners":[{"name":"apps","type":"mixed","listen":"127.0.0.1:7890"}],
			"upstreams":[{"type":"socks5","address":origin.local_addr()?,"turnRelay":settings}]
		})
		.to_string(),
	)?;
	let options = Options {
		listener: "apps".into(),
		routes: vec![],
		sources: vec!["10.77.0.2/32".parse()?],
		exclude: vec![],
		mtu: 1400,
	};
	let before = client.requests.load(Relaxed);
	let vpn = Arc::new(Vpn::prepare(retriever_core::parse(&doc)?, options).await?);
	assert_eq!(client.requests.load(Relaxed), before + 1);
	assert_eq!(vpn.endpoints().len(), 1);
	assert_eq!(vpn.endpoints()[0].addr, client.server);
	assert_ne!(vpn.endpoints()[0].addr, client.receiver);
	assert_eq!(
		vpn.endpoints()[0].udp_only,
		client.transport == Transport::Udp
	);
	assert!(!vpn.endpoints()[0].udp);
	let (device, mut app) = duplex(8192);
	let stop = CancellationToken::new();
	let runner = tokio::spawn({
		let vpn = vpn.clone();
		let stop = stop.clone();
		async move { vpn.run(device, stop).await }
	});
	let packet = |port| -> Result<Vec<u8>> {
		let mut p = Vec::new();
		PacketBuilder::ipv4([10, 77, 0, 2], [127, 0, 0, 1], 64)
			.udp(port, service.local_addr()?.port())
			.write(&mut p, b"ping")?;
		Ok(p)
	};
	app.write_all(&packet(43121)?).await?;
	let mut buf = [0; 1600];
	let (len, src) = service.recv_from(&mut buf).await?;
	assert_eq!(&buf[..len], b"ping");
	service.send_to(b"pong", src).await?;
	app.read_exact(&mut buf[..32]).await?;
	let ip = IpSlice::from_slice(&buf[..32])?;
	assert_eq!(
		UdpSlice::from_slice(ip.payload().payload)?.payload(),
		b"pong"
	);
	assert_eq!(client.requests.load(Relaxed), before + 1);

	let trap = UdpSocket::bind("127.0.0.1:0").await?;
	*client.next.lock().unwrap() = Some((trap.local_addr()?, Transport::Udp));
	vpn.recover();
	app.write_all(&packet(43122)?).await?;
	while client.requests.load(Relaxed) < before + 2 {
		tokio::time::sleep(Duration::from_millis(5)).await;
	}
	assert!(
		timeout(Duration::from_millis(150), trap.recv(&mut buf))
			.await
			.is_err()
	);
	assert!(
		timeout(Duration::from_millis(100), origin.accept())
			.await
			.is_err()
	);
	assert!(service.try_recv(&mut buf).is_err());
	assert_eq!(vpn.endpoints()[0].addr, client.server);
	stop.cancel();
	runner.await??;
	vpn.close().await;
	remote.stop().await?;
	proxy.stop().await
}
