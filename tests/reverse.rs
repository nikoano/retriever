use std::{path::Path, time::Duration};

use anyhow::{Result, ensure};
use tokio::{
	io::{AsyncReadExt, AsyncWriteExt},
	net::{TcpListener, TcpStream},
	process::Command,
	time::{sleep, timeout},
};

fn command(dir: &Path, action: &str, file: &str) -> Command {
	let mut command = Command::new(env!("CARGO_BIN_EXE_retriever"));
	command
		.env_clear()
		.env("TOKIO_WORKER_THREADS", "2")
		.current_dir(dir)
		.args([action, "-c", file])
		.kill_on_drop(true);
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

#[tokio::test]
async fn reverse_health_tracks_registration_disconnect_and_recovery() -> Result<()> {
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
	let socks = TcpListener::bind("127.0.0.1:0").await?;
	let published = remote.local_addr()?;
	let local = socks.local_addr()?;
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
	drop(socks);
	let mut mixed = command(dir, "run", "mixed.yaml").spawn()?;
	timeout(Duration::from_secs(5), async {
		while TcpStream::connect(local).await.is_err() {
			sleep(Duration::from_millis(25)).await;
		}
	})
	.await?;
	assert!(!health(dir, "mixed.yaml").await?);
	let mut server = command(dir, "run", "server.yaml").spawn()?;
	wait_health(dir, "mixed.yaml", true).await?;
	assert!(!health(dir, "client.yaml").await?);
	server.kill().await?;
	mixed.kill().await?;
	Ok(())
}
