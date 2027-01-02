use super::*;
use std::fs;
use std::process::Command;
use tokio::{
	io::{AsyncReadExt, AsyncWriteExt},
	net::TcpListener,
};

#[test]
fn reverse_requires_authority_without_scheme_or_credentials() -> Result<()> {
	let mut cfg: Ssh = noyalib::from_str(
		"host: relay.example\nusername: test\nreverse: [{listen: '127.0.0.1:9001', target: '127.0.0.1:8080'}]",
	)?;
	for target in ["127.0.0.1:8080", "[::1]:8080", "local.example:80"] {
		cfg.reverse[0].target = target.into();
		cfg.validate_options()?;
	}
	for target in [
		"http://127.0.0.1:8080",
		"user@example.org:80",
		"host:0",
		"host:65536",
	] {
		cfg.reverse[0].target = target.into();
		assert!(cfg.validate_options().is_err(), "{target}");
	}
	Ok(())
}

#[test]
fn pool_durations() -> Result<()> {
	let limits: Limits = noyalib::from_str("idleTimeout: 1h 30m\ntimeout: 1.5s")?;
	assert_eq!(limits.idle_timeout, Duration::from_secs(5400));
	assert_eq!(limits.timeout, Duration::from_millis(1500));
	let limits: Limits = noyalib::from_str("idleTimeout: 0s")?;
	assert!(limits.idle_timeout.is_zero());
	assert_eq!(limits.timeout, Limits::default().timeout);
	for invalid in ["-1s", "5", "10foo", "18446744073709551616s"] {
		assert!(noyalib::from_str::<Limits>(&format!("timeout: {invalid}")).is_err());
	}
	Ok(())
}

// До exec дочерний процесс может удерживать закрытый родителем слушающий сокет.
// Тесты с повторным bind идут параллельно, но не одновременно со spawn внешних утилит.
pub(crate) static PORT_REBIND: tokio::sync::RwLock<()> = tokio::sync::RwLock::const_new(());

// В Linux bind без listen резервирует порт и не принимает соединений.
// SO_REUSEADDR позволяет слушателю Tokio занять адрес, пока резерв жив.
pub(crate) fn reserve_tcp() -> Result<(SocketAddr, Option<tokio::net::TcpSocket>)> {
	let socket = tokio::net::TcpSocket::new_v4()?;
	if cfg!(target_os = "linux") {
		socket.set_reuseaddr(true)?;
	}
	socket.bind("127.0.0.1:0".parse()?)?;
	Ok((
		socket.local_addr()?,
		cfg!(target_os = "linux").then_some(socket),
	))
}

pub(crate) fn keypair(path: &Path) -> Result<()> {
	let key = PrivateKey::random(&mut rand::rng(), keys::Algorithm::Ed25519)?;
	key.write_openssh_file(path, keys::ssh_key::LineEnding::LF)?;
	key.public_key()
		.write_openssh_file(path.with_extension("pub"))?;
	Ok(())
}

async fn setup() -> Result<(tempfile::TempDir, Ssh, Server, TcpListener)> {
	let dir = tempfile::tempdir()?;
	for name in ["host", "client"] {
		keypair(&dir.path().join(name))?;
	}
	let listener = TcpListener::bind("127.0.0.1:0").await?;
	let address = listener.local_addr()?;
	let known_hosts = dir.path().join("known_hosts");
	let pubkey = fs::read_to_string(dir.path().join("host.pub"))?;
	fs::write(
		&known_hosts,
		format!("[127.0.0.1]:{} {pubkey}", address.port()),
	)?;
	let client = Ssh {
		https_relay: None,
		turn_relay: None,
		host: "127.0.0.1".into(),
		port: address.port(),
		username: "relay".into(),
		private_key: Some(dir.path().join("client")),
		private_key_content: None,
		private_key_passphrase: None,
		agent: false,
		known_hosts: Some(known_hosts),
		known_hosts_content: None,
		server_host_key: None,
		pool: Limits::default(),
		reverse: Vec::new(),
	};
	let server = Server {
		listen: address,
		username: client.username.clone(),
		host_key: Some(dir.path().join("host")),
		host_key_content: None,
		authorized_keys: Some(dir.path().join("client.pub")),
		authorized_keys_content: None,
		allow_reverse: true,
		gateway_ports: false,
	};
	Ok((dir, client, server, listener))
}

#[tokio::test]
async fn https_relay_pins_only_the_edge_and_preserves_ssh_keys_and_reverse() -> Result<()> {
	ssh_through_relay(false).await
}

#[tokio::test]
async fn turn_relay_preserves_host_keys_forwarding_and_reverse() -> Result<()> {
	ssh_through_relay(true).await
}

async fn ssh_through_relay(use_turn: bool) -> Result<()> {
	use crate::net::{Network, relay_tests::Relay};
	let _guard = PORT_REBIND.read().await;
	let (dir, _, server, listener) = setup().await?;
	let relay = Relay::new(dir.path()).await?;
	let target = TcpListener::bind("127.0.0.1:0").await?;
	let (published, _reserved) = reserve_tcp()?;
	let address = listener.local_addr()?;
	let turn = if use_turn {
		Some(crate::turn::tests::Fixture::new("tcp", address).await?)
	} else {
		None
	};
	let (hop, settings) = if let Some(turn) = &turn {
		let mut config = turn.relay.clone();
		config.as_object_mut().unwrap().remove("ip");
		(turn.turn.addr, format!("turnRelay: {config}"))
	} else {
		(
			relay.socket.local_addr()?,
			format!("httpsRelay: {}", relay.yaml.replace(", ip: 127.0.0.1", "")),
		)
	};
	let known = dir.path().join("known_hosts");
	let key = fs::read_to_string(dir.path().join("host.pub"))?;
	fs::write(&known, format!("[origin.invalid]:2222 {key}"))?;
	let yaml = format!(
		"upstreams:
 - type: ssh
   host: origin.invalid
   username: relay
   privateKey: '{}'
   knownHosts: '{}'
   pool: {{maxConnections: 1}}
   {settings}
   reverse: [{{listen: '{published}', target: '{}'}}]",
		dir.path().join("client").display(),
		known.display(),
		target.local_addr()?
	);
	let mut cfg = crate::config::parse(&noyalib::from_str(&yaml)?)?;
	let mut net = crate::prepare(&mut cfg)?;
	Network::pin(&mut net, &[(0, hop)])?;
	let server = tokio::spawn(server::run(server, listener, Default::default()));
	let bridge = async {
		let mut outer = relay.accept("origin.invalid:2222", 200).await?;
		let mut inner = TcpStream::connect(address).await?;
		copy_bidirectional(&mut outer, &mut inner).await?;
		anyhow::bail!("unexpected SSH connection close");
	};
	let transfer = async {
		net.start();
		let pool = net.upstream_stats().next().unwrap().2.unwrap();
		while !pool.reverse_ready() {
			tokio::time::sleep(Duration::from_millis(5)).await;
		}
		let mut reverse = TcpStream::connect(published).await?;
		let (mut endpoint, _) = target.accept().await?;
		reverse.write_u8(42).await?;
		assert_eq!(endpoint.read_u8().await?, 42);
		let mut forward = net
			.connect("127.0.0.1", target.local_addr()?.port())
			.await?;
		let (mut peer, _) = target.accept().await?;
		peer.write_u8(17).await?;
		assert_eq!(forward.read_u8().await?, 17);
		assert_eq!(pool.snapshot().connections, 1);
		Ok::<_, anyhow::Error>(())
	};
	tokio::select! {
		result = bridge, if !use_turn => result?,
		result = timeout(Duration::from_secs(8), transfer) => result??,
	}
	net.retire(None, true);
	server.abort();
	if let Some(turn) = turn {
		turn.stop().await?;
	}
	Ok(())
}

#[tokio::test]
async fn pool_bounds_queue_and_authentication_burst() -> Result<()> {
	let (_dir, cfg, _server, listener) = setup().await?;
	let expected = cfg.pool.max_queue;
	let limit = cfg.pool.max_concurrent_handshakes;
	let pool = Pool::new(cfg, Default::default())?;
	let mut blocked = Vec::new();
	// Не отдаём управление планировщику до заполнения очереди.
	for _ in 0..10_000 {
		let mut pending = Box::pin(pool.connect("127.0.0.1", 80));
		match futures_util::poll!(&mut pending) {
			std::task::Poll::Pending => blocked.push(pending),
			std::task::Poll::Ready(Err(e)) => assert!(e.to_string().contains("queue full")),
			std::task::Poll::Ready(Ok(_)) => panic!("unexpected connection"),
		}
	}
	assert_eq!(blocked.len(), expected);
	let mut handshakes = Vec::new();
	for _ in 0..limit {
		handshakes.push(timeout(Duration::from_secs(3), listener.accept()).await??);
	}
	assert!(
		timeout(Duration::from_millis(100), listener.accept())
			.await
			.is_err()
	);
	Ok(())
}

#[tokio::test]
async fn cancelled_request_releases_its_queue_slot_before_the_next_tick() -> Result<()> {
	let (_dir, mut cfg, _server, listener) = setup().await?;
	cfg.pool.max_queue = 1;
	let pool = Pool::new(cfg, Default::default())?;
	let mut pending = Box::pin(pool.connect("127.0.0.1", 80));
	assert!(futures_util::poll!(&mut pending).is_pending());
	let _handshake = timeout(Duration::from_secs(3), listener.accept()).await??;
	tokio::time::sleep(Duration::from_millis(10)).await;
	assert_eq!(pool.snapshot().queued, 1);
	drop(pending);
	timeout(Duration::from_millis(500), async {
		while pool.snapshot().queued != 0 {
			tokio::time::sleep(Duration::from_millis(5)).await;
		}
	})
	.await?;
	Ok(())
}

#[tokio::test]
async fn releasing_reverse_channel_wakes_waiting_user() -> Result<()> {
	let _guard = PORT_REBIND.read().await;
	let (_dir, mut cfg, server, listener) = setup().await?;
	let target = TcpListener::bind("127.0.0.1:0").await?;
	let (published, _reserved) = reserve_tcp()?;
	cfg.reverse.push(Reverse {
		listen: published,
		target: target.local_addr()?.to_string(),
	});
	cfg.pool.max_connections = 1;
	cfg.pool.target_channels_per_connection = 1;
	cfg.pool.max_channels_per_connection = 1;
	let server = tokio::spawn(server::run(server, listener, Default::default()));
	let pool = Pool::new(cfg, Default::default())?;
	pool.start();
	timeout(Duration::from_secs(6), async {
		while !pool.reverse_ready() {
			tokio::time::sleep(Duration::from_millis(5)).await;
		}
		let mut reverse = TcpStream::connect(published).await?;
		let (mut endpoint, _) = target.accept().await?;
		reverse.write_u8(42).await?;
		assert_eq!(endpoint.read_u8().await?, 42);
		let mut pending = Box::pin(pool.connect("127.0.0.1", target.local_addr()?.port()));
		assert!(futures_util::poll!(&mut pending).is_pending());
		tokio::time::sleep(Duration::from_millis(10)).await;
		assert_eq!(pool.snapshot().queued, 1);
		drop((reverse, endpoint));
		let mut user = timeout(Duration::from_millis(600), pending).await??;
		let (mut peer, _) = target.accept().await?;
		user.write_u8(17).await?;
		assert_eq!(peer.read_u8().await?, 17);
		Ok::<_, anyhow::Error>(())
	})
	.await??;
	server.abort();
	Ok(())
}

#[tokio::test]
async fn passive_channel_does_not_prevent_expansion_for_user_demand() -> Result<()> {
	let (_dir, mut cfg, server, listener) = setup().await?;
	cfg.pool.min_connections = 1;
	cfg.pool.max_connections = 2;
	cfg.pool.target_channels_per_connection = 1;
	cfg.pool.max_channels_per_connection = 1;
	let target = TcpListener::bind("127.0.0.1:0").await?;
	let port = target.local_addr()?.port();
	let server = tokio::spawn(server::run(server, listener, Default::default()));
	let pool = Pool::new(cfg, Default::default())?;
	pool.start();
	timeout(Duration::from_secs(6), async {
		while pool.passive().is_none() {
			tokio::time::sleep(Duration::from_millis(5)).await;
		}
		let _report = pool.passive().unwrap().connect("127.0.0.1", port).await?;
		let _hub = target.accept().await?;
		assert_eq!(pool.snapshot().connections, 1);
		assert_eq!(pool.snapshot().handshakes, 0);
		let mut user = pool.connect("127.0.0.1", port).await?;
		let (mut peer, _) = target.accept().await?;
		user.write_u8(21).await?;
		assert_eq!(peer.read_u8().await?, 21);
		let snapshot = pool.snapshot();
		assert_eq!((snapshot.connections, snapshot.channels), (2, 1));
		Ok::<_, anyhow::Error>(())
	})
	.await??;
	server.abort();
	Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn openssh_default_reverse_uses_requested_localhost() -> Result<()> {
	let spawn = PORT_REBIND.write().await;
	let (dir, cfg, server, listener) = setup().await?;
	let target = TcpListener::bind("127.0.0.1:0").await?;
	let (remote, _reserved) = reserve_tcp()?;
	let server = tokio::spawn(server::run(server, listener, Default::default()));
	let mut child = tokio::process::Command::new("ssh")
		.env_clear()
		.env("HOME", dir.path())
		.current_dir(dir.path())
		.args([
			"-N",
			"-F",
			"/dev/null",
			"-o",
			"BatchMode=yes",
			"-o",
			"ExitOnForwardFailure=yes",
			"-o",
			"StrictHostKeyChecking=yes",
			"-o",
			"UserKnownHostsFile=known_hosts",
			"-o",
			"GlobalKnownHostsFile=/dev/null",
			"-o",
			"IdentitiesOnly=yes",
			"-i",
			"client",
			"-p",
			&cfg.port.to_string(),
			"-R",
			&format!("{}:{}", remote.port(), target.local_addr()?),
			"relay@127.0.0.1",
		])
		.kill_on_drop(true)
		.spawn()?;
	let _guard = spawn.downgrade();
	timeout(Duration::from_secs(6), async {
		let mut client = loop {
			ensure!(child.try_wait()?.is_none(), "OpenSSH exited");
			if let Ok(client) = TcpStream::connect(remote).await {
				break client;
			}
			tokio::time::sleep(Duration::from_millis(10)).await;
		};
		client.write_u8(11).await?;
		let (mut endpoint, _) = target.accept().await?;
		assert_eq!(endpoint.read_u8().await?, 11);
		endpoint.write_u8(22).await?;
		assert_eq!(client.read_u8().await?, 22);
		Ok::<_, anyhow::Error>(())
	})
	.await??;
	child.kill().await?;
	server.abort();
	Ok(())
}

#[tokio::test]
async fn trusted_user_can_only_forward_tcp() -> Result<()> {
	let (_dir, cfg, server, listener) = setup().await?;
	let task = tokio::spawn(server::run(server, listener, Default::default()));
	let identity = Arc::new(Identity::load(cfg.clone(), Default::default())?);
	let handle = timeout(
		Duration::from_secs(5),
		identity.login(false, pool::Link::new(1)),
	)
	.await??;
	assert!(handle.channel_open_session().await.is_err());
	assert!(handle.tcpip_forward("0.0.0.0", 0).await.is_err());

	let destination = TcpListener::bind("127.0.0.1:0").await?;
	let dest = destination.local_addr()?;
	let pool = Pool::new(cfg, Default::default())?;
	let mut channel = pool.connect("127.0.0.1", dest.port()).await?;
	let (mut socket, _) = destination.accept().await?;
	channel.write_all(b"hello").await?;
	let mut bytes = [0; 5];
	timeout(Duration::from_secs(5), socket.read_exact(&mut bytes)).await??;
	assert_eq!(&bytes, b"hello");
	socket.write_all(b"world").await?;
	timeout(Duration::from_secs(5), channel.read_exact(&mut bytes)).await??;
	assert_eq!(&bytes, b"world");
	task.abort();
	Ok(())
}

#[tokio::test]
async fn reject_changed_host_key_and_unknown_user() -> Result<()> {
	let (_dir, cfg, server, listener) = setup().await?;
	let task = tokio::spawn(server::run(server, listener, Default::default()));
	let mut wrong = cfg.clone();
	wrong.username = "unknown".to_owned();
	assert!(
		Arc::new(Identity::load(wrong, Default::default())?)
			.login(false, pool::Link::new(1))
			.await
			.is_err()
	);
	let wrong_key = fs::read_to_string(cfg.private_key.as_ref().unwrap().with_extension("pub"))?;
	fs::write(
		cfg.known_hosts.as_ref().unwrap(),
		format!("[127.0.0.1]:{} {wrong_key}", cfg.port),
	)?;
	assert!(
		Arc::new(Identity::load(cfg, Default::default())?)
			.login(false, pool::Link::new(1))
			.await
			.is_err()
	);
	task.abort();
	Ok(())
}

#[tokio::test]
async fn locally_closed_channels_finish_on_one_connection() -> Result<()> {
	let (_dir, cfg, server, listener) = setup().await?;
	let task = tokio::spawn(server::run(server, listener, Default::default()));
	let destination = TcpListener::bind("127.0.0.1:0").await?;
	let port = destination.local_addr()?.port();
	timeout(Duration::from_secs(8), async {
		let client = Arc::new(Identity::load(cfg, Default::default())?)
			.login(false, pool::Link::new(1))
			.await?;
		for _ in 0..32 {
			let mut channel = client
				.channel_open_direct_tcpip("127.0.0.1", port.into(), "127.0.0.1", 0)
				.await?;
			let (_peer, _) = destination.accept().await?;
			// Закрываем первыми. До ответа сервера получатель событий ещё жив.
			channel.close().await?;
			assert!(matches!(
				channel.wait().await,
				Some(russh::ChannelMsg::Close)
			));
			assert!(channel.wait().await.is_none());
		}
		Ok::<_, anyhow::Error>(())
	})
	.await??;
	task.abort();
	Ok(())
}

#[tokio::test]
async fn known_hosts_rejects_markers_even_with_a_matching_plain_key() -> Result<()> {
	let (_dir, cfg, _, _) = setup().await?;
	let entry = fs::read_to_string(cfg.known_hosts.as_ref().unwrap())?;
	for marker in ["@revoked", "@cert-authority", "@unsupported"] {
		for (line, contents) in [
			(2, format!("{entry}{marker} {entry}")),
			(2, format!("{entry} \t{marker}\t{entry}")),
			(1, format!("\u{feff}{marker} {entry}{entry}")),
		] {
			fs::write(cfg.known_hosts.as_ref().unwrap(), contents)?;
			let Err(error) = Identity::load(cfg.clone(), Default::default()) else {
				panic!("accepted knownHosts with {marker}");
			};
			assert!(error.to_string().contains("knownHosts"));
			assert!(error.to_string().contains(&format!("line {line}")));
			if marker == "@unsupported" {
				assert!(error.to_string().contains("unknown"));
			} else {
				assert!(error.to_string().contains(marker));
			}
		}
	}
	fs::write(
		cfg.known_hosts.as_ref().unwrap(),
		format!("  # @revoked\n\n{entry}"),
	)?;
	Identity::load(cfg, Default::default())?;
	Ok(())
}

#[tokio::test]
async fn known_hosts_accepts_hashed_host_and_port() -> Result<()> {
	let (_dir, cfg, _, _) = setup().await?;
	let _spawn = PORT_REBIND.write().await;
	let output = Command::new("ssh-keygen")
		.env_clear()
		.env("HOME", _dir.path())
		.args(["-q", "-H", "-f"])
		.arg(cfg.known_hosts.as_ref().unwrap())
		.output()?;
	ensure!(output.status.success(), "test ssh-keygen -H failed");
	assert!(fs::read_to_string(cfg.known_hosts.as_ref().unwrap())?.starts_with("|1|"));
	Identity::load(cfg.clone(), Default::default())?;
	let mut inline = cfg;
	inline.known_hosts_content = Some(fs::read_to_string(inline.known_hosts.take().unwrap())?);
	Identity::load(inline.clone(), Default::default())?;
	inline.port = 22;
	assert!(Identity::load(inline, Default::default()).is_err());
	Ok(())
}

#[tokio::test]
async fn server_shutdown_drains_channels_without_waiting_for_idle_sessions() -> Result<()> {
	timeout(Duration::from_secs(8), async {
		let (_dir, cfg, server, listener) = setup().await?;
		let shutdown = crate::net::Shutdown::default();
		let task = tokio::spawn(server::run(server, listener, shutdown.clone()));
		let target = TcpListener::bind("127.0.0.1:0").await?;
		let pool = Pool::new(cfg, Default::default())?;
		let mut channel = pool
			.connect("127.0.0.1", target.local_addr()?.port())
			.await?;
		let (mut remote, _) = target.accept().await?;
		shutdown.stop.cancel();
		task.await??;
		shutdown.active.close();
		assert!(!shutdown.active.is_empty());
		channel.write_all(b"request").await?;
		let mut data = [0; 7];
		remote.read_exact(&mut data).await?;
		assert_eq!(&data, b"request");
		remote.write_all(b"reply").await?;
		remote.shutdown().await?;
		let mut answer = Vec::new();
		channel.read_to_end(&mut answer).await?;
		assert_eq!(answer, b"reply");
		drop(channel);
		shutdown.active.wait().await;
		Ok(())
	})
	.await?
}

#[tokio::test]
async fn trusted_server_pin_is_checked_during_handshake() -> Result<()> {
	let (dir, mut cfg, server, listener) = setup().await?;
	let task = tokio::spawn(server::run(server, listener, Default::default()));
	cfg.known_hosts = None;
	cfg.server_host_key = Some(fs::read_to_string(dir.path().join("client.pub"))?);
	let login = |cfg| async move {
		Arc::new(Identity::load(cfg, Default::default())?)
			.login(false, pool::Link::new(1))
			.await
	};
	assert!(
		timeout(Duration::from_secs(5), login(cfg.clone()))
			.await?
			.is_err()
	);
	cfg.server_host_key = Some(fs::read_to_string(dir.path().join("host.pub"))?);
	let _session = timeout(Duration::from_secs(5), login(cfg)).await??;
	task.abort();
	Ok(())
}

#[tokio::test]
async fn known_hosts_matches_address_and_supports_mixed_sources() -> Result<()> {
	let (dir, mut cfg, mut server, _) = setup().await?;
	let public = fs::read_to_string(dir.path().join("host.pub"))?;
	let authorized = fs::read_to_string(dir.path().join("client.pub"))?;
	let private = fs::read_to_string(cfg.private_key.take().unwrap())?;
	cfg.private_key_content = Some(Zeroizing::new(private.replace('\n', "\r\n")));
	server.authorized_keys_content = Some(format!("# keys\n\n{authorized}"));
	server.authorized_keys = None;
	server.validate()?;
	Identity::load(cfg.clone(), Default::default())?;
	cfg.known_hosts = None;
	cfg.port = 22;
	cfg.known_hosts_content = Some(format!("other.example,127.0.0.1\t{public}"));
	Identity::load(cfg.clone(), Default::default())?;
	for bad in [
		format!("[127.0.0.1]:2222 {public}"),
		format!("another.example {public}"),
		format!("127.0.0.1 {public}@revoked * {public}"),
	] {
		cfg.known_hosts_content = Some(bad);
		assert!(Identity::load(cfg.clone(), Default::default()).is_err());
	}
	Ok(())
}

#[tokio::test]
async fn pool_measures_active_channel_and_recovers_after_disconnect() -> Result<()> {
	use std::sync::atomic::Ordering::Relaxed;

	timeout(Duration::from_secs(10), async {
		let (_dir, mut cfg, server, listener) = setup().await?;
		cfg.pool.min_connections = 1;
		let addr = listener.local_addr()?;
		let task = tokio::spawn(server::run(server.clone(), listener, Default::default()));
		let target = TcpListener::bind("127.0.0.1:0").await?;
		let port = target.local_addr()?.port();
		let pool = Pool::new(cfg, Default::default())?;
		pool.start();
		while pool.stats().connections.load(Relaxed) == 0 {
			tokio::time::sleep(Duration::from_millis(10)).await;
		}
		tokio::time::sleep(Duration::from_millis(1100)).await;
		assert_eq!(pool.stats().rtt_us.load(Relaxed), 0);
		let mut channel = pool.connect("127.0.0.1", port).await?;
		let (mut remote, _) = target.accept().await?;
		channel.write_all(b"active").await?;
		let mut data = [0; 6];
		remote.read_exact(&mut data).await?;
		while pool.stats().rtt_us.load(Relaxed) == 0 {
			tokio::time::sleep(Duration::from_millis(20)).await;
		}
		assert_eq!(pool.stats().channels.load(Relaxed), 1);
		assert!(pool.stats().open_us.load(Relaxed) > 0);
		task.abort();
		let _ = task.await;
		let listener = TcpListener::bind(addr).await?;
		let replacement = tokio::spawn(server::run(server, listener, Default::default()));
		while pool.stats().disconnects.load(Relaxed) == 0
			|| pool.stats().connections.load(Relaxed) == 0
		{
			tokio::time::sleep(Duration::from_millis(20)).await;
		}
		let mut channel = pool.connect("127.0.0.1", port).await?;
		let (mut remote, _) = target.accept().await?;
		channel.write_all(b"return").await?;
		remote.read_exact(&mut data).await?;
		assert_eq!(&data, b"return");
		replacement.abort();
		Ok(())
	})
	.await?
}

#[tokio::test]
async fn busy_pool_uses_spare_channel_during_slow_ssh_handshake() -> Result<()> {
	timeout(Duration::from_secs(8), async {
		let (dir, mut cfg, server, listener) = setup().await?;
		let bridge = TcpListener::bind("127.0.0.1:0").await?;
		let server_addr = listener.local_addr()?;
		cfg.port = bridge.local_addr()?.port();
		cfg.pool.target_channels_per_connection = 1;
		cfg.pool.max_connections = 2;
		cfg.known_hosts = None;
		cfg.server_host_key = Some(fs::read_to_string(dir.path().join("host.pub"))?);
		let server = tokio::spawn(server::run(server, listener, Default::default()));
		let (tx, rx) = tokio::sync::oneshot::channel();
		let relay = tokio::spawn(async move {
			let (mut client, _) = bridge.accept().await.unwrap();
			let mut server = TcpStream::connect(server_addr).await.unwrap();
			// Только первое соединение проходит рукопожатие, следующее зависает.
			let stall = async {
				let (_held, _) = bridge.accept().await.unwrap();
				let _ = tx.send(());
				std::future::pending::<()>().await;
			};
			tokio::select! {
				_ = stall => {},
				_ = copy_bidirectional(&mut client, &mut server) => {},
			}
		});
		let target = TcpListener::bind("127.0.0.1:0").await?;
		let port = target.local_addr()?.port();
		let pool = Pool::new(cfg, Default::default())?;
		let _first = pool.connect("127.0.0.1", port).await?;
		let (_first_remote, _) = target.accept().await?;
		let mut second = pool.connect("127.0.0.1", port).await?;
		rx.await?;
		let (mut remote, _) = target.accept().await?;
		second.write_all(b"ok").await?;
		let mut data = [0; 2];
		remote.read_exact(&mut data).await?;
		assert_eq!(&data, b"ok");
		assert_eq!(
			pool.stats()
				.channels
				.load(std::sync::atomic::Ordering::Relaxed),
			2
		);
		relay.abort();
		server.abort();
		Ok(())
	})
	.await?
}

#[tokio::test]
async fn explicit_reconnect_replaces_a_live_session() -> Result<()> {
	timeout(Duration::from_secs(12), async {
		let (_dir, cfg, server, listener) = setup().await?;
		let task = tokio::spawn(server::run(server, listener, Default::default()));
		let target = TcpListener::bind("127.0.0.1:0").await?;
		let port = target.local_addr()?.port();
		let pool = Pool::new(cfg, Default::default())?;
		let mut first = pool.connect("127.0.0.1", port).await?;
		let (mut remote, _) = target.accept().await?;
		first.write_all(b"first").await?;
		let mut data = [0; 5];
		remote.read_exact(&mut data).await?;
		assert_eq!(&data, b"first");
		pool.reconnect();
		assert!(remote.read_u8().await.is_err());
		let mut second = pool.connect("127.0.0.1", port).await?;
		let (mut remote, _) = target.accept().await?;
		second.write_all(b"again").await?;
		remote.read_exact(&mut data).await?;
		assert_eq!(&data, b"again");
		task.abort();
		Ok(())
	})
	.await?
}

#[tokio::test]
async fn first_contact_displays_the_server_key_without_signing_in() -> Result<()> {
	let (dir, cfg, server, listener) = setup().await?;
	let task = tokio::spawn(server::run(server, listener, Default::default()));
	let want = PublicKey::from_openssh(&fs::read_to_string(dir.path().join("host.pub"))?)?;
	let (digest, value) = inspect_host(&cfg.host, cfg.port).await?;
	assert_eq!(digest, want.fingerprint(keys::HashAlg::Sha256).to_string());
	assert_eq!(want.key_data(), PublicKey::from_openssh(&value)?.key_data());
	task.abort();
	Ok(())
}

#[tokio::test]
async fn recovery_keeps_healthy_sessions_and_replaces_a_stalled_session() -> Result<()> {
	timeout(Duration::from_secs(12), async {
		let (dir, mut cfg, server, listener) = setup().await?;
		let bridge = TcpListener::bind("127.0.0.1:0").await?;
		let server_addr = listener.local_addr()?;
		cfg.port = bridge.local_addr()?.port();
		cfg.pool.min_connections = 1;
		cfg.pool.max_connections = 1;
		cfg.known_hosts = None;
		cfg.server_host_key = Some(fs::read_to_string(dir.path().join("host.pub"))?);
		let server = tokio::spawn(server::run(server, listener, Default::default()));
		let (stall, rx) = tokio::sync::oneshot::channel();
		let (frozen, stalled) = tokio::sync::oneshot::channel();
		let relay = tokio::spawn(async move {
			let (mut a, _) = bridge.accept().await.unwrap();
			let mut b = TcpStream::connect(server_addr).await.unwrap();
			tokio::select! {
				_ = rx => {},
				_ = copy_bidirectional(&mut a, &mut b) => panic!("healthy session was closed"),
			}
			// Сокеты остаются открытыми, но пакеты этой сессии больше не доходят.
			frozen.send(()).unwrap();
			let (mut c, _) = bridge.accept().await.unwrap();
			let mut d = TcpStream::connect(server_addr).await.unwrap();
			let _ = copy_bidirectional(&mut c, &mut d).await;
		});
		let target = TcpListener::bind("127.0.0.1:0").await?;
		let port = target.local_addr()?.port();
		let pool = Pool::new(cfg, Default::default())?;
		pool.recover();
		assert!(pool.snapshot().sessions.is_empty());
		let mut first = pool.connect("127.0.0.1", port).await?;
		let (mut remote, _) = target.accept().await?;
		let initial = pool.snapshot().sessions[0].id;
		pool.recover();
		let _second = pool.connect("127.0.0.1", port).await?;
		let (_other, _) = target.accept().await?;
		first.write_u8(42).await?;
		assert_eq!(remote.read_u8().await?, 42);
		assert_eq!(pool.snapshot().sessions[0].id, initial);

		stall.send(()).unwrap();
		stalled.await?;
		pool.recover();
		let mut third = pool.connect("127.0.0.1", port).await?;
		let (mut remote, _) = target.accept().await?;
		third.write_u8(17).await?;
		assert_eq!(remote.read_u8().await?, 17);
		assert_ne!(pool.snapshot().sessions[0].id, initial);
		assert_eq!(pool.snapshot().disconnects, 1);
		relay.abort();
		server.abort();
		Ok(())
	})
	.await?
}

#[tokio::test]
async fn recovery_cancels_handshake_backoff() -> Result<()> {
	timeout(Duration::from_secs(8), async {
		let (_dir, cfg, server, listener) = setup().await?;
		let target = TcpListener::bind("127.0.0.1:0").await?;
		let port = target.local_addr()?.port();
		let pool = Pool::new(cfg, Default::default())?;
		pool.recover();
		let reject = async {
			let (socket, _) = listener.accept().await.unwrap();
			drop(socket);
		};
		let (first, _) = tokio::join!(pool.connect("127.0.0.1", port), reject);
		assert!(first.is_err());
		let error = pool.connect("127.0.0.1", port).await.err().unwrap();
		assert!(error.to_string().contains("temporarily unavailable"));
		let task = tokio::spawn(server::run(server, listener, Default::default()));
		pool.recover();
		let _channel = pool.connect("127.0.0.1", port).await?;
		task.abort();
		Ok(())
	})
	.await?
}

#[tokio::test]
async fn agent_reports_never_wake_an_idle_pool_even_for_dns() -> Result<()> {
	use crate::{
		config::Upstream,
		net::{Network, client_tls},
	};
	let (_dir, cfg, _server, listener) = setup().await?;
	let connector = client_tls(None)?;
	let url = url::Url::parse("https://hub.example.org/")?;
	for mode in ["auto", "doh", "system"] {
		let net = Network::new(
			vec![Upstream::Ssh(Box::new(cfg.clone()))],
			true,
			false,
			false,
			&noyalib::from_str(&format!("mode: {mode}"))?,
		)?;
		net.start();
		assert!(
			timeout(
				Duration::from_secs(2),
				net.agent_socket(&url, &connector, false)
			)
			.await??
			.is_none()
		);
		assert!(
			timeout(Duration::from_millis(50), listener.accept())
				.await
				.is_err()
		);
		let snapshot = crate::metrics::snapshot(&net, None);
		let ssh = snapshot.upstreams[0].ssh.as_ref().unwrap();
		assert_eq!(
			(ssh.handshakes, ssh.connections, ssh.failures, ssh.queued),
			(0, 0, 0, 0)
		);
		net.retire(None, true);
	}
	Ok(())
}

#[tokio::test]
async fn passive_agent_reuses_an_ssh_session_without_extending_idle_timeout() -> Result<()> {
	timeout(Duration::from_secs(8), async {
		let (_dir, mut cfg, server, listener) = setup().await?;
		cfg.pool.target_channels_per_connection = 1;
		cfg.pool.max_channels_per_connection = 2;
		cfg.pool.max_queue = 1;
		cfg.pool.idle_timeout = Duration::from_millis(300);
		let target = TcpListener::bind("127.0.0.1:0").await?;
		let port = target.local_addr()?.port();
		let server = tokio::spawn(server::run(server, listener, Default::default()));
		let pool = Pool::new(cfg, Default::default())?;
		assert!(pool.passive().is_none());
		let user = pool.connect("127.0.0.1", port).await?;
		let (_client, _) = target.accept().await?;
		let initial = pool.snapshot().sessions[0].id;
		let agent = pool.passive().unwrap();
		// В том числе при maxQueue=1 отчёт не занимает место в очереди клиентов.
		let mut pending = Box::pin(agent.connect("127.0.0.1", port));
		assert!(futures_util::poll!(&mut pending).is_pending());
		assert_eq!(pool.snapshot().queued, 0);
		let mut report = pending.await?;
		let (mut remote, _) = target.accept().await?;
		report.write_u8(9).await?;
		assert_eq!(remote.read_u8().await?, 9);
		assert!(pool.passive().is_none());
		// После проверки свободный канал мог занять другой клиент.
		assert!(agent.connect("127.0.0.1", port).await.is_err());
		let summary = pool.snapshot();
		assert_eq!((summary.connections, summary.channels), (1, 1));
		assert_eq!(summary.sessions[0].id, initial);
		assert_eq!(summary.sessions[0].tx, 0);

		drop(user);
		while pool.snapshot().connections > 0 {
			tokio::time::sleep(Duration::from_millis(20)).await;
		}
		assert!(pool.passive().is_none());
		assert!(agent.connect("127.0.0.1", port).await.is_err());
		assert_eq!(pool.snapshot().handshakes, 0);
		drop(report);
		server.abort();
		Ok(())
	})
	.await?
}

#[tokio::test]
async fn agent_can_reach_a_tls_hub_over_ssh_with_its_own_trust_root() -> Result<()> {
	use crate::{config::Upstream, net::Network};
	use tokio_rustls::{
		TlsAcceptor, TlsConnector,
		rustls::{ClientConfig, RootCertStore, ServerConfig, pki_types::PrivatePkcs8KeyDer},
	};
	timeout(Duration::from_secs(8), async {
		let (_dir, cfg, server, listener) = setup().await?;
		let target = TcpListener::bind("127.0.0.1:0").await?;
		let url = url::Url::parse(&format!("https://{}", target.local_addr()?))?;
		let server = tokio::spawn(server::run(server, listener, Default::default()));
		let net = Network::new(
			vec![Upstream::Ssh(Box::new(cfg))],
			true,
			false,
			false,
			&Default::default(),
		)?;
		let cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()])?;
		let mut roots = RootCertStore::empty();
		roots.add(cert.cert.der().clone())?;
		let connector = TlsConnector::from(Arc::new(
			ClientConfig::builder_with_provider(crate::provider())
				.with_safe_default_protocol_versions()?
				.with_root_certificates(roots)
				.with_no_client_auth(),
		));
		let acceptor = TlsAcceptor::from(Arc::new(
			ServerConfig::builder_with_provider(crate::provider())
				.with_safe_default_protocol_versions()?
				.with_no_client_auth()
				.with_single_cert(
					vec![cert.cert.der().clone()],
					PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()).into(),
				)?,
		));
		let hub = tokio::spawn(async move {
			for _ in 0..2 {
				let mut stream = acceptor.accept(target.accept().await?.0).await?;
				let message = stream.read_u8().await?;
				stream.write_u8(message).await?;
				stream.flush().await?;
			}
			Ok::<_, anyhow::Error>(())
		});
		for wake in [true, false] {
			let mut conn = net.agent_socket(&url, &connector, wake).await?.unwrap();
			conn.write_u8(6).await?;
			assert_eq!(conn.read_u8().await?, 6);
			let snapshot = crate::metrics::snapshot(&net, None);
			assert_eq!(snapshot.totals.total, 0);
			assert_eq!(snapshot.upstreams[0].traffic.total, 0);
			assert_eq!(snapshot.upstreams[0].ssh.as_ref().unwrap().connections, 1);
		}
		hub.await??;
		server.abort();
		Ok(())
	})
	.await?
}
