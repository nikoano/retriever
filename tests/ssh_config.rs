mod common;

use common::reserve;
use std::{fs, path::Path, process::Command, time::Duration};

use anyhow::{Result, ensure};
use tokio::{
	io::{AsyncReadExt, AsyncWriteExt},
	net::{TcpListener, TcpStream},
	time::timeout,
};

fn generate_key(key: &Path, passphrase: &str) -> Result<()> {
	let ok = Command::new("ssh-keygen")
		.env_clear()
		.env("HOME", key.parent().unwrap())
		.args(["-q", "-t", "ed25519", "-N", passphrase, "-C", "", "-f"])
		.arg(key)
		.status()?;
	ensure!(ok.success(), "test ssh-keygen failed");
	Ok(())
}

fn keypair() -> Result<(String, String)> {
	let dir = tempfile::tempdir()?;
	let key = dir.path().join("key");
	generate_key(&key, "")?;
	let pair = (
		fs::read_to_string(&key)?,
		fs::read_to_string(key.with_extension("pub"))?,
	);
	dir.close()?;
	Ok(pair)
}

fn cli(home: &Path, action: &str) -> Command {
	let mut cmd = common::cli(action).into_std();
	cmd.current_dir(home).env("HOME", home);
	cmd
}

#[tokio::test]
async fn tunnel_with_only_environment_keys() -> Result<()> {
	let home = tempfile::tempdir()?;
	let (client, authorized) = keypair()?;
	let mut cmd = cli(home.path(), "run");
	cmd.env("SSH_CLIENT_KEY", client);
	tunnel(
		cmd,
		&authorized,
		"privateKeyContent: '${SSH_CLIENT_KEY}'",
		true,
	)
	.await
}

async fn tunnel(mut cmd: Command, authorized: &str, auth: &str, success: bool) -> Result<()> {
	let (host, public) = keypair()?;
	let target = TcpListener::bind("127.0.0.1:0").await?;
	let ([server, local], _held) = reserve()?;
	cmd.env("RETR_SERVER__LISTEN", server.to_string())
		.env("RETR_SERVER__USERNAME", "relay")
		.env("RETR_SERVER__HOST_KEY_CONTENT", host)
		.env("RETR_SERVER__AUTHORIZED_KEYS_CONTENT", format!("{public}{authorized}"))
		.env("SSH_SERVER_HOST_KEY", public.trim())
		.env("RETR_UPSTREAMS", format!(
			"[{{type: ssh, host: 127.0.0.1, port: {}, username: relay, {auth}, serverHostKey: '${{SSH_SERVER_HOST_KEY}}'}}]",
			server.port()
		))
		.env("RETR_TUNNELS", format!("[{{listen: '{local}', target: '{}'}}]", target.local_addr()?));
	let mut child = common::start(&mut tokio::process::Command::from(cmd), &[local]).await?;
	timeout(Duration::from_secs(10), async {
		let mut socket = TcpStream::connect(local).await?;
		if !success {
			tokio::select! {
				result = socket.read_u8() => assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::UnexpectedEof),
				_ = target.accept() => anyhow::bail!("unexpected SSH authentication"),
			}
			return Ok(());
		}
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

#[tokio::test]
async fn encrypted_client_key_requires_its_passphrase_without_logging_it() -> Result<()> {
	let home = tempfile::tempdir()?;
	let key = home.path().join("client");
	let secret = "local test key: 'secret'";
	generate_key(&key, secret)?;
	let public = fs::read_to_string(key.with_extension("pub"))?;
	let (_, host) = keypair()?;
	let check = |auth: &str, phrase: &str| {
		cli(home.path(), "check")
			.env("RETR_SOCKS__LISTEN", "127.0.0.1:1080")
			.env("PASSPHRASE", phrase)
			.env(
				"RETR_UPSTREAMS",
				format!(
					"[{{type: ssh, host: 127.0.0.1, username: relay, serverHostKey: '{}', {auth}}}]",
					host.trim()
				),
			)
			.output()
	};
	let auth = "privateKey: client, privateKeyPassphrase: '${PASSPHRASE}'";
	let wrong = "incorrect-secret";
	for output in [check(auth, wrong)?, check("privateKey: client", secret)?] {
		assert_eq!(output.status.code(), Some(1));
		for bytes in [output.stdout, output.stderr] {
			let log = String::from_utf8_lossy(&bytes);
			assert!(!log.contains(secret) && !log.contains(wrong) && !log.contains("PRIVATE KEY"));
		}
	}
	let mut cmd = cli(home.path(), "run");
	cmd.env("PASSPHRASE", secret);
	tunnel(cmd, &public, auth, true).await
}

#[cfg(unix)]
#[tokio::test]
async fn ssh_agent_socket_is_local_and_exclusive() -> Result<()> {
	use std::process::Stdio;
	let home = tempfile::tempdir()?;
	let dir = home.path();
	let key = dir.join("client");
	generate_key(&key, "")?;
	let public = fs::read_to_string(key.with_extension("pub"))?;
	let sock = dir.join("agent.sock");
	let mut agent = tokio::process::Command::new("ssh-agent")
		.env_clear()
		.env("HOME", dir)
		.current_dir(dir)
		.args(["-D", "-a"])
		.arg(&sock)
		.stdin(Stdio::null())
		.stdout(Stdio::null())
		.kill_on_drop(true)
		.spawn()?;
	timeout(Duration::from_secs(5), async {
		while tokio::net::UnixStream::connect(&sock).await.is_err() {
			ensure!(agent.try_wait()?.is_none(), "test ssh-agent exited");
			tokio::time::sleep(Duration::from_millis(10)).await;
		}
		Ok::<_, anyhow::Error>(())
	})
	.await??;
	let added = Command::new("ssh-add")
		.env_clear()
		.env("HOME", dir)
		.env("SSH_AUTH_SOCK", &sock)
		.current_dir(dir)
		.args(["-q", "client"])
		.stdin(Stdio::null())
		.status()?;
	ensure!(added.success(), "test ssh-add failed");
	for extra in [
		"privateKey: client",
		"privateKeyContent: '${CLIENT}'",
		"privateKeyPassphrase: test",
	] {
		let out = cli(dir, "check")
			.env("SSH_AUTH_SOCK", &sock)
			.env("RETR_SOCKS__LISTEN", "127.0.0.1:1080")
			.env("CLIENT", fs::read_to_string(&key)?)
			.env(
				"RETR_UPSTREAMS",
				format!(
					"[{{type: ssh, host: 127.0.0.1, username: relay, serverHostKey: '{}', agent: true, {extra}}}]",
					public.trim()
				),
			)
			.output()?;
		assert!(!out.status.success());
		assert!(String::from_utf8_lossy(&out.stderr).contains("agent conflicts"));
	}
	let mut cmd = cli(dir, "run");
	cmd.env("SSH_AUTH_SOCK", &sock);
	tunnel(cmd, &public, "agent: true", true).await?;
	agent.kill().await?;
	let mut cmd = cli(dir, "run");
	cmd.env("SSH_AUTH_SOCK", &sock);
	tunnel(cmd, &public, "agent: true", false).await?;
	Ok(())
}
