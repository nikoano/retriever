use std::{fs, net::SocketAddr, path::Path, process::Stdio, time::Duration};

use anyhow::{Result, bail, ensure};
use tokio::{
	io::{AsyncReadExt, AsyncWriteExt},
	net::{TcpListener, TcpStream},
	process::{Child, Command},
	time::{sleep, timeout},
};

const UUID: &str = "49ccf012-982f-477f-87cd-4735e12364f2";

fn cli(path: &Path, command: &str, config: &str) -> Result<Command> {
	fs::write(path.join("config.yaml"), config)?;
	let mut cmd = Command::new(env!("CARGO_BIN_EXE_retriever"));
	cmd.env_clear()
		.current_dir(path)
		.env("HOME", path)
		.env("TOKIO_WORKER_THREADS", "2")
		.args([command, "-c", "config.yaml"])
		.kill_on_drop(true);
	Ok(cmd)
}

async fn start(path: &Path, config: &str, addr: SocketAddr) -> Result<(Child, TcpStream)> {
	let mut child = cli(path, "run", config)?.spawn()?;
	loop {
		if let Some(status) = child.try_wait()? {
			bail!("retriever exited: {status}");
		}
		if let Ok(socket) = TcpStream::connect(addr).await {
			return Ok((child, socket));
		}
		sleep(Duration::from_millis(10)).await;
	}
}

#[tokio::test]
async fn requires_tls_and_canonical_secret() -> Result<()> {
	let dir = tempfile::tempdir()?;
	for (id, tls) in [
		(UUID, "{mode: off}"),
		("secret-malformed", "{mode: auto, domain: test.example}"),
	] {
		let cfg = format!(
			"vless:\n  listen: 127.0.0.1:8443\n  uuid: {id}\n  tls: {tls}\nupstreams: [{{type: direct}}]"
		);
		let result = cli(dir.path(), "check", &cfg)?.output().await?;
		assert!(!result.status.success());
		let error = String::from_utf8_lossy(&result.stderr);
		assert!(error.contains("VLESS"), "{error}");
		assert!(!error.contains(id));
	}
	Ok(())
}

#[tokio::test]
async fn tls_server_first_authentication_and_certificate_checks() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let path = dir.path();
	let status = Command::new("openssl")
		.current_dir(path)
		.args([
			"req",
			"-x509",
			"-newkey",
			"ec",
			"-pkeyopt",
			"ec_paramgen_curve:prime256v1",
			"-nodes",
			"-days",
			"1",
			"-subj",
			"/CN=proxy.example.test",
			"-addext",
			"subjectAltName=DNS:proxy.example.test",
			"-addext",
			"basicConstraints=critical,CA:FALSE",
			"-keyout",
			"key.pem",
			"-out",
			"cert.pem",
		])
		.stderr(Stdio::null())
		.status()
		.await?;
	ensure!(status.success(), "test certificate generation failed");
	timeout(Duration::from_secs(15), async {
		let target = TcpListener::bind("127.0.0.1:0").await?;
		let listener = TcpListener::bind("127.0.0.1:0").await?;
		let addr = listener.local_addr()?;
		let server = format!(
			"vless:\n  listen: '{addr}'\n  uuid: {UUID}\n  tls: {{mode: manual, cert: cert.pem, key: key.pem}}\nupstreams: [{{type: direct}}]"
		);
		drop(listener);
		let (mut server, probe) = start(path, &server, addr).await?;
		drop(probe);
		for (id, name, ca, success) in [
			(UUID, "proxy.example.test", "cert.pem", true),
			("49ccf012-982f-477f-87cd-4735e12364f3", "proxy.example.test", "cert.pem", false),
			(UUID, "wrong.example.test", "cert.pem", false),
			(UUID, "proxy.example.test", "null", false),
		] {
			let listener = TcpListener::bind("127.0.0.1:0").await?;
			let local = listener.local_addr()?;
			let config = format!(
				"tunnels: [{{listen: '{local}', target: '{}'}}]\nupstreams:\n  - type: vless\n    address: '{addr}'\n    uuid: {id}\n    serverName: {name}\n    caFile: {ca}",
				target.local_addr()?
			);
			drop(listener);
			let (mut client, mut socket) = start(path, &config, local).await?;
			if success {
				let (mut peer, _) = target.accept().await?;
				peer.write_all(b"hello").await?;
				let mut greeting = [0; 5];
				socket.read_exact(&mut greeting).await?;
				assert_eq!(&greeting, b"hello");
				let payload = vec![0x5a; 128 * 1024];
				let mut buf = vec![0; payload.len()];
				tokio::try_join!(socket.write_all(&payload), peer.read_exact(&mut buf))?;
				assert_eq!(buf, payload);
			} else {
				tokio::select! {
					res = socket.read_u8() => assert!(res.is_err()),
					_ = target.accept() => bail!("invalid credentials reached target"),
				}
			}
			client.kill().await?;
		}
		server.kill().await?;
		Ok::<_, anyhow::Error>(())
	}).await?
}

#[tokio::test]
async fn rejects_ambiguous_security_and_invalid_settings() -> Result<()> {
	let home = tempfile::tempdir()?;
	let key = "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE";
	for (tls, flow, id, secret, target) in [
		(
			"tls: {mode: auto,domain: example.org}",
			"",
			"12",
			key,
			"127.0.0.1:8081",
		),
		("", "flow: vision", "12", key, "127.0.0.1:8081"),
		("", "", "123", key, "127.0.0.1:8081"),
		("", "", "00x2", key, "127.0.0.1:8081"),
		("", "", "12", "bad-secret", "127.0.0.1:8081"),
		("", "", "12", key, "127.0.0.1:443"),
		("", "", "12", key, "[::ffff:127.0.0.1]:443"),
		("", "", "12", key, "localhost:443"),
		("", "", "12", key, "LOCALHOST.:443"),
	] {
		let cfg = format!(
			"vless:\n  listen: 0.0.0.0:443\n  uuid: {UUID}\n  {tls}\n  {flow}\n  reality: {{serverName: site.test, privateKey: '{secret}', shortId: '{id}', target: '{target}'}}\nupstreams: [{{type: direct}}]"
		);
		let result = cli(home.path(), "check", &cfg)?.output().await?;
		assert!(!result.status.success());
		let log = String::from_utf8_lossy(&result.stderr);
		assert!(!log.contains(secret) && !log.contains(UUID));
	}
	for extra in [
		"caFile: cannot-be-combined.pem, serverName: site.test",
		"serverName: null",
	] {
		let cfg = format!(
			"socks: {{listen: '127.0.0.1:1080'}}\nupstreams: [{{type: vless, address: '127.0.0.1:443', uuid: '{UUID}', reality: {{publicKey: '{key}',shortId: 'aa'}}, {extra}}}]"
		);
		assert!(
			!cli(home.path(), "check", &cfg)?
				.output()
				.await?
				.status
				.success()
		);
	}
	Ok(())
}
