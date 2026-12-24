use super::Accept;
use anyhow::{Context, Result, ensure};
use rustls_acme::AcmeConfig;
use std::{
	fs,
	net::{SocketAddr, TcpListener},
	path::Path,
	process::{Child, Command},
	sync::Arc,
	time::Duration,
};
use tokio::{io::AsyncWriteExt, net::TcpStream, time::sleep};
use tokio_rustls::{
	TlsConnector,
	rustls::{ClientConfig, RootCertStore},
};

struct Pebble(Child);

impl Drop for Pebble {
	fn drop(&mut self) {
		let _ = self.0.kill();
		let _ = self.0.wait();
	}
}

fn client(mut pem: &[u8]) -> Result<Arc<ClientConfig>> {
	let mut roots = RootCertStore::empty();
	for cert in rustls_pemfile::certs(&mut pem) {
		roots.add(cert?)?;
	}
	Ok(Arc::new(
		ClientConfig::builder_with_provider(crate::provider())
			.with_safe_default_protocol_versions()?
			.with_root_certificates(roots)
			.with_no_client_auth(),
	))
}

fn start_ca(dir: &Path, challenge_port: u16) -> Result<(Pebble, String, Vec<u8>)> {
	let api = TcpListener::bind("127.0.0.1:0")?;
	let management = TcpListener::bind("127.0.0.1:0")?;
	let directory = format!("https://{}/dir", api.local_addr()?);
	let root = format!("https://{}/roots/0", management.local_addr()?);
	let key = Command::new("openssl")
		.current_dir(dir)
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
			"/CN=localhost",
			"-addext",
			"subjectAltName=IP:127.0.0.1",
			"-addext",
			"basicConstraints=critical,CA:FALSE",
			"-keyout",
			"key.pem",
			"-out",
			"endpoint.pem",
		])
		.output()?;
	ensure!(
		key.status.success(),
		"openssl: {}",
		String::from_utf8_lossy(&key.stderr)
	);

	let settings = serde_json::json!({
		"pebble": {
			"listenAddress": api.local_addr()?.to_string(),
			"managementListenAddress": management.local_addr()?.to_string(),
			"certificate": "endpoint.pem",
			"privateKey": "key.pem",
			"tlsPort": challenge_port,
			"keyAlgorithm": "ecdsa",
			"profiles": {"default": {"description": "short test", "validityPeriod": 30}}
		}
	});
	fs::write(dir.join("pebble.json"), settings.to_string())?;
	drop((api, management));
	let server = Pebble(
		Command::new("pebble")
			.current_dir(dir)
			.env_clear()
			.env("PATH", std::env::var_os("PATH").context("missing PATH")?)
			.env("PEBBLE_WFE_NONCEREJECT", "0")
			.env("PEBBLE_AUTHZREUSE", "0")
			.env("PEBBLE_VA_NOSLEEP", "1")
			.args(["-config", "pebble.json"])
			.spawn()
			.context("install pebble in PATH")?,
	);
	let resp = Command::new("curl")
		.current_dir(dir)
		.args([
			"-qfsS",
			"--noproxy",
			"*",
			"--cacert",
			"endpoint.pem",
			"--retry-connrefused",
			"--retry",
			"3",
			"--max-time",
			"5",
			&root,
		])
		.output()?;
	ensure!(
		resp.status.success(),
		"pebble: {}",
		String::from_utf8_lossy(&resp.stderr)
	);
	Ok((server, directory, resp.stdout))
}

async fn wait_certificate(
	addr: SocketAddr,
	connector: &TlsConnector,
	previous: &[u8],
) -> Result<Vec<u8>> {
	tokio::time::timeout(Duration::from_secs(40), async {
		loop {
			sleep(Duration::from_millis(100)).await;
			let io = TcpStream::connect(addr).await?;
			if let Ok(tls) = connector.connect("localhost".try_into()?, io).await {
				let cert = tls
					.get_ref()
					.1
					.peer_certificates()
					.context("missing certificate")?[0]
					.to_vec();
				if cert != previous {
					return Ok(cert);
				}
			}
		}
	})
	.await
	.context("waiting for trusted certificate")?
}

fn cached(dir: &Path, prefix: &str) -> Result<Vec<u8>> {
	let path = fs::read_dir(dir)?
		.filter_map(Result::ok)
		.find(|e| e.file_name().to_string_lossy().starts_with(prefix))
		.context("missing ACME cache file")?;
	Ok(fs::read(path.path())?)
}

#[test]
#[ignore = "requires pebble, openssl and curl"]
fn issue_restart_renew() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let cache = dir.path().join("acme");
	let local = TcpListener::bind("127.0.0.1:0")?;
	let addr = local.local_addr()?;
	// Pebble проверяет первый адрес localhost. В некоторых системах им будет ::1.
	let mut listeners = vec![local];
	if let Ok(v6) = TcpListener::bind(("::1", addr.port())) {
		listeners.push(v6);
	}
	for listener in &listeners {
		listener.set_nonblocking(true)?;
	}
	let (_ca, url, root) = start_ca(dir.path(), addr.port())?;
	let client_tls = client(&fs::read(dir.path().join("endpoint.pem"))?)?;

	// Новый runtime на каждый запуск, чтобы прежнее задание продления не осталось в фоне.
	let run = |first: Option<&[u8]>| -> Result<Vec<u8>> {
		tokio::runtime::Builder::new_current_thread()
			.enable_all()
			.build()?
			.block_on(async {
				let config = AcmeConfig::new_with_client_config(["localhost"], client_tls.clone())
					.directory(&url);
				let accept = Accept::acme(config, &cache)?;
				for listener in &listeners {
					let accept = accept.clone();
					let http = tokio::net::TcpListener::from_std(listener.try_clone()?)?;
					tokio::spawn(async move {
						while let Ok((io, _)) = http.accept().await {
							let accept = accept.clone();
							tokio::spawn(async move {
								if let Ok(Some(mut tls)) = accept.accept(io).await {
									let _ = tls.shutdown().await;
								}
							});
						}
					});
				}
				let connector = TlsConnector::from(client(&root)?);
				let mut cert = wait_certificate(addr, &connector, &[]).await?;
				if let Some(first) = first {
					assert_eq!(first, cert, "cached TLS certificate must survive restart");
					cert = wait_certificate(addr, &connector, first).await?;
				}
				tokio::time::timeout(Duration::from_secs(3), async {
					while !cached(&cache, "cached_cert_").is_ok_and(|pem| {
						rustls_pemfile::certs(&mut pem.as_slice())
							.flatten()
							.any(|c| c.as_ref() == cert)
					}) {
						sleep(Duration::from_millis(50)).await;
					}
				})
				.await
				.context("waiting for updated ACME cache")?;
				Ok(cert)
			})
	};
	let first = run(None)?;
	let account = cached(&cache, "cached_account_")?;
	let second = run(Some(&first))?;
	assert_ne!(first, second);
	assert_eq!(account, cached(&cache, "cached_account_")?);
	Ok(())
}
