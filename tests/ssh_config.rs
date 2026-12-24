use std::{fs, path::Path, process::Command, time::Duration};

use anyhow::{Result, bail, ensure};
use tokio::{
	io::{AsyncReadExt, AsyncWriteExt},
	net::{TcpListener, TcpStream},
	time::{sleep, timeout},
};

fn keypair() -> Result<(String, String)> {
	let dir = tempfile::tempdir()?;
	let key = dir.path().join("key");
	let ok = Command::new("ssh-keygen")
		.args(["-q", "-t", "ed25519", "-N", "", "-C", "", "-f"])
		.arg(&key)
		.status()?;
	ensure!(ok.success(), "test ssh-keygen failed");
	let pair = (
		fs::read_to_string(&key)?,
		fs::read_to_string(key.with_extension("pub"))?,
	);
	dir.close()?;
	Ok(pair)
}

fn cli(home: &Path, action: &str) -> Command {
	let mut cmd = Command::new(env!("CARGO_BIN_EXE_retriever"));
	cmd.env_clear()
		.current_dir(home)
		.env("HOME", home)
		.env("TOKIO_WORKER_THREADS", "2")
		.arg(action);
	cmd
}

#[tokio::test]
async fn tunnel_with_only_environment_keys() -> Result<()> {
	let home = tempfile::tempdir()?;
	let (host, public) = keypair()?;
	let (client, authorized) = keypair()?;
	let target = TcpListener::bind("127.0.0.1:0").await?;
	let ssh = TcpListener::bind("127.0.0.1:0").await?;
	let tunnel = TcpListener::bind("127.0.0.1:0").await?;
	let server = ssh.local_addr()?;
	let local = tunnel.local_addr()?;
	let mut cmd = cli(home.path(), "run");
	cmd.env("RETR_SERVER__LISTEN", server.to_string())
		.env("RETR_SERVER__USERNAME", "relay")
		.env("RETR_SERVER__HOST_KEY_CONTENT", host)
		.env("RETR_SERVER__AUTHORIZED_KEYS_CONTENT", format!("{public}{authorized}"))
		.env("SSH_CLIENT_KEY", client)
		.env("SSH_SERVER_HOST_KEY", public.trim())
		.env("RETR_UPSTREAMS", format!(
			"[{{type: ssh, host: 127.0.0.1, port: {}, username: relay, privateKeyContent: '${{SSH_CLIENT_KEY}}', serverHostKey: '${{SSH_SERVER_HOST_KEY}}'}}]",
			server.port()
		))
		.env("RETR_TUNNELS", format!("[{{listen: '{local}', target: '{}'}}]", target.local_addr()?));
	drop((ssh, tunnel));
	let mut child = tokio::process::Command::from(cmd)
		.kill_on_drop(true)
		.spawn()?;
	timeout(Duration::from_secs(10), async {
		let mut socket = loop {
			if let Some(status) = child.try_wait()? {
				bail!("retriever exited: {status}");
			}
			if let Ok(socket) = TcpStream::connect(local).await {
				break socket;
			}
			sleep(Duration::from_millis(10)).await;
		};
		socket.write_all(b"ping").await?;
		let (mut remote, _) = target.accept().await?;
		let mut buf = [0; 4];
		remote.read_exact(&mut buf).await?;
		assert_eq!(&buf, b"ping");
		remote.write_all(b"pong").await?;
		socket.read_exact(&mut buf).await?;
		assert_eq!(&buf, b"pong");
		Ok::<_, anyhow::Error>(())
	})
	.await??;
	child.kill().await?;
	Ok(())
}

#[test]
fn check_inline_keys_and_redact_errors() -> Result<()> {
	let home = tempfile::tempdir()?;
	let dir = home.path();
	let (host, public) = keypair()?;
	let (client, authorized) = keypair()?;
	let known = format!("[127.0.0.1]:2222 {public}");
	let config = format!(
		"socks: {{listen: '127.0.0.1:1080'}}
server:
  listen: 127.0.0.1:2222
  username: relay
  hostKeyContent: |
    {}
  authorizedKeysContent: |
    {authorized}
upstreams:
  - type: ssh
    host: 127.0.0.1
    port: 2222
    username: relay
    privateKeyContent: '${{SSH_CLIENT_KEY}}'
    knownHostsContent: |
      {known}",
		host.trim_end().replace('\n', "\n    ")
	);
	fs::write(dir.join("config.yaml"), &config)?;
	let check = || {
		let mut cmd = cli(dir, "check");
		cmd.args(["-c", "config.yaml"])
			.env("SSH_CLIENT_KEY", &client);
		cmd
	};
	assert!(check().output()?.status.success());

	// Оба источника по отдельности валидны, ошибка должна быть именно в их сочетании.
	for (file, value) in [
		("host", &host),
		("authorized", &authorized),
		("client", &client),
		("known", &known),
	] {
		fs::write(dir.join(file), value)?;
	}
	let reject = |cmd: &mut Command, case: &str| -> Result<()> {
		let out = cmd.output()?;
		assert_eq!(out.status.code(), Some(1), "{case}");
		assert!(!out.stderr.is_empty(), "{case}");
		for bytes in [out.stdout, out.stderr] {
			let log = String::from_utf8_lossy(&bytes);
			for secret in [
				"invalid-key-secret",
				"PRIVATE KEY",
				host.lines().nth(2).unwrap(),
				client.lines().nth(2).unwrap(),
			] {
				assert!(!log.contains(secret), "key material in {case} diagnostics");
			}
		}
		Ok(())
	};
	for arg in [
		"server.hostKey=host",
		"server.authorizedKeys=authorized",
		"server.hostKeyContent=",
		"server.authorizedKeysContent=",
	] {
		reject(check().args(["--set", arg]), arg)?;
	}
	reject(
		check().env("RETR_SERVER__HOST_KEY_CONTENT", "invalid-key-secret"),
		"server private key",
	)?;
	for value in ["", "invalid-key-secret"] {
		reject(check().env("SSH_CLIENT_KEY", value), "client private key")?;
	}
	for field in [
		"privateKey: client",
		"knownHosts: known",
		&format!("serverHostKey: {public}"),
	] {
		fs::write(dir.join("config.yaml"), format!("{config}    {field}\n"))?;
		reject(&mut check(), field.split_once(':').unwrap().0)?;
	}
	let (untrusted, _) = config.split_once("    knownHostsContent:").unwrap();
	fs::write(dir.join("config.yaml"), untrusted)?;
	reject(&mut check(), "no trusted server key")?;
	Ok(())
}

#[test]
fn default_known_hosts_only_when_all_trust_fields_are_omitted() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let home = dir.path();
	let (client, _) = keypair()?;
	let (_, host) = keypair()?;
	let check = |extra: &str| {
		cli(home, "check")
			.env("RETR_SOCKS__LISTEN", "127.0.0.1:1080")
			.env("CLIENT", &client)
			.env("RETR_UPSTREAMS",format!(
				"[{{type: ssh, host: relay.test, port: 2222, username: test, privateKeyContent: '${{CLIENT}}'{extra}}}]"
			))
			.output()
	};
	assert!(!check("")?.status.success());
	fs::create_dir(home.join(".ssh"))?;
	let file = home.join(".ssh/known_hosts");
	fs::write(&file, format!("relay.test {host}"))?;
	assert!(!check("")?.status.success());
	fs::write(&file, format!("[relay.test]:2222 {host}"))?;
	assert!(check("")?.status.success());
	for extra in [
		", knownHosts: missing",
		", knownHosts: ''",
		", knownHosts: null",
		", knownHostsContent: null",
		", knownHostsContent: ''",
		", serverHostKey: ''",
		", serverHostKey: null",
		", serverHostKey: broken",
		", knownHostsContent: '${UNSET_HOST_KEYS}'",
	] {
		assert!(!check(extra)?.status.success(), "{extra}");
	}
	Ok(())
}

#[test]
fn ordinary_upstream_password_remains_literal() -> Result<()> {
	let home = tempfile::tempdir()?;
	let status = cli(home.path(),"check")
		.env("RETR_SOCKS__LISTEN", "127.0.0.1:1080")
		.env("RETR_UPSTREAMS", "[{type: socks5, address: '127.0.0.1:8080', auth: {username: user, password: '${NOT_A_VARIABLE}'}}]")
		.status()?;
	assert!(status.success());
	Ok(())
}
