mod common;

use anyhow::{Result, ensure};
use axum::body::{Body, to_bytes};
use common::reserve;
use hyper::{Request, StatusCode, header};
use hyper_util::rt::TokioIo;
use std::{fs, net::SocketAddr, os::unix::fs::symlink, path::Path, sync::Arc, time::Duration};
use tokio::{
	io::{AsyncReadExt, AsyncWriteExt},
	net::{TcpListener, TcpStream},
	process::{Child, Command},
	time::timeout,
};
use tokio_rustls::{
	TlsConnector,
	rustls::{
		ClientConfig, RootCertStore,
		pki_types::{CertificateDer, pem::PemObject},
	},
};

const TLS: &str = "tls: {mode: manual, cert: cert.pem, key: key.pem}";
const LOGIN: &str = "auth: {username: alice, password: test}";
const LIMIT: Duration = Duration::from_secs(10);

async fn certificate(path: &Path) -> Result<TlsConnector> {
	let generated = Command::new("openssl")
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
			"/CN=localhost",
			"-addext",
			"subjectAltName=IP:127.0.0.1",
			"-addext",
			"basicConstraints=critical,CA:FALSE",
			"-keyout",
			"key.pem",
			"-out",
			"cert.pem",
		])
		.output()
		.await?;
	ensure!(
		generated.status.success(),
		"openssl: {}",
		String::from_utf8_lossy(&generated.stderr)
	);
	let mut roots = RootCertStore::empty();
	roots.add(CertificateDer::from_pem_file(path.join("cert.pem"))?)?;
	let cfg = ClientConfig::builder_with_provider(Arc::new(
		tokio_rustls::rustls::crypto::aws_lc_rs::default_provider(),
	))
	.with_safe_default_protocol_versions()?
	.with_root_certificates(roots)
	.with_no_client_auth();
	Ok(TlsConnector::from(Arc::new(cfg)))
}

fn cli(path: &Path, action: &str, file: &str) -> Command {
	let mut cmd = common::cli(action);
	cmd.current_dir(path).args(["-c", file]);
	cmd
}

async fn start(
	path: &Path,
	file: &str,
	config: impl FnOnce(SocketAddr) -> String,
) -> Result<(Child, SocketAddr)> {
	let ([addr], _held) = reserve()?;
	fs::write(path.join(file), config(addr))?;
	let child = common::start(&mut cli(path, "run", file), &[addr]).await?;
	Ok((child, addr))
}

async fn request(
	tls: &TlsConnector,
	addr: SocketAddr,
	method: &str,
	uri: &str,
) -> Result<(StatusCode, header::HeaderMap, String)> {
	let io = tls
		.connect(addr.ip().into(), TcpStream::connect(addr).await?)
		.await?;
	let (mut client, conn) = hyper::client::conn::http1::handshake(TokioIo::new(io)).await?;
	tokio::spawn(conn);
	let req = Request::builder()
		.method(method)
		.uri(uri)
		.header(header::HOST, addr.to_string());
	let res = client.send_request(req.body(Body::empty())?).await?;
	let (parts, body) = res.into_parts();
	let body = to_bytes(Body::new(body), 128 * 1024).await?;
	Ok((
		parts.status,
		parts.headers,
		String::from_utf8(body.to_vec())?,
	))
}

#[tokio::test]
async fn requires_auth_tls_and_separate_public_directory() -> Result<()> {
	let home = tempfile::tempdir()?;
	let path = home.path();
	certificate(path).await?;
	fs::create_dir(path.join("site"))?;
	fs::write(path.join("site/index.html"), "hello")?;
	fs::write(path.join("index.html"), "private")?;
	fs::create_dir(path.join("empty"))?;
	symlink("site", path.join("link"))?;
	symlink("../index.html", path.join("empty/index.html"))?;
	for (tls, auth, dir) in [
		("", LOGIN, "site"),
		(TLS, "", "site"),
		(TLS, LOGIN, "."),
		(TLS, LOGIN, "link"),
		(TLS, LOGIN, "empty"),
		(TLS, LOGIN, "missing"),
	] {
		fs::write(
			path.join("bad.yaml"),
			format!(
				"http:\n  listen: 127.0.0.1:12345\n  {tls}\n  {auth}\n  site: {{directory: '{dir}'}}\nupstreams: [{{type: direct}}]\n"
			),
		)?;
		assert!(
			!cli(path, "check", "bad.yaml")
				.output()
				.await?
				.status
				.success(),
			"{tls} {auth} {dir}"
		);
	}
	Ok(())
}

#[tokio::test]
async fn website_and_authenticated_connect_on_one_tls_listener() -> Result<()> {
	timeout(LIMIT, exercise()).await?
}

async fn exercise() -> Result<()> {
	let home = tempfile::tempdir()?;
	let path = home.path();
	let tls = certificate(path).await?;
	fs::create_dir_all(path.join("site/assets"))?;
	fs::write(path.join("site/index.html"), "hello")?;
	fs::write(path.join("site/assets/main.css"), "body{}")?;
	fs::write(path.join("site/.hidden.txt"), "private")?;
	fs::write(path.join("private.txt"), "private")?;
	symlink("../private.txt", path.join("site/asset.txt"))?;
	symlink("..", path.join("site/up"))?;
	let key = Command::new("ssh-keygen")
		.current_dir(path)
		.args(["-q", "-t", "ed25519", "-N", "", "-C", "", "-f", "ssh"])
		.status()
		.await?;
	ensure!(key.success(), "ssh-keygen failed");
	let public = fs::read_to_string(path.join("ssh.pub"))?;
	let (_server, https) = start(path, "server.yaml", |addr| {
		format!(
			"http:\n  listen: '{addr}'\n  {LOGIN}\n  {TLS}\n  site: {{directory: site}}\nupstreams: [{{type: direct}}]\n"
		)
	}).await?;
	let (status, headers, body) = request(&tls, https, "GET", "/").await?;
	assert_eq!(status, StatusCode::OK);
	assert!(!headers.contains_key(header::PROXY_AUTHENTICATE));
	assert_eq!(body, "hello");
	let (status, headers, body) = request(&tls, https, "HEAD", "/assets/main.css?v=1").await?;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(headers[header::CONTENT_LENGTH], "6");
	assert!(
		headers[header::CONTENT_TYPE]
			.to_str()?
			.starts_with("text/css")
	);
	assert!(body.is_empty());
	assert_eq!(
		request(&tls, https, "POST", "/").await?.0,
		StatusCode::METHOD_NOT_ALLOWED
	);
	for uri in [
		"/missing.txt",
		"/%2e%2e/private.txt",
		"/assets/..%2f../private.txt",
		"/%2ehidden.txt",
		"/asset.txt",
		"/up/private.txt",
		"//private.txt",
		"/assets/",
	] {
		let (status, _, body) = request(&tls, https, "GET", uri).await?;
		assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
		assert!(!body.contains("private"));
	}
	fs::rename(path.join("site"), path.join("original"))?;
	symlink(".", path.join("site"))?;
	assert_eq!(
		request(&tls, https, "GET", "/private.txt").await?.0,
		StatusCode::NOT_FOUND
	);
	assert_eq!(request(&tls, https, "GET", "/").await?.2, "hello");

	let target = TcpListener::bind("127.0.0.1:0").await?;
	let dest = target.local_addr()?;
	for (method, uri) in [
		("CONNECT", dest.to_string()),
		("GET", format!("http://{dest}/")),
	] {
		let (status, _, body) = request(&tls, https, method, &uri).await?;
		assert_eq!(status, StatusCode::PROXY_AUTHENTICATION_REQUIRED);
		assert!(!body.contains("alice") && !body.contains("test"));
	}
	for (ca, auth) in [
		("", LOGIN),
		("caFile: cert.pem", ""),
		(
			"caFile: cert.pem",
			"auth: {username: alice, password: fail}",
		),
	] {
		let (_client, socks) = start(path, "no-access.yaml", |addr| {
			format!(
				"socks: {{listen: '{addr}'}}\nupstreams:\n  - type: https\n    address: '{https}'\n    {ca}\n    {auth}\n"
			)
		}).await?;
		assert!(
			tokio_socks::tcp::Socks5Stream::connect(socks, dest)
				.await
				.is_err()
		);
	}
	let ssh = TcpListener::bind("127.0.0.1:0").await?;
	let ssh_port = ssh.local_addr()?.port();
	let (_client, socks) = start(path, "client.yaml", |addr| {
		format!(
			"socks: {{listen: '{addr}'}}
upstreams:
  - type: ssh
    host: 127.0.0.1
    port: {ssh_port}
    username: user
    privateKey: ssh
    serverHostKey: '{}'
    pool: {{timeout: 1s}}
  - type: https
    address: '{https}'
    caFile: cert.pem
    {LOGIN}
",
			public.trim()
		)
	})
	.await?;
	let (incoming, conn) = tokio::join!(
		async { ssh.accept().await.map(drop) },
		tokio_socks::tcp::Socks5Stream::connect(socks, dest)
	);
	incoming?;
	let mut conn = conn?;
	let (mut peer, _) = target.accept().await?;
	conn.write_all(b"ping").await?;
	let mut data = [0; 4];
	peer.read_exact(&mut data).await?;
	assert_eq!(&data, b"ping");
	peer.write_all(b"pong").await?;
	conn.read_exact(&mut data).await?;
	assert_eq!(&data, b"pong");
	Ok(())
}

#[tokio::test]
async fn embedded_site_needs_no_volume_and_keeps_proxy_auth() -> Result<()> {
	let home = tempfile::tempdir()?;
	let path = home.path();
	let tls = certificate(path).await?;
	for theme in [
		"aggregates",
		"timber",
		"ceramics",
		"native-plants",
		"architectural-photo",
	] {
		let (_server, https) = timeout(LIMIT, start(path,"server.yaml",|addr|format!(
			"http:\n  listen: '{addr}'\n  {LOGIN}\n  {TLS}\n  site: {{theme: {theme}}}\nupstreams: [{{type: direct}}]\n"))).await??;
		for route in [
			"/",
			"/ru/",
			"/zh-CN/",
			"/en/collection/",
			"/ru/journal/",
			"/en/tool/",
		] {
			let (status, headers, html) = request(&tls, https, "GET", route).await?;
			assert_eq!(status, StatusCode::OK, "{theme} {route}");
			assert!(!html.contains("Retriever") && html.contains("<h1"));
			assert_eq!(
				headers[header::CONTENT_LENGTH].to_str()?,
				html.len().to_string()
			);
		}
		for route in ["/site.css", "/cover.webp", "/tool.js", "/favicon.svg"] {
			let (status, headers, body) = request(&tls, https, "HEAD", route).await?;
			assert_eq!(status, StatusCode::OK, "{theme} {route}");
			assert!(
				headers[header::CONTENT_LENGTH].to_str()?.parse::<u64>()? > 0 && body.is_empty()
			);
		}
		for missing in [
			"/book.json",
			"/../server.yaml",
			"/%2e%2e/key.pem",
			"/.git/config",
		] {
			assert_eq!(
				request(&tls, https, "GET", missing).await?.0,
				StatusCode::NOT_FOUND
			);
		}
		let (status, headers, _) = request(&tls, https, "CONNECT", "127.0.0.1:1").await?;
		assert_eq!(status, StatusCode::PROXY_AUTHENTICATION_REQUIRED);
		assert!(
			!headers[header::PROXY_AUTHENTICATE]
				.to_str()?
				.contains("Retriever")
		);
	}
	Ok(())
}

#[tokio::test]
async fn rejects_invalid_site_settings() -> Result<()> {
	let home = tempfile::tempdir()?;
	let path = home.path();
	certificate(path).await?;
	for site in [
		"{}",
		"{theme: invalid}",
		"{theme: ceramics, directory: site}",
	] {
		fs::write(
			path.join("bad.yaml"),
			format!(
				"http:\n  listen: '127.0.0.1:3000'\n  {LOGIN}\n  {TLS}\n  site: {site}\nupstreams: [{{type: direct}}]\n"
			),
		)?;
		assert!(
			!cli(path, "check", "bad.yaml")
				.output()
				.await?
				.status
				.success()
		);
	}
	Ok(())
}

#[tokio::test]
async fn tls_failure_and_success_count_once_in_both_reports() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let tls = certificate(dir.path()).await?;
	let ([mirror, dashboard, metrics], _held) = reserve()?;
	let cfg = format!(
		"mirror: {{listen: '{mirror}', publicUrl: 'https://{mirror}', auth: {{enabled: false}}, {TLS}}}
dashboard: {{listen: '{dashboard}'}}
metrics: {{listen: '{metrics}'}}
upstreams: [{{type: direct}}]"
	);
	fs::write(dir.path().join("mirror.yaml"), cfg)?;
	let mut process = common::start(
		&mut cli(dir.path(), "run", "mirror.yaml"),
		&[mirror, dashboard, metrics],
	)
	.await?;
	async fn get(addr: SocketAddr, path: &str) -> Result<String> {
		let mut socket = TcpStream::connect(addr).await?;
		socket
			.write_all(
				format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n")
					.as_bytes(),
			)
			.await?;
		let mut data = String::new();
		socket.read_to_string(&mut data).await?;
		Ok(data.split_once("\r\n\r\n").unwrap().1.to_owned())
	}
	timeout(LIMIT, async {
		let mut failed = TcpStream::connect(mirror).await?;
		failed.shutdown().await?;
		failed.read_to_end(&mut Vec::new()).await?;
		assert_eq!(
			request(&tls, mirror, "GET", "/v2/").await?.0,
			StatusCode::OK
		);
		loop {
			let json: serde_json::Value =
				serde_json::from_str(&get(dashboard, "/stats.json").await?)?;
			if json["totals"]["errors"] == 0 || json["totals"]["active"] != 0 {
				tokio::time::sleep(Duration::from_millis(10)).await;
				continue;
			}
			for row in [&json["totals"], &json["listeners"][0]["traffic"]] {
				assert_eq!(row["errors"], 1);
				assert_eq!(row["total"], 2);
				assert_eq!(row["active"], 0);
			}
			break;
		}
		let prometheus = get(metrics, "/metrics").await?;
		for line in [
			"retriever_connections_total{service=\"mirror\"} 2",
			"retriever_connection_errors_total{service=\"mirror\"} 1",
			"retriever_listener_connections_total{listener=\"mirror\",type=\"mirror\"} 2",
			"retriever_listener_connection_errors_total{listener=\"mirror\",type=\"mirror\"} 1",
		] {
			assert!(prometheus.lines().any(|entry| entry == line), "{line}");
		}
		Ok::<_, anyhow::Error>(())
	})
	.await??;
	process.kill().await?;
	Ok(())
}
