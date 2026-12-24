use super::*;
use crate::{credentials, engine::Engine};
use serde_json::{Value, json};
use tokio::net::UdpSocket;

fn keys() -> Result<(String, String)> {
	let keys = credentials::turn_keypair()?;
	let mut fields = keys
		.lines()
		.map(|line| line.split_once('=').unwrap().1.to_owned());
	Ok((fields.next().unwrap(), fields.next().unwrap()))
}

pub(crate) struct Fixture {
	pub(crate) turn: test_server::Server,
	pub(crate) relay: Value,
	receiver: Engine,
	server_config: Value,
}

impl Fixture {
	pub(crate) async fn new(protocol: &str, target: SocketAddr) -> Result<Self> {
		let turn = test_server::start().await?;
		let peer = UdpSocket::bind("127.0.0.1:0").await?.local_addr()?;
		let (private, public) = keys()?;
		let (local, remote) = keys()?;
		let cfg = json!({"listeners":[{"name":"receiver","type":"turnServer","protocol":protocol,
			"listen":peer,"target":target,"privateKeyContent":private,"publicKey":remote}]});
		let receiver = Engine::start(noyalib::from_str(&cfg.to_string())?).await?;
		let relay = json!({"address":format!("turn.invalid:{}",turn.addr.port()),"ip":turn.addr.ip(),
			"peer":peer,"privateKeyContent":local,"publicKey":public,"auth":{"username":"user","password":"password"}});
		Ok(Self {
			turn,
			relay,
			receiver,
			server_config: cfg,
		})
	}

	pub(crate) async fn stop(self) -> Result<()> {
		self.receiver.stop().await
	}
}

fn local(relay: &Value, listen: SocketAddr) -> Value {
	json!({"listeners":[{"name":"local","type":"turnUdp","listen":listen,"turnRelay":relay}]})
}

#[tokio::test]
async fn turn_udp_isolates_clients_and_preserves_datagrams() -> Result<()> {
	let service = UdpSocket::bind("127.0.0.1:0").await?;
	let mut fixture = Fixture::new("udp", service.local_addr()?).await?;
	let addr = UdpSocket::bind("127.0.0.1:0").await?.local_addr()?;
	let yaml = local(&fixture.relay, addr).to_string();
	let relay: Relay = serde_json::from_value(fixture.relay.clone())?;
	let client = Engine::start(noyalib::from_str(&yaml)?).await?;
	let first = UdpSocket::bind("127.0.0.1:0").await?;
	let second = UdpSocket::bind("127.0.0.1:0").await?;
	let roundtrip = async |user: &UdpSocket, body: Vec<u8>| {
		let mut buf = vec![0; 65536];
		user.send_to(&body, addr).await?;
		let (n, from) = service.recv_from(&mut buf).await?;
		assert_eq!(&buf[..n], body);
		service.send_to(&body, from).await?;
		let (n, source) = user.recv_from(&mut buf).await?;
		assert_eq!(source, addr);
		assert_eq!(&buf[..n], body);
		Ok::<_, anyhow::Error>(from)
	};
	let user1 = timeout(HANDSHAKE, roundtrip(&first, vec![1; 1500])).await??;
	let user2 = timeout(HANDSHAKE, roundtrip(&second, vec![2; 31])).await??;
	assert_ne!(user1, user2);
	assert_eq!(user1, timeout(HANDSHAKE, roundtrip(&first, vec![])).await??);
	fixture.turn.impair(0, 2);
	let body: Vec<_> = (0..4096).map(|i| i as u8).collect();
	assert_eq!(user1, timeout(HANDSHAKE, roundtrip(&first, body)).await??);
	fixture.turn.impair(1, 0);
	first.send_to(b"lost", addr).await?;
	let mut buf = [0; 16];
	assert!(
		timeout(Duration::from_millis(100), service.recv(&mut buf))
			.await
			.is_err()
	);
	fixture.turn.impair(0, 0);
	assert_eq!(
		user1,
		timeout(HANDSHAKE, roundtrip(&first, vec![7; 1200])).await??
	);
	client.stop().await?;
	fixture.turn.stop().await;
	assert!(!matches!(
		timeout(Duration::from_secs(1), relay.connect(None, Protocol::Udp)).await,
		Ok(Ok(_))
	));
	fixture.turn.restart().await?;
	let fresh = relay.connect(None, Protocol::Udp).await?;
	fresh.close(0u32.into(), b"test");
	fixture.stop().await
}

#[tokio::test]
async fn both_keys_are_required_before_forwarding() -> Result<()> {
	let service = UdpSocket::bind("127.0.0.1:0").await?;
	let fixture = Fixture::new("udp", service.local_addr()?).await?;
	let (other, public) = keys()?;
	for (name, value) in [("publicKey", public), ("privateKeyContent", other)] {
		let mut cfg = fixture.relay.clone();
		cfg[name] = json!(value);
		let relay: Relay = serde_json::from_value(cfg)?;
		relay.validate()?;
		assert!(relay.connect(None, Protocol::Udp).await.is_err());
	}
	let mut buf = [0; 16];
	assert!(service.try_recv(&mut buf).is_err());
	fixture.stop().await
}

#[tokio::test]
async fn turn_config_fails_closed() -> Result<()> {
	let fixture = Fixture::new("udp", "127.0.0.1:51820".parse()?).await?;
	let valid = local(&fixture.relay, "127.0.0.1:9000".parse()?);
	let parse = |v: &Value| crate::config::parse(&noyalib::from_str(&v.to_string())?);
	parse(&valid)?;
	for (key, value) in [
		("ip", json!("::")),
		("auth", Value::Null),
		("peer", json!("127.0.0.1:0")),
		("privateKeyContent", json!("bad")),
		("publicKey", json!("invalid")),
		("address", json!("127.0.0.1:3478")),
		("transport", json!("http")),
		("caFile", json!("missing")),
	] {
		let mut doc = valid.clone();
		doc["listeners"][0]["turnRelay"][key] = value;
		assert!(parse(&doc).is_err(), "{key}");
	}
	let mut looped = valid.clone();
	looped["listeners"][0]["listen"] = json!(fixture.turn.addr);
	assert!(parse(&looped).is_err());
	let mut udp: Local =
		serde_json::from_value(json!({"listen":fixture.turn.addr,"turnRelay":fixture.relay}))?;
	udp.turn_relay.ip = None;
	udp.turn_relay.address = Some(format!("localhost:{}", fixture.turn.addr.port()));
	udp.listen = udp.turn_relay.resolve(None).await?;
	assert!(udp.open().await.unwrap_err().to_string().contains("itself"));
	let mut doc = valid;
	doc["listeners"][0]["listen"] = json!("0.0.0.0:9000");
	assert!(parse(&doc).is_err());
	fixture.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reload_releases_the_udp_port_while_the_tunnel_is_active() -> Result<()> {
	let service = UdpSocket::bind("127.0.0.1:0").await?;
	let mut fixture = Fixture::new("udp", service.local_addr()?).await?;
	let addr = UdpSocket::bind("127.0.0.1:0").await?.local_addr()?;
	let mut cfg = local(&fixture.relay, addr);
	let client = Engine::start(noyalib::from_str(&cfg.to_string())?).await?;
	let user = UdpSocket::bind("127.0.0.1:0").await?;
	let peer: SocketAddr = fixture.relay["peer"].as_str().unwrap().parse()?;
	for step in 1..=3 {
		user.send_to(&[step], addr).await?;
		let mut buf = [0; 16];
		assert_eq!(timeout(HANDSHAKE, service.recv(&mut buf)).await??, 1);
		assert_eq!(buf[0], step);
		fixture.server_config["listeners"][0]["name"] = json!(format!("receiver{step}"));
		fixture
			.receiver
			.apply(
				noyalib::from_str(&fixture.server_config.to_string())?,
				false,
			)
			.await?;
		cfg["listeners"][0]["name"] = json!(format!("client{step}"));
		client
			.apply(noyalib::from_str(&cfg.to_string())?, false)
			.await?;
	}
	client.stop().await?;
	fixture.stop().await?;
	let _server = UdpSocket::bind(peer).await?;
	let _client = UdpSocket::bind(addr).await?;
	Ok(())
}

#[tokio::test]
async fn turn_tcp_streams_are_independent_under_loss_and_half_close() -> Result<()> {
	use tokio::{
		io::{AsyncReadExt, AsyncWriteExt},
		net::TcpListener,
	};
	let service = TcpListener::bind("127.0.0.1:0").await?;
	let fixture = Fixture::new("tcp", service.local_addr()?).await?;
	let relay: Relay = serde_json::from_value(fixture.relay.clone())?;
	let mut stalled = relay.stream(None).await?;
	let (_unread, _) = service.accept().await?;
	let blocked = tokio::spawn(async move { stalled.write_all(&vec![42; 4 * 1024 * 1024]).await });
	fixture.turn.impair(23, 7);
	let workload = async {
		let mut tasks = JoinSet::new();
		for id in 0..8 {
			let mut io = relay.stream(None).await?;
			let (mut backend, _) = service.accept().await?;
			tasks.spawn(async move {
				let data = vec![id; 32 * 1024];
				io.write_all(&data).await?;
				io.shutdown().await?;
				let mut actual = Vec::new();
				backend.read_to_end(&mut actual).await?;
				assert_eq!(actual, data);
				backend.write_all(&actual).await?;
				backend.shutdown().await?;
				actual.clear();
				io.read_to_end(&mut actual).await?;
				assert_eq!(actual, data);
				Ok::<_, anyhow::Error>(())
			});
		}
		while let Some(job) = tasks.join_next().await {
			job??;
		}
		Ok::<_, anyhow::Error>(())
	};
	timeout(Duration::from_secs(15), workload).await??;
	blocked.abort();
	fixture.turn.impair(0, 0);
	drop(service);
	let error = relay
		.stream(None)
		.await
		.err()
		.context("missing target error")?;
	assert!(format!("{error:#}").contains("target"));
	fixture.stop().await
}

#[tokio::test]
async fn turn_never_connects_to_the_logical_address_on_failure() -> Result<()> {
	use tokio::net::TcpListener;
	let origin = TcpListener::bind("127.0.0.1:0").await?;
	let addr = origin.local_addr()?;
	let fixture = Fixture::new("udp", addr).await?;
	let mut doc = json!({"socks":{"listen":"127.0.0.1:9000"},
		"upstreams":[{"type":"http","address":addr,"turnRelay":fixture.relay}]});
	let prepare = |v: &Value| {
		crate::prepare(&mut crate::config::parse(&noyalib::from_str(
			&v.to_string(),
		)?)?)
	};
	let net = prepare(&doc)?;
	assert!(net.connect("example.invalid", 443).await.is_err());
	assert!(
		timeout(Duration::from_millis(100), origin.accept())
			.await
			.is_err()
	);
	let backup = TcpListener::bind("127.0.0.1:0").await?;
	let mut fallback = doc.clone();
	fallback["upstreams"][0]["name"] = json!("primary");
	fallback["upstreams"]
		.as_array_mut()
		.unwrap()
		.push(json!({"name":"backup","type":"direct"}));
	fallback["socks"]["via"] = json!(["primary", "backup"]);
	let net = prepare(&fallback)?;
	let _link = net
		.connect("127.0.0.1", backup.local_addr()?.port())
		.await?;
	let _socket = timeout(HANDSHAKE, backup.accept()).await??;
	assert!(net.in_backoff(0));
	net.recover();
	assert!(!net.in_backoff(0));
	doc["upstreams"][0]["httpsRelay"] = json!({"address":"example.invalid:443"});
	assert!(prepare(&doc).is_err());
	doc["upstreams"][0] = json!({"type":"http","address":addr,"turnRelay":null});
	assert!(prepare(&doc).is_err());
	fixture.stop().await
}

#[tokio::test]
async fn cancelled_turn_streams_release_slots_with_silent_backends() -> Result<()> {
	use tokio::net::TcpListener;
	let service = TcpListener::bind("127.0.0.1:0").await?;
	let fixture = Fixture::new("tcp", service.local_addr()?).await?;
	let relay: Relay = serde_json::from_value(fixture.relay.clone())?;
	let mut sockets = Vec::new();
	// После закрытия запроса приложение на VPS может ещё долго не давать ответа.
	timeout(Duration::from_secs(8), async {
		for _ in 0..130 {
			let stream = relay.stream(None).await?;
			sockets.push(service.accept().await?.0);
			drop(stream);
		}
		Ok::<_, anyhow::Error>(())
	})
	.await??;
	fixture.stop().await
}

#[tokio::test]
async fn graceful_shutdown_drains_a_turn_response_after_half_close() -> Result<()> {
	use tokio::{
		io::{AsyncReadExt, AsyncWriteExt},
		net::TcpListener,
	};
	let service = TcpListener::bind("127.0.0.1:0").await?;
	let fixture = Fixture::new("tcp", service.local_addr()?).await?;
	let relay: Relay = serde_json::from_value(fixture.relay.clone())?;
	let mut stream = relay.stream(None).await?;
	let (mut backend, _) = service.accept().await?;
	stream.write_all(b"request").await?;
	stream.shutdown().await?;
	let mut payload = Vec::new();
	backend.read_to_end(&mut payload).await?;
	assert_eq!(payload, b"request");
	let stopping = fixture.receiver.stop();
	tokio::pin!(stopping);
	assert!(
		timeout(Duration::from_millis(100), &mut stopping)
			.await
			.is_err()
	);
	backend.write_all(b"response").await?;
	backend.shutdown().await?;
	let mut reply = Vec::new();
	timeout(HANDSHAKE, stream.read_to_end(&mut reply)).await??;
	assert_eq!(reply, b"response");
	timeout(HANDSHAKE, stopping).await??;
	Ok(())
}

#[tokio::test]
async fn turn_recovery_during_handshake_discards_the_in_flight_session() -> Result<()> {
	let service = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
	let fixture = Fixture::new("tcp", service.local_addr()?).await?;
	let relay: Relay = serde_json::from_value(fixture.relay.clone())?;
	let mut pending = Box::pin(relay.stream(None));
	assert!(futures_util::poll!(&mut pending).is_pending());
	relay.recover();
	let error = pending.await.err().context("stale session was used")?;
	assert!(error.to_string().contains("network changed"));
	let client = relay.stream(None).await?;
	let (backend, _) = service.accept().await?;
	drop((client, backend));
	fixture.stop().await
}

#[tokio::test]
async fn turn_udp_remembers_connection_failures_before_explicit_backup() -> Result<()> {
	let fixture = Fixture::new("udp", "127.0.0.1:51820".parse()?).await?;
	let cfg = json!({"socks":{"listen":"127.0.0.1:1080","udp":true},
		"upstreams":[{"type":"socks5","address":"origin.invalid:1080","turnRelay":fixture.relay},
		{"type":"direct"}]});
	let net = crate::prepare(&mut crate::config::parse(&noyalib::from_str(
		&cfg.to_string(),
	)?)?)?;
	let (index, proxy, _) = net.udp_exits().next().unwrap();
	assert!(
		net.turn_association(
			index,
			proxy.unwrap(),
			tokio::time::Instant::now() + HANDSHAKE
		)
		.await
		.is_err()
	);
	assert!(net.in_backoff(0));
	net.recover();
	assert!(!net.in_backoff(0));
	fixture.stop().await
}
