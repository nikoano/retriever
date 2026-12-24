mod common;

use std::{path::Path, time::Duration};

use anyhow::{Result, ensure};
use tokio::{
	io::{AsyncReadExt, AsyncWriteExt},
	net::{TcpListener, TcpStream},
	process::Command,
	time::{sleep, timeout},
};

fn command(dir: &Path, action: &str, file: &str) -> Command {
	let mut command = common::cli(action);
	command.current_dir(dir).args(["-c", file]);
	command
}

async fn health(dir: &Path, file: &str) -> Result<bool> {
	let result = command(dir, "health", file).output().await?;
	Ok(result.status.success())
}

async fn wait_health(dir: &Path, file: &str, ready: bool) -> Result<()> {
	timeout(Duration::from_secs(10), async {
		while health(dir, file).await? != ready {
			sleep(Duration::from_millis(50)).await;
		}
		Ok::<_, anyhow::Error>(())
	})
	.await?
}

struct Reverse {
	home: tempfile::TempDir,
	ssh: TcpListener,
	remote: TcpListener,
	target: TcpListener,
	config: String,
}

async fn fixture() -> Result<Reverse> {
	let home = tempfile::tempdir()?;
	let dir = home.path();
	for key in ["host", "client"] {
		let status = Command::new("ssh-keygen")
			.current_dir(dir)
			.args(["-q", "-t", "ed25519", "-N", "", "-C", "", "-f", key])
			.status()
			.await?;
		ensure!(status.success(), "test ssh-keygen failed");
	}
	let ssh = TcpListener::bind("127.0.0.1:0").await?;
	let remote = TcpListener::bind("127.0.0.1:0").await?;
	let target = TcpListener::bind("127.0.0.1:0").await?;
	let published = remote.local_addr()?;
	std::fs::write(
		dir.join("server.yaml"),
		format!(
			"server:
  listen: {}
  username: relay
  hostKey: host
  authorizedKeys: client.pub
  allowReverse: true",
			ssh.local_addr()?
		),
	)?;
	let config = format!(
		"upstreams:
  - type: ssh
    host: 127.0.0.1
    port: {}
    username: relay
    privateKey: client
    serverHostKey: {}
    reverse:
      - listen: {published}
        target: {}",
		ssh.local_addr()?.port(),
		std::fs::read_to_string(dir.join("host.pub"))?.trim(),
		target.local_addr()?
	);
	Ok(Reverse {
		home,
		ssh,
		remote,
		target,
		config,
	})
}

#[tokio::test]
async fn reverse_health_tracks_registration_disconnect_and_recovery() -> Result<()> {
	let Reverse {
		home,
		ssh,
		remote,
		target,
		config,
	} = fixture().await?;
	let dir = home.path();
	let ([local], _held) = common::reserve()?;
	let published = remote.local_addr()?;
	std::fs::write(dir.join("client.yaml"), &config)?;
	std::fs::write(
		dir.join("mixed.yaml"),
		format!("socks: {{listen: '{local}'}}\n{config}"),
	)?;
	std::fs::write(
		dir.join("other.yaml"),
		config.replace(&published.to_string(), &local.to_string()),
	)?;
	assert!(!health(dir, "client.yaml").await?);
	drop(ssh);
	let mut server = command(dir, "run", "server.yaml").spawn()?;
	wait_health(dir, "server.yaml", true).await?;
	let mut client = command(dir, "run", "client.yaml").spawn()?;
	// SSH доступен, но порт занят, а значит туннель ещё не готов.
	sleep(Duration::from_millis(300)).await;
	assert!(!health(dir, "client.yaml").await?);
	drop(remote);
	wait_health(dir, "client.yaml", true).await?;
	assert!(!health(dir, "other.yaml").await?);
	assert!(!health(dir, "mixed.yaml").await?);
	assert!(
		timeout(Duration::from_millis(100), target.accept())
			.await
			.is_err()
	);
	for iteration in 0..2 {
		timeout(Duration::from_secs(5), async {
			let mut socket = TcpStream::connect(published).await?;
			socket.write_all(b"ping").await?;
			let (mut endpoint, _) = target.accept().await?;
			let mut data = [0; 4];
			endpoint.read_exact(&mut data).await?;
			assert_eq!(&data, b"ping");
			endpoint.write_all(b"pong").await?;
			socket.read_exact(&mut data).await?;
			assert_eq!(&data, b"pong");
			Ok::<_, anyhow::Error>(())
		})
		.await??;
		server.kill().await?;
		wait_health(dir, "client.yaml", false).await?;
		ensure!(client.try_wait()?.is_none(), "client exited");
		if iteration == 0 {
			server = command(dir, "run", "server.yaml").spawn()?;
			wait_health(dir, "client.yaml", true).await?;
		}
	}
	client.kill().await?;
	let mut mixed = common::start(&mut command(dir, "run", "mixed.yaml"), &[local]).await?;
	assert!(!health(dir, "mixed.yaml").await?);
	let mut server = command(dir, "run", "server.yaml").spawn()?;
	wait_health(dir, "mixed.yaml", true).await?;
	assert!(!health(dir, "client.yaml").await?);
	server.kill().await?;
	mixed.kill().await?;
	Ok(())
}

async fn shutdown_reverse(stuck: bool) -> Result<()> {
	let Reverse {
		home,
		ssh,
		remote,
		target,
		config,
	} = fixture().await?;
	let dir = home.path();
	let published = remote.local_addr()?;
	let limit = if stuck { "350ms" } else { "8s" };
	std::fs::write(
		dir.join("client.yaml"),
		format!("shutdownTimeout: {limit}\n{config}"),
	)?;
	drop(ssh);
	let mut server = command(dir, "run", "server.yaml").spawn()?;
	wait_health(dir, "server.yaml", true).await?;
	drop(remote);
	let mut client = command(dir, "run", "client.yaml").spawn()?;
	wait_health(dir, "client.yaml", true).await?;
	timeout(Duration::from_secs(5), async {
		let mut socket = TcpStream::connect(published).await?;
		socket.write_all(b"ping").await?;
		let (mut endpoint, _) = target.accept().await?;
		assert_eq!(endpoint.read_u32().await?, u32::from_be_bytes(*b"ping"));
		let start = std::time::Instant::now();
		let pid = client.id().unwrap().to_string();
		assert!(
			Command::new("kill")
				.args(["-TERM", &pid])
				.status()
				.await?
				.success()
		);
		wait_health(dir, "client.yaml", false).await?;
		if !stuck {
			endpoint.write_all(b"pong").await?;
			assert_eq!(socket.read_u32().await?, u32::from_be_bytes(*b"pong"));
			socket.shutdown().await?;
			endpoint.shutdown().await?;
		}
		assert!(client.wait().await?.success());
		if stuck {
			assert!(start.elapsed() >= Duration::from_millis(300));
		}
		Ok::<_, anyhow::Error>(())
	})
	.await??;
	server.kill().await?;
	Ok(())
}

#[tokio::test]
async fn termination_drains_established_reverse_channel() -> Result<()> {
	shutdown_reverse(false).await
}

#[tokio::test]
async fn shutdown_timeout_limits_stuck_reverse_channel() -> Result<()> {
	shutdown_reverse(true).await
}
