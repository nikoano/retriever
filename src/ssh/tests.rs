use super::*;
use std::fs;
use std::process::Command;
use tokio::{
	io::{AsyncReadExt, AsyncWriteExt},
	net::TcpListener,
};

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

async fn setup() -> Result<(tempfile::TempDir, Ssh, Server, TcpListener)> {
	let dir = tempfile::tempdir()?;
	for name in ["host", "client"] {
		let ok = Command::new("ssh-keygen")
			.args(["-q", "-t", "ed25519", "-N", "", "-f"])
			.arg(dir.path().join(name))
			.status()?
			.success();
		ensure!(ok, "test ssh-keygen failed");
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
		host: "127.0.0.1".into(),
		port: address.port(),
		username: "relay".into(),
		private_key: Some(dir.path().join("client")),
		private_key_content: None,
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
	let output = Command::new("ssh-keygen")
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
