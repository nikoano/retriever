mod common;

use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use common::{cli, reserve};
use serde_json::Value;
use std::{fs, net::SocketAddr, path::Path, sync::Arc, time::Duration};
use tokio::{
	io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
	net::TcpStream,
	process::{Child, Command},
	time::{sleep, timeout},
};
use tokio_rustls::{
	TlsConnector,
	rustls::{
		ClientConfig, RootCertStore,
		pki_types::{CertificateDer, pem::PemObject},
	},
};

const LIMIT: Duration = Duration::from_secs(15);

async fn launch(dir: &Path, settings: &str) -> Result<(Child, SocketAddr)> {
	let ([addr], _held) = reserve()?;
	fs::write(
		dir.join("server.yaml"),
		format!("dashboard:\n  listen: '{addr}'\n{settings}"),
	)?;
	let child = common::start(
		cli("run").current_dir(dir).args(["-c", "server.yaml"]),
		&[addr],
	)
	.await?;
	Ok((child, addr))
}

async fn request(
	mut io: impl AsyncRead + AsyncWrite + Unpin,
	line: &str,
	auth: Option<&str>,
	code: u16,
) -> Result<(String, String)> {
	let mut req = format!("{line} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n");
	if let Some(pair) = auth {
		req.push_str(&format!(
			"Authorization: Basic {}\r\n",
			STANDARD.encode(pair)
		));
	}
	req.push_str("\r\n");
	io.write_all(req.as_bytes()).await?;
	let mut reply = String::new();
	io.read_to_string(&mut reply).await?;
	let (headers, body) = reply
		.split_once("\r\n\r\n")
		.context("missing response body")?;
	assert!(
		headers.starts_with(&format!("HTTP/1.1 {code} ")),
		"{line} returned {}",
		headers.lines().next().unwrap_or_default()
	);
	let headers = headers.to_ascii_lowercase();
	assert!(headers.contains("cache-control: private, no-store"));
	assert!(headers.contains("x-content-type-options: nosniff"));
	Ok((headers, body.to_owned()))
}

#[tokio::test]
async fn dashboard_is_optional_and_validates_credentials() -> Result<()> {
	for addr in ["127.0.0.1:9091", "0.0.0.0:9091", "[::]:9091"] {
		for auth in [
			"{}",
			"{password: secret}",
			"{username: only}",
			"{username: admin,password: secret}",
		] {
			assert!(
				cli("check")
					.env("RETR_DASHBOARD__LISTEN", addr)
					.env("RETR_DASHBOARD__AUTH", auth)
					.env("RETR_DASHBOARD__HISTORY", "1h")
					.env("RETR_DASHBOARD__REFRESH_INTERVAL", "2s")
					.output()
					.await?
					.status
					.success()
			);
		}
	}
	for spec in [
		"auth={username: ''}",
		"auth={username: null}",
		"auth={username: 'a:b',password: secret}",
		"auth={password: ''}",
		"auth={password: null}",
		"auth={password: '  '}",
		"history=25h",
		"refreshInterval=0s",
		"unknown=123",
	] {
		let out = cli("check")
			.arg("--set")
			.arg("dashboard.listen=127.0.0.1:9091")
			.arg("--set")
			.arg(format!("dashboard.{spec}"))
			.output()
			.await?;
		assert!(!out.status.success(), "{spec}");
		assert!(!String::from_utf8_lossy(&out.stderr).contains("secret"));
	}
	Ok(())
}

#[tokio::test]
async fn public_read_only_panel_and_history() -> Result<()> {
	timeout(LIMIT, read_panel()).await?
}

async fn read_panel() -> Result<()> {
	let tmp = tempfile::tempdir()?;
	let ([proxy], _held) = reserve()?;
	let settings = format!(
		r#"  refreshInterval: 2s
listeners:
  - {{name: local, type: socks5, listen: '{proxy}', via: [node]}}
upstreams:
  - name: node
    type: http
    address: 'secret.example.test:3128'
    auth: {{username: sentinel, password: PASSWORD}}
"#
	);
	let (_child, addr) = launch(tmp.path(), &settings).await?;
	for (line, code) in [
		("GET /", 302),
		("GET /stats", 200),
		("HEAD /stats", 200),
		("HEAD /stats.json", 200),
		("GET /metrics", 404),
		("GET /stats.json?range=all", 400),
		("GET http://example.test/stats", 404),
		("CONNECT localhost:8080", 404),
		("POST /stats", 405),
		("PATCH /stats.json", 405),
		("PUT /stats", 405),
		("DELETE /stats.json", 405),
	] {
		let (headers, body) = request(TcpStream::connect(addr).await?, line, None, code).await?;
		if code == 302 {
			assert!(headers.contains("location: /stats"));
		}
		if code == 405 {
			assert!(headers.contains("allow: get, head"));
		}
		if line.starts_with("HEAD") {
			assert!(body.is_empty())
		}
		if line == "GET /stats" {
			assert!(headers.contains("content-security-policy: default-src 'none'"));
			assert!(
				body.contains("Retriever")
					&& body.contains("/stats.json")
					&& body.contains("Обзор")
					&& body.contains("运行概览")
			);
			assert!(!body.contains("@style@") && !body.contains("@script@"));
		}
		assert!(
			!body.contains("secret.example.test")
				&& !body.contains("PASSWORD")
				&& !body.contains("sentinel")
		);
	}
	loop {
		let (_, s) = request(
			TcpStream::connect(addr).await?,
			"GET /stats.json",
			None,
			200,
		)
		.await?;
		let data: Value = serde_json::from_str(&s)?;
		if data["current"]["cpuPercent"].is_number() {
			break;
		}
		sleep(Duration::from_millis(100)).await;
	}
	for (range, seconds, step) in [
		("1m", 60, 1),
		("5m", 300, 1),
		("1h", 3600, 15),
		("24h", 86400, 300),
	] {
		let (_, s) = request(
			TcpStream::connect(addr).await?,
			&format!("GET /stats.json?range={range}"),
			None,
			200,
		)
		.await?;
		assert!(
			!s.contains("secret.example.test")
				&& !s.contains("PASSWORD")
				&& !s.contains("sentinel")
		);
		let data: Value = serde_json::from_str(&s)?;
		assert_eq!(data["version"], env!("CARGO_PKG_VERSION"));
		assert_eq!(data["refreshMs"], 2000);
		assert_eq!(data["historySecs"], 86400);
		assert_eq!(data["history"]["stepSecs"], step);
		assert_eq!(data["history"]["rangeSecs"], seconds);
		assert!(!data["history"]["samples"].as_array().unwrap().is_empty());
		assert!(data["current"]["rssBytes"].as_u64().unwrap_or_default() > 0);
		assert!(data["current"]["cpuPercent"].is_number());
		assert_eq!(data["totals"]["total"], 0);
		assert_eq!(data["upstreams"][0]["status"], "idle");
		assert_eq!(data["listeners"][0]["name"], "local");
		assert_eq!(data["listeners"][0]["via"][0], "node");
	}
	Ok(())
}

#[tokio::test]
async fn password_only_and_disabled_history() -> Result<()> {
	timeout(LIMIT, async {
		let tmp = tempfile::tempdir()?;
		let (_child, addr) = launch(
			tmp.path(),
			"  history: 0s\n  auth: {password: 'unusual:pwd'}\n",
		)
		.await?;
		for (pair, code) in [
			(None, 401),
			(Some("a:bad"), 401),
			(Some("a:unusual:pwd"), 200),
			(Some(":unusual:pwd"), 200),
		] {
			let (headers, body) = request(
				TcpStream::connect(addr).await?,
				"GET /stats.json",
				pair,
				code,
			)
			.await?;
			assert!(!body.contains("unusual"));
			if code == 401 {
				assert!(headers.contains("www-authenticate: basic"));
			} else {
				let data: Value = serde_json::from_str(&body)?;
				assert_eq!(data["historySecs"], 0);
				assert_eq!(data["history"]["samples"], serde_json::json!([]));
			}
		}
		Ok::<_, anyhow::Error>(())
	})
	.await?
}

#[tokio::test]
async fn https_only_accepts_configured_pair() -> Result<()> {
	timeout(LIMIT, check_https()).await?
}

async fn check_https() -> Result<()> {
	let tmp = tempfile::tempdir()?;
	let dir = tmp.path();
	let cert = Command::new("openssl")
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
			"/CN=private-test-name",
			"-addext",
			"subjectAltName=IP:127.0.0.1",
			"-addext",
			"basicConstraints=critical,CA:FALSE",
			"-keyout",
			"private-tls.key",
			"-out",
			"private-tls.crt",
		])
		.output()
		.await?;
	ensure!(cert.status.success(), "openssl test certificate");
	let mut roots = RootCertStore::empty();
	roots.add(CertificateDer::from_pem_file(dir.join("private-tls.crt"))?)?;
	let cfg = ClientConfig::builder_with_provider(Arc::new(
		tokio_rustls::rustls::crypto::aws_lc_rs::default_provider(),
	))
	.with_safe_default_protocol_versions()?
	.with_root_certificates(roots)
	.with_no_client_auth();
	let tls = TlsConnector::from(Arc::new(cfg));
	let options = concat!(
		"  auth: {username: monitor, password: private-pw}\n",
		"  tls: {mode: manual,cert: private-tls.crt,key: private-tls.key}\n"
	);
	let (_child, addr) = launch(dir, options).await?;
	for (pair, code) in [
		(None, 401),
		(Some("other:private-pw"), 401),
		(Some("monitor:wrong"), 401),
		(Some("monitor:private-pw"), 200),
	] {
		loop {
			let io = tls
				.connect(addr.ip().into(), TcpStream::connect(addr).await?)
				.await?;
			let (_, body) = request(io, "GET /stats.json", pair, code).await?;
			assert!(!body.contains("private-") && !body.contains("monitor"));
			if code != 200 {
				break;
			}
			let report: Value = serde_json::from_str(&body)?;
			if report["certificates"][0].is_null() {
				sleep(Duration::from_millis(30)).await;
				continue;
			}
			assert_eq!(report["certificates"][0]["source"], "PEM");
			assert!(report["certificates"][0]["expires"].is_string());
			break;
		}
	}
	Ok(())
}

#[tokio::test]
async fn username_only_requires_empty_password() -> Result<()> {
	timeout(LIMIT, async {
		let tmp = tempfile::tempdir()?;
		let (_child, addr) = launch(tmp.path(), "  auth: {username: read-only}\n").await?;
		for (pair, code) in [
			(None, 401),
			(Some("other:"), 401),
			(Some("read-only:no"), 401),
			(Some("read-only:"), 200),
		] {
			for route in ["GET /stats", "GET /stats.json"] {
				request(TcpStream::connect(addr).await?, route, pair, code).await?;
			}
		}
		Ok::<_, anyhow::Error>(())
	})
	.await?
}

#[tokio::test]
async fn health_requires_every_dedicated_mirror_port() -> Result<()> {
	let ([primary, secondary], mut held) = reserve()?;
	let other = held.pop().unwrap();
	let _main = held.pop().unwrap().listen(1)?;
	let mirror = serde_json::json!({
		"listen": primary, "publicUrl":format!("https://mirror.example.org:{}",primary.port()),
		"tls":{"mode":"auto","domain":"mirror.example.org"},
		"auth":{"password":"test"},
		"sources":{"oci":{"home":{"url":"https://registry.example.org","port":secondary.port(),"auth":{"mode":"passthrough"}}}}
	});
	let probe = || {
		cli("health")
			.env("RETR_MIRROR", mirror.to_string())
			.env("RETR_UPSTREAMS", "[{type: direct}]")
			.output()
	};
	let missing = probe().await?;
	assert!(!missing.status.success());
	assert!(
		String::from_utf8_lossy(&missing.stderr).contains(&format!("{secondary}: not listening"))
	);
	let _extra = other.listen(1)?;
	let healthy = probe().await?;
	assert!(
		healthy.status.success(),
		"{}",
		String::from_utf8_lossy(&healthy.stderr)
	);
	let out = String::from_utf8(healthy.stdout)?;
	for addr in [primary, secondary] {
		assert!(out.contains(&format!("{addr}: listening")));
	}
	Ok(())
}

#[tokio::test]
async fn health_does_not_count_as_socks_traffic() -> Result<()> {
	timeout(LIMIT, async {
		let dir = tempfile::tempdir()?;
		let ([socks, stats], _held) = reserve()?;
		let file = dir.path().join("health.yaml");
		fs::write(
			&file,
			format!(
				"dashboard: {{listen: '{stats}'}}\nsocks: {{listen: '{socks}'}}\nupstreams: [{{type: direct}}]"
			),
		)?;
		let probe = || cli("health").arg("-c").arg(&file).output();
		assert!(!probe().await?.status.success());
		let mut child = common::start(cli("run").arg("-c").arg(&file), &[socks, stats]).await?;
		for _ in 0..4 {
			assert!(probe().await?.status.success());
		}
		// Одну настоящую ошибку приветствия SOCKS по-прежнему учитываем.
		let mut invalid = TcpStream::connect(socks).await?;
		invalid.write_u8(4).await?;
		invalid.shutdown().await?;
		loop {
			let (_, body) = request(
				TcpStream::connect(stats).await?,
				"GET /stats.json",
				None,
				200,
			)
			.await?;
			let data: Value = serde_json::from_str(&body)?;
			let traffic = &data["listeners"][0]["traffic"];
			if traffic["errors"].as_u64().unwrap() > 0 {
				assert_eq!(traffic["total"], 1);
				assert_eq!(traffic["errors"], 1);
				break;
			}
			sleep(Duration::from_millis(10)).await;
		}
		child.kill().await?;
		Ok(())
	})
	.await?
}
