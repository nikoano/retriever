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
		private_key: dir.path().join("client"),
		known_hosts,
		pool: Limits::default(),
		reverse: Vec::new(),
	};
	let server = Server {
		listen: address,
		username: client.username.clone(),
		host_key: dir.path().join("host"),
		authorized_keys: dir.path().join("client.pub"),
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
	let pool = Pool::new(cfg)?;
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
	let task = tokio::spawn(server::run(server, listener));
	let identity = Arc::new(Identity::load(cfg.clone())?);
	let handle = timeout(
		Duration::from_secs(5),
		identity.login(false, Arc::new(Semaphore::new(1))),
	)
	.await??;
	assert!(handle.channel_open_session().await.is_err());
	assert!(handle.tcpip_forward("0.0.0.0", 0).await.is_err());

	let destination = TcpListener::bind("127.0.0.1:0").await?;
	let dest = destination.local_addr()?;
	let pool = Pool::new(cfg)?;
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
	let task = tokio::spawn(server::run(server, listener));
	let mut wrong = cfg.clone();
	wrong.username = "unknown".to_owned();
	assert!(
		Arc::new(Identity::load(wrong)?)
			.login(false, Arc::new(Semaphore::new(1)))
			.await
			.is_err()
	);
	let wrong_key = fs::read_to_string(cfg.private_key.with_extension("pub"))?;
	fs::write(
		&cfg.known_hosts,
		format!("[127.0.0.1]:{} {wrong_key}", cfg.port),
	)?;
	assert!(
		Arc::new(Identity::load(cfg)?)
			.login(false, Arc::new(Semaphore::new(1)))
			.await
			.is_err()
	);
	task.abort();
	Ok(())
}

#[tokio::test]
async fn locally_closed_channels_finish_on_one_connection() -> Result<()> {
	let (_dir, cfg, server, listener) = setup().await?;
	let task = tokio::spawn(server::run(server, listener));
	let destination = TcpListener::bind("127.0.0.1:0").await?;
	let port = destination.local_addr()?.port();
	timeout(Duration::from_secs(8), async {
		let client = Arc::new(Identity::load(cfg)?)
			.login(false, Arc::new(Semaphore::new(1)))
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
	let entry = fs::read_to_string(&cfg.known_hosts)?;
	for marker in ["@revoked", "@cert-authority", "@unsupported"] {
		for (line, contents) in [
			(2, format!("{entry}{marker} {entry}")),
			(2, format!("{entry} \t{marker}\t{entry}")),
			(1, format!("\u{feff}{marker} {entry}{entry}")),
		] {
			fs::write(&cfg.known_hosts, contents)?;
			let Err(error) = Identity::load(cfg.clone()) else {
				panic!("accepted knownHosts with {marker}");
			};
			assert!(error.to_string().contains("knownHosts"));
			assert!(error.to_string().contains(&format!("line {line}")));
			assert!(error.to_string().contains(marker));
		}
	}
	fs::write(&cfg.known_hosts, format!("  # @revoked\n\n{entry}"))?;
	Identity::load(cfg)?;
	Ok(())
}

#[tokio::test]
async fn known_hosts_accepts_hashed_host_and_port() -> Result<()> {
	let (_dir, cfg, _, _) = setup().await?;
	let output = Command::new("ssh-keygen")
		.args(["-q", "-H", "-f"])
		.arg(&cfg.known_hosts)
		.output()?;
	ensure!(output.status.success(), "test ssh-keygen -H failed");
	assert!(fs::read_to_string(&cfg.known_hosts)?.starts_with("|1|"));
	Identity::load(cfg)?;
	Ok(())
}
