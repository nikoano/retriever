use anyhow::{Context, Result, bail};
use std::{io::Write, net::TcpListener as Reservation, process::Command, time::Duration};
use tokio::{
	io::{AsyncReadExt, AsyncWriteExt},
	net::TcpStream,
	time::{sleep, timeout},
};

fn cli() -> Command {
	let mut cmd = Command::new(env!("CARGO_BIN_EXE_retriever"));
	cmd.env_clear().env("TOKIO_WORKER_THREADS", "2");
	cmd
}

#[test]
fn config_precedence_and_fail_closed() -> Result<()> {
	let mut yaml = tempfile::NamedTempFile::new()?;
	yaml.write_all(b"mirror: {listen: '127.0.0.1:8000', publicUrl: 'http://127.0.0.1:8000'}\nupstreams: [{type: direct}]\n")?;
	let command = || {
		let mut cmd = cli();
		cmd.arg("check").env("RETR_CONFIG", yaml.path());
		cmd
	};
	assert!(!command().output()?.status.success());
	assert!(command().arg("--no-auth").output()?.status.success());
	assert!(
		command()
			.env("RETR_MIRROR__AUTH__PASSWORD", "0123")
			.env("RETR_CACHE__MAX_SIZE", "1GB")
			.arg("--cache")
			.output()?
			.status
			.success()
	);
	for bad in [
		"cache.maxSize=0",
		"cache.ttl=0s",
		"cache.enabled=true",
		"mirror.auth=bad",
		"mirror.listen=bad",
		"mirror.listen=127.0.0.1:0",
		"upstreams=[]",
	] {
		let out = command()
			.arg("--no-auth")
			.arg("--cache")
			.arg("--set")
			.arg(bad)
			.output()?;
		assert_eq!(out.status.code(), Some(1), "{bad}");
	}
	assert!(
		command()
			.env("RETR_MIRROR__AUTH__PASSWORD", "test")
			.env("RETR_CACHE__MAX_SIZE", "0")
			.args(["--cache", "--cache-max-size", "2GiB", "--cache-ttl", "1h"])
			.output()?
			.status
			.success()
	);
	assert!(
		!cli()
			.args([
				"check",
				"--set",
				"socks.listen=0.0.0.0:1080",
				"--set",
				"upstreams=[{type: direct}]"
			])
			.output()?
			.status
			.success()
	);
	Ok(())
}

#[tokio::test]
async fn read_only_mirror_authentication() -> Result<()> {
	let reserved = Reservation::bind("127.0.0.1:0")?;
	let addr = reserved.local_addr()?;
	let mut cmd = cli();
	cmd.arg("run")
		.env("RETR_MIRROR__LISTEN", addr.to_string())
		.env("RETR_MIRROR__PUBLIC_URL", format!("http://{addr}"))
		.env("RETR_MIRROR__AUTH__PASSWORD", "test")
		.env("RETR_UPSTREAMS", "[{type: direct}]");
	drop(reserved);
	let mut child = tokio::process::Command::from(cmd)
		.kill_on_drop(true)
		.spawn()?;
	timeout(Duration::from_secs(8), async {
		loop {
			if let Some(status) = child.try_wait()? {
				bail!("unexpected exit: {status}")
			}
			if TcpStream::connect(addr).await.is_ok() {
				break;
			}
			sleep(Duration::from_millis(10)).await;
		}
		for (request, auth, status) in [
			("GET /v2/", "", "401"),
			("GET /v2/", "Bearer wrong", "401"),
			("GET /v2/", "Basic cmVhZGVyOnRlc3Q=", "200"),
			("GET /v2/", "Bearer test", "200"),
			("GET /v2/?ns=localhost", "Bearer test", "400"),
			("GET /npm/test", "Basic cHlwaTp0ZXN0", "400"),
			("PUT /v2/", "Bearer test", "405"),
			("CONNECT localhost:22", "Bearer test", "405"),
			("GET http://localhost/", "Bearer test", "400"),
			("GET /fixed/unknown/test", "Bearer test", "400"),
		] {
			let mut io = TcpStream::connect(addr).await?;
			io.write_all(
				format!(
					"{request} HTTP/1.1\r\nAuthorization: {auth}\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
				)
				.as_bytes(),
			)
			.await?;
			let mut reply = String::new();
			io.read_to_string(&mut reply).await?;
			assert_eq!(
				reply.split_whitespace().nth(1),
				Some(status),
				"{request}: {reply}"
			);
		}
		Ok::<_, anyhow::Error>(())
	})
	.await
	.context("listener timeout")??;
	child.kill().await?;
	Ok(())
}

#[test]
fn duplicate_acme_domain_requires_one_challenge_listener() -> Result<()> {
	let mut yaml = tempfile::NamedTempFile::new()?;
	yaml.write_all(b"http: {listen: '127.0.0.1:8443', tls: {mode: auto, domain: mirror.example.org}}\nmirror: {listen: '127.0.0.1:9443', publicUrl: 'https://mirror.example.org', auth: {password: test}, tls: {mode: auto, domain: mirror.example.org}}\nupstreams: [{type: direct}]\n")?;
	let run = |domain: &str| {
		cli()
			.args(["check", "-c"])
			.arg(yaml.path())
			.args(["--set", &format!("http.tls.domain={domain}")])
			.output()
	};
	assert!(run("proxy.example.org")?.status.success());
	assert!(!run("MIRROR.EXAMPLE.ORG.")?.status.success());
	assert!(!run("mirror.example.org")?.status.success());
	Ok(())
}

#[test]
fn shutdown_timeout_precedence() -> Result<()> {
	let mut yaml = tempfile::NamedTempFile::new()?;
	yaml.write_all(
		b"socks: {listen: '127.0.0.1:1080'}\nupstreams: [{type: direct}]\nshutdownTimeout: 45s\n",
	)?;
	let mut command = cli();
	command.args(["check", "-c"]).arg(yaml.path());
	assert!(command.output()?.status.success());
	command.env("RETR_SHUTDOWN_TIMEOUT", "invalid");
	assert!(!command.output()?.status.success());
	assert!(
		command
			.args(["--shutdown-timeout", "0s"])
			.output()?
			.status
			.success()
	);
	Ok(())
}
