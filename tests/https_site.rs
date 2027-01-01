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
			"subjectAltName=IP:127.0.0.1,DNS:proxy.example.com",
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

#[tokio::test]
async fn telegram_web_https_routes_once_and_replays_lost_responses() -> Result<()> {
	// Вектор WEB v1 из telegramdesktop/tproxy-server, PROTOCOL.md.
	const BRIDGE: &str = "/?bridge=IpJrt3e7sKtzPyoXy6w-Zj6GGEvsvclN66JzQEfPYLA";
	const SESSION: &str = "/api/v1/session";
	const HELLO: &[u8] = &[16, 0, 0, 0, 0, 0, 0, 1, 1];
	let home = tempfile::tempdir()?;
	let path = home.path();
	let tls = certificate(path).await?;
	let selected = TcpListener::bind("127.0.0.1:0").await?;
	let unused = TcpListener::bind("127.0.0.1:0").await?;
	let (mut process, addr) = start(path, "web.yaml", |addr| {
		format!(
			"
listeners:
  - name: tg
    type: telegramWeb
    listen: {addr}
    domain: proxy.example.com
    keys: [{{name: phone, secret: dd000102030405060708090a0b0c0d0e0f}}, {{name: laptop, secret: dd11111111111111111111111111111111}}]
    via: [chosen]
    site: {{theme: ceramics}}
    {TLS}
upstreams:
  - {{type: socks5, name: other, address: '{}'}}
  - {{type: socks5, name: chosen, address: '{}'}}
",
			unused.local_addr().unwrap(),
			selected.local_addr().unwrap()
		)
	})
	.await?;
	let send =
		async |method: &str, path: &str, bearer: &str, extra: &[(&str, &str)], data: &[u8]| {
			let io = tls
				.connect(
					"proxy.example.com".try_into()?,
					TcpStream::connect(addr).await?,
				)
				.await?;
			let (mut client, conn) =
				hyper::client::conn::http1::handshake(TokioIo::new(io)).await?;
			tokio::spawn(conn);
			let mut req = Request::builder()
				.method(method)
				.uri(path)
				.header(header::HOST, "proxy.example.com")
				.header(header::CONTENT_TYPE, "application/octet-stream");
			if !bearer.is_empty() {
				req = req.header(header::AUTHORIZATION, format!("Bearer {bearer}"));
			}
			for &(key, value) in extra {
				if key.eq_ignore_ascii_case("host") {
					req.headers_mut().unwrap().remove(header::HOST);
				}
				req = req.header(key, value);
			}
			let res = client
				.send_request(req.body(Body::from(data.to_vec()))?)
				.await?;
			let (parts, body) = res.into_parts();
			let body = to_bytes(Body::new(body), 128 * 1024).await?;
			Ok::<_, anyhow::Error>((parts, body))
		};
	timeout(LIMIT, async {
		let (site, public) = send("GET", "/", "", &[], &[]).await?;
		assert_eq!(site.status, 200);
		assert_eq!(send("GET", "/?bridge=wrong", "", &[], &[]).await?.1, public);
		assert_eq!(
			send("GET", BRIDGE, "", &[("host", "wrong.example.com")], &[])
				.await?
				.0
				.status,
			StatusCode::MISDIRECTED_REQUEST
		);
		assert!(
			tls.connect(addr.ip().into(), TcpStream::connect(addr).await?)
				.await
				.is_err()
		);
		let (page, html) = send("GET", BRIDGE, "", &[], &[]).await?;
		assert_eq!(page.headers[header::CACHE_CONTROL], "no-store");
		let text = std::str::from_utf8(&html)?;
		assert!(!text.contains("dd00010203") && !text.contains("__NONCE__"));
		let nonce = text
			.split_once("nonce=\"")
			.unwrap()
			.1
			.split('"')
			.next()
			.unwrap();
		assert!(
			page.headers[header::CONTENT_SECURITY_POLICY]
				.to_str()?
				.contains(&format!("'nonce-{nonce}'"))
		);
		let token = regex::Regex::new(r"'([A-Za-z0-9_-]{43})'")?
			.captures(text)
			.unwrap();
		let bootstrap = &token[1];
		for (headers, data) in [
			(&[("cookie", "x=1")][..], HELLO),
			(&[][..], &HELLO[..8]),
			(&[][..], &[0; 65][..]),
		] {
			assert_eq!(
				send("POST", SESSION, bootstrap, headers, data)
					.await?
					.0
					.status,
				404
			);
		}
		let (create, welcome) = send("POST", SESSION, bootstrap, &[], HELLO).await?;
		assert_eq!(create.status, 200);
		assert_eq!(create.headers["x-carrier-mode"], "https");
		assert_eq!(welcome.as_ref(), &[17, 0, 0, 0, 0, 0, 0, 0]);
		let id = create.headers["x-session-token"].to_str()?;
		assert_ne!(id, bootstrap);
		assert_eq!(
			send("POST", SESSION, bootstrap, &[], HELLO)
				.await?
				.0
				.headers["x-session-token"],
			id
		);
		let mut batch = vec![1, 0, 0, 1, 0, 0, 0, 0, 2, 0, 0, 1, 0, 0, 0, 72];
		batch.extend(
			base16ct::lower::decode_vec(concat!(
				"000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
				"202122232425262728292a2b2c2d2e2f30313233343536377fb7a7adbb0893db39abb80875040229"
			))
			.unwrap(),
		);
		let up =
			async |seq: &str| send("POST", "/api/v1/up", id, &[("x-up-seq", seq)], &batch).await;
		assert_eq!(up("2").await?.0.status, 404);
		for _ in 0..2 {
			let (ack, _) = up("1").await?;
			assert_eq!(ack.status, 204);
			assert_eq!(ack.headers["x-up-ack"], "1");
		}
		let mut remote = selected.accept().await?.0;
		let mut hello = [0; 3];
		remote.read_exact(&mut hello).await?;
		assert_eq!(hello, [5, 1, 0]);
		remote.write_all(&[5, 0]).await?;
		let mut connect = [0; 10];
		remote.read_exact(&mut connect).await?;
		assert_eq!(connect, [5, 1, 0, 1, 149, 154, 167, 51, 1, 187]);
		remote.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 80]).await?;
		remote.read_exact(&mut [0; 72]).await?;
		let down = async || send("POST", "/api/v1/down", id, &[("x-down-cursor", "0")], &[]).await;
		let (reply, frames) = down().await?;
		assert_eq!(reply.status, 200);
		assert_eq!(reply.headers["x-down-cursor"], "1");
		assert_eq!(&frames[..8], &[4, 0, 0, 1, 0, 0, 0, 4]);
		assert_eq!(down().await?.1, frames);
		#[cfg(target_os = "linux")]
		{
			use retriever_core::engine;
			let yaml = fs::read_to_string(path.join("web.yaml"))?;
			let web = engine::telegram_web_access(&engine::document(&yaml)?)?
				.remove(0)
				.local();
			assert!(web.online());
			let get_token = async |url: &str| {
				let (_, html) = send("GET", url, "", &[], &[]).await?;
				let token = regex::Regex::new(r"'([A-Za-z0-9_-]{43})'")?
					.captures(std::str::from_utf8(&html)?)
					.unwrap();
				Ok::<_, anyhow::Error>(token[1].to_owned())
			};
			let second = "/?bridge=NO4gF4n_ArIO4N3QNoY_wxYkTIqSkevwd3g-A_DHV58";
			let other = get_token(second).await?;
			let other_session = send("POST", SESSION, &other, &[], HELLO).await?.0;
			let other_id = other_session.headers["x-session-token"].to_str()?;
			let pending = get_token(BRIDGE).await?;
			let rows = web.list()?;
			assert_eq!(rows.len(), 2);
			assert_eq!((rows[0].sessions, rows[0].ips, rows[0].upload), (1, 1, 72));
			assert_eq!((rows[1].sessions, rows[1].upload), (1, 0));
			assert!(rows[0].last_used.is_some());
			assert!(!format!("{rows:?}").contains("dd000102"));
			assert!(
				web.link(&rows[1].id)?
					.ends_with("dd11111111111111111111111111111111")
			);
			// После 100 Continue сервер уже ждёт тело. Отзыв должен прервать
			// чтение раньше 15-секундного таймаута.
			let partial = async |url: &str, bearer: &str| {
				let mut io = tls
					.connect(
						"proxy.example.com".try_into()?,
						TcpStream::connect(addr).await?,
					)
					.await?;
				let headers = format!(
					"POST {url} HTTP/1.1\r\nHost: proxy.example.com\r\n\
					 Authorization: Bearer {bearer}\r\nX-Up-Seq: 2\r\n\
					 Content-Type: application/octet-stream\r\nContent-Length: 9\r\n\
					 Expect: 100-continue\r\n\r\n"
				);
				io.write_all(headers.as_bytes()).await?;
				io.flush().await?;
				let mut ready = [0; 25];
				io.read_exact(&mut ready).await?;
				assert_eq!(&ready, b"HTTP/1.1 100 Continue\r\n\r\n");
				Ok::<_, anyhow::Error>(io)
			};
			let pending_hello = partial(SESSION, &pending).await?;
			let replay_hello = partial(SESSION, bootstrap).await?;
			let pending_up = partial("/api/v1/up", id).await?;
			// Утечка ключа phone. Логические сеансы, повторы HELLO, ожидающий токен
			// и уже открытое TCP-соединение закрываются до ответа управляющему процессу.
			let blocked = web.set_enabled(&rows[0].id, false)?;
			for mut request in [pending_hello, replay_hello, pending_up] {
				let mut response = [0; 12];
				timeout(Duration::from_secs(2), request.read_exact(&mut response)).await??;
				assert_eq!(&response, b"HTTP/1.1 404");
			}
			assert!(!blocked.enabled);
			assert_eq!((blocked.sessions, blocked.ips), (0, 0));
			assert!(web.link(&blocked.id).is_err());
			assert!(web.set_enabled(&rows[0].id, true).is_err());
			assert_eq!(send("GET", BRIDGE, "", &[], &[]).await?.1, public);
			assert_ne!(up("1").await?.0.status, 204);
			assert_eq!(remote.read(&mut [0; 1]).await?, 0);
			let restored = web.set_enabled(&blocked.id, true)?;
			assert!(restored.enabled);
			for old in [bootstrap, pending.as_str()] {
				assert_ne!(send("POST", SESSION, old, &[], HELLO).await?.0.status, 200);
			}
			assert_eq!(
				send("POST", SESSION, &other, &[], HELLO).await?.0.headers["x-session-token"],
				other_id
			);
			assert_eq!(
				send("DELETE", SESSION, other_id, &[], &[]).await?.0.status,
				204
			);
			assert_eq!(
				send("POST", SESSION, &other, &[], HELLO).await?.0.status,
				404
			);
			assert!(get_token(BRIDGE).await.is_ok());
			web.set_enabled(&restored.id, false)?;
			assert_eq!(fs::read_to_string(path.join("web.yaml"))?, yaml);
			process.kill().await?;
			process = common::start(&mut cli(path, "run", "web.yaml"), &[addr]).await?;
			let fresh = web.list()?;
			assert!(fresh[0].enabled && fresh[0].last_used.is_none());
			assert_eq!(fresh[0].upload, 0);
			assert!(web.set_enabled(&restored.id, false).is_err());
			assert!(get_token(BRIDGE).await.is_ok());
		}
		#[cfg(not(target_os = "linux"))]
		{
			assert_eq!(send("DELETE", SESSION, id, &[], &[]).await?.0.status, 204);
			assert_eq!(remote.read(&mut [0; 1]).await?, 0);
		}
		assert!(
			timeout(Duration::from_millis(30), unused.accept())
				.await
				.is_err()
		);
		Ok::<_, anyhow::Error>(())
	})
	.await??;
	process.kill().await?;
	Ok(())
}

#[tokio::test]
async fn telegram_web_rebind_preserves_revocation_and_accepts_new_keys() -> Result<()> {
	use retriever_core::engine;
	use serde_json::json;
	let dir = tempfile::tempdir()?;
	let path = dir.path();
	certificate(path).await?;
	let ([a, b], _held) = reserve()?;
	let original = json!({
		"name":"first","type":"telegramWeb","listen":a,
		"domain":"Proxy.Example.com.",
		"keys":[{"name":"old","secret":"dd000102030405060708090a0b0c0d0e0f"}],
		"tls":{"mode":"manual","cert":path.join("cert.pem"),"key":path.join("key.pem")},
		"site":{"theme":"ceramics"}
	});
	let mut moved = original.clone();
	moved["name"] = json!("second");
	moved["listen"] = json!(b);
	moved["domain"] = json!("proxy.example.com");
	moved["keys"] = json!([
		{"name":"new","secret":"dd11111111111111111111111111111111"},
		{"name":"renamed","secret":"dd000102030405060708090a0b0c0d0e0f"}
	]);
	let document = |listeners| {
		noyalib::to_value(&json!({"listeners":listeners,"upstreams":[{"type":"direct"}]}))
	};
	let base = document(json!([original]))?;
	let trial = document(json!([moved]))?;
	let both = document(json!([original, moved]))?;
	let first = engine::telegram_web_access(&base)?.remove(0);
	let second = engine::telegram_web_access(&trial)?.remove(0);
	let engine = engine::Engine::start(base.clone()).await?;
	let key = first.list()?.remove(0);
	first.set_enabled(&key.id, false)?;
	engine.apply(trial, true).await?;
	let keys = second.list()?;
	assert!(second.online() && keys[0].enabled && !keys[1].enabled);
	assert!(
		second
			.link(&keys[0].id)?
			.ends_with("dd11111111111111111111111111111111")
	);
	assert!(second.link(&keys[1].id).is_err());
	engine.apply(both, true).await?;
	assert!(first.online() && second.online());
	let id = first.list()?.remove(0).id;
	first.set_enabled(&id, true)?;
	assert!(second.set_enabled(&keys[1].id, false).is_err());
	let fresh = second.list()?;
	assert!(fresh[1].enabled);
	second.set_enabled(&fresh[1].id, false)?;
	assert!(!first.list()?[0].enabled && second.list()?[0].enabled);
	engine.apply(base, false).await?;
	assert!(first.online() && !first.list()?[0].enabled);
	engine.stop().await
}

#[tokio::test]
async fn telegram_web_http2_negotiates_and_validates_lanes() -> Result<()> {
	let home = tempfile::tempdir()?;
	let path = home.path();
	certificate(path).await?;
	let mut roots = RootCertStore::empty();
	roots.add(CertificateDer::from_pem_file(path.join("cert.pem"))?)?;
	let mut tls = ClientConfig::builder_with_provider(Arc::new(
		tokio_rustls::rustls::crypto::aws_lc_rs::default_provider(),
	))
	.with_safe_default_protocol_versions()?
	.with_root_certificates(roots)
	.with_no_client_auth();
	tls.alpn_protocols = vec![b"h2".to_vec()];
	let (mut process, addr) = start(path, "web-h2.yaml", |addr| {
		format!(
			"
listeners:
  - name: tg
    type: telegramWeb
    listen: {addr}
    domain: proxy.example.com
    keys: [{{name: phone, secret: dd000102030405060708090a0b0c0d0e0f}}, {{name: laptop, secret: dd11111111111111111111111111111111}}]
    limits: {{maxStreams: 1, maxPendingBootstraps: 1}}
    site: {{theme: ceramics}}
    {TLS}
upstreams: [{{type: direct}}]
"
		)
	})
	.await?;
	timeout(LIMIT, async {
		let io = TlsConnector::from(Arc::new(tls))
			.connect(
				"proxy.example.com".try_into()?,
				TcpStream::connect(addr).await?,
			)
			.await?;
		assert_eq!(io.get_ref().1.alpn_protocol(), Some(b"h2".as_slice()));
		let (client, conn) = hyper::client::conn::http2::handshake(
			hyper_util::rt::TokioExecutor::new(),
			TokioIo::new(io),
		)
		.await?;
		tokio::spawn(conn);
		let send = async |path: &str, bearer: &str, headers: &[(&str, &str)], data: &[u8]| {
			let mut request = Request::builder()
				.method(if bearer.is_empty() { "GET" } else { "POST" })
				.uri(format!("https://proxy.example.com{path}"))
				.header(header::CONTENT_TYPE, "application/octet-stream");
			if !bearer.is_empty() {
				request = request.header(header::AUTHORIZATION, format!("Bearer {bearer}"));
			}
			for &(k, v) in headers {
				request = request.header(k, v);
			}
			let (parts, body) = client
				.clone()
				.send_request(request.body(Body::from(data.to_vec()))?)
				.await?
				.into_parts();
			let body = to_bytes(Body::new(body), 128 * 1024).await?;
			Ok::<_, anyhow::Error>((parts, body))
		};
		let (public, html) = send("/ru/", "", &[], &[]).await?;
		assert_eq!(public.status, 200);
		assert!(!std::str::from_utf8(&html)?.contains("TelegramWebProxy"));
		let bridge = "/?bridge=IpJrt3e7sKtzPyoXy6w-Zj6GGEvsvclN66JzQEfPYLA";
		let (page, html) = send(bridge, "", &[], &[]).await?;
		assert_eq!(page.status, 200);
		assert_eq!(send(bridge, "", &[], &[]).await?.0.status, 503);
		let token = regex::Regex::new(r"'([A-Za-z0-9_-]{43})'")?
			.captures(std::str::from_utf8(&html)?)
			.unwrap();
		let (session, _) = send(
			"/api/v1/session",
			&token[1],
			&[],
			&[16, 0, 0, 0, 0, 0, 0, 1, 1],
		)
		.await?;
		assert_eq!(session.headers["x-carrier-mode"], "https-lanes");
		let id = session.headers["x-session-token"].to_str()?;
		let open = [1, 0, 0, 1, 0, 0, 0, 0];
		let up = async |lane: &str, data: &[u8]| {
			send(
				"/api/v1/up",
				id,
				&[("x-up-seq", "1"), ("x-lane-id", lane)],
				data,
			)
			.await
		};
		assert_eq!(
			send("/api/v1/up", id, &[("x-up-seq", "1")], &open)
				.await?
				.0
				.status,
			404
		);
		for invalid in ["01", "-1", "16777216"] {
			assert_eq!(up(invalid, &open).await?.0.status, 404);
		}
		assert_eq!(up("1", &open).await?.0.status, 204);
		let rejected = [1, 0, 0, 2, 0, 0, 0, 0];
		assert_eq!(up("2", &rejected).await?.0.status, 204);
		let down = async |cursor: &str| {
			send(
				"/api/v1/down",
				id,
				&[("x-down-cursor", cursor), ("x-lane-id", "2")],
				&[],
			)
			.await
		};
		for _ in 0..2 {
			let (head, close) = down("0").await?;
			assert_eq!(head.headers["x-down-cursor"], "1");
			assert_eq!(&close[..], &[3, 0, 0, 2, 0, 0, 0, 0]);
		}
		assert_eq!(down("1").await?.0.headers["x-lane-closed"], "1");
		assert_eq!(up("2", &rejected).await?.0.status, 204);
		Ok::<_, anyhow::Error>(())
	})
	.await??;
	process.kill().await?;
	Ok(())
}
