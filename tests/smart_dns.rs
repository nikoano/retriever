mod common;

use anyhow::{Result, ensure};
use axum::body::{Body, to_bytes};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use common::reserve;
use hickory_proto::{
	op::{Message, Query, ResponseCode},
	rr::{Name, RecordType},
};
use hyper::{Request, StatusCode};
use hyper_util::rt::{TokioExecutor, TokioIo};
use std::{fs, net::SocketAddr, path::Path, sync::Arc, time::Duration};
use tokio::{
	io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
	net::{TcpListener, TcpStream},
	process::Command,
	time::timeout,
};
use tokio_rustls::{
	TlsConnector,
	client::TlsStream,
	rustls::{
		ClientConfig, RootCertStore,
		pki_types::{CertificateDer, pem::PemObject},
	},
};

fn command(path: &Path, action: &str) -> Command {
	let mut cmd = common::cli(action);
	cmd.current_dir(path).args(["-c", "smart.yaml"]);
	cmd
}

async fn cert(path: &Path) -> Result<ClientConfig> {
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
			"/CN=dns.example.org",
			"-addext",
			"subjectAltName=DNS:dns.example.org,DNS:mirror.example.org",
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
	Ok(ClientConfig::builder_with_provider(Arc::new(
		tokio_rustls::rustls::crypto::aws_lc_rs::default_provider(),
	))
	.with_safe_default_protocol_versions()?
	.with_root_certificates(roots)
	.with_no_client_auth())
}

async fn connect(
	addr: SocketAddr,
	client: &ClientConfig,
	host: &'static str,
	alpn: &[u8],
) -> Result<TlsStream<TcpStream>> {
	connect_from(addr, client, host, alpn, "127.0.0.1:0").await
}

async fn connect_from(
	addr: SocketAddr,
	client: &ClientConfig,
	host: &'static str,
	alpn: &[u8],
	local: &str,
) -> Result<TlsStream<TcpStream>> {
	let mut cfg = client.clone();
	cfg.alpn_protocols = vec![alpn.to_vec()];
	let socket = tokio::net::TcpSocket::new_v4()?;
	socket.bind(local.parse()?)?;
	let stream = socket.connect(addr).await?;
	Ok(TlsConnector::from(Arc::new(cfg))
		.connect(host.try_into()?, stream)
		.await?)
}

fn query(kind: RecordType) -> Result<Vec<u8>> {
	let mut query = Message::query();
	query.metadata.id = 73;
	query.add_query(Query::query(Name::from_ascii("sub.example.net.")?, kind));
	Ok(query.to_vec()?)
}

fn check(data: &[u8]) -> Result<()> {
	let reply = Message::from_vec(data)?;
	assert_eq!(reply.metadata.id, 73);
	assert_eq!(reply.response_code, ResponseCode::NoError);
	assert_eq!(reply.answers.len(), 1);
	assert_eq!(
		reply.answers[0].data.ip_addr(),
		Some("192.0.2.123".parse()?)
	);
	Ok(())
}

#[tokio::test]
async fn smart_dns_with_shared_https_mirror() -> Result<()> {
	timeout(Duration::from_secs(30), run()).await?
}

#[tokio::test]
async fn five_tls_names_and_smart_dns_fallback_share_one_port() -> Result<()> {
	timeout(Duration::from_secs(30), shared_tls(true)).await?
}

#[tokio::test]
async fn shared_tls_without_smart_dns() -> Result<()> {
	timeout(Duration::from_secs(30), shared_tls(false)).await?
}

#[tokio::test]
async fn shared_port_reload_preserves_unchanged_routes_and_restores_failed_changes() -> Result<()> {
	use retriever_core::engine;
	retriever_core::init();
	let dir = tempfile::tempdir()?;
	let tls = cert(dir.path()).await?;
	let ([addr], _held) = reserve()?;
	let root = dir.path().display();
	let doc = engine::document(&format!(
		r#"
upstreams: [{{type: direct}}]
listeners:
  - name: tg
    type: telegramWeb
    listen: '{addr}'
    domain: dns.example.org
    keys: [{{name: phone, secret: dd000102030405060708090a0b0c0d0e0f}}]
    site: {{theme: ceramics}}
    tls: {{mode: manual, cert: '{root}/cert.pem', key: '{root}/key.pem'}}
  - name: edge
    type: https
    listen: '{addr}'
    tls: {{mode: manual, domain: mirror.example.org, cert: '{root}/cert.pem', key: '{root}/key.pem'}}
"#
	))?;
	let original = engine::telegram_web_access(&doc)?.remove(0);
	let running = engine::Engine::start(doc.clone()).await?;
	let id = original.list()?[0].id.clone();
	let disabled = original.set_enabled(&id, false)?;
	let mut reversed = doc.clone();
	reversed["listeners"].as_sequence_mut().unwrap().reverse();
	running.apply(reversed, true).await?;
	assert_eq!(original.list()?[0].id, disabled.id);
	// Переход на одиночный вход и возврат меняют обработчик порта, но не снимают отзыв.
	for (disabled, allowed, wrong) in [
		("edge", "dns.example.org", "mirror.example.org"),
		("tg", "mirror.example.org", "dns.example.org"),
	] {
		let single = engine::active_listeners(doc.clone(), &[disabled.into()])?.unwrap();
		running.apply(single, true).await?;
		connect(addr, &tls, allowed, b"http/1.1").await?;
		// Оба имени покрыты одним сертификатом. Отключённое имя обязан отвергнуть сервер.
		assert!(connect(addr, &tls, wrong, b"http/1.1").await.is_err());
		let mut no_name = tls.clone();
		no_name.enable_sni = false;
		assert!(connect(addr, &no_name, allowed, b"http/1.1").await.is_err());
		if disabled == "edge" {
			assert!(!original.list()?[0].enabled);
		}
	}
	running.apply(doc.clone(), false).await?;
	assert!(!original.list()?[0].enabled);
	let blocked = TcpListener::bind("127.0.0.1:0").await?;
	let mut bad = doc.clone();
	bad["listeners"][1]["listen"] = noyalib::Value::String(blocked.local_addr()?.to_string());
	assert!(running.apply(bad, true).await.is_err());
	assert!(original.online() && !original.list()?[0].enabled);
	let _tg = connect(addr, &tls, "dns.example.org", b"h2").await?;
	let _proxy = connect(addr, &tls, "mirror.example.org", b"http/1.1").await?;
	running.stop().await
}

async fn shared_tls(smart: bool) -> Result<()> {
	const FIRST: &str = "proxy.example.com";
	const SECOND: &str = "second.example.org";
	const PROXY: &str = "connect.example.org";
	const MIRROR: &str = "mirror.example.org";
	const DNS: &str = "dns.example.org";
	const UNKNOWN: &str = "unassigned.invalid";
	let root = tempfile::tempdir()?;
	let dir = root.path();
	let ([addr, metrics], _held) = reserve()?;
	let resolver = TcpListener::bind("127.0.0.1:0").await?;
	let mut roots = RootCertStore::empty();
	for host in [FIRST, SECOND, PROXY, MIRROR, DNS] {
		// Только один сертификат подходит каждому рабочему имени. UNKNOWN есть
		// во всех SAN, чтобы ошибка проверки сертификата не маскировала выбор
		// произвольного входа при неизвестном или отсутствующем SNI.
		let cert = rcgen::generate_simple_self_signed(vec![host.into(), UNKNOWN.into()])?;
		fs::write(dir.join(format!("{host}.crt")), cert.cert.pem())?;
		fs::write(
			dir.join(format!("{host}.key")),
			cert.signing_key.serialize_pem(),
		)?;
		roots.add(cert.cert.der().clone())?;
	}
	let mut tls = ClientConfig::builder_with_provider(Arc::new(
		tokio_rustls::rustls::crypto::aws_lc_rs::default_provider(),
	))
	.with_safe_default_protocol_versions()?
	.with_root_certificates(roots)
	.with_no_client_auth();
	tls.max_fragment_size = Some(96);
	for host in [FIRST, SECOND, PROXY] {
		fs::create_dir(dir.join(host))?;
		fs::write(dir.join(host).join("index.html"), host)?;
	}
	let path = dir.display();
	let mut yaml = format!(
		r#"
metrics: {{listen: '{metrics}'}}
dns: {{servers: [1.1.1.1]}}
upstreams:
  - {{type: http, name: resolver, address: '{}'}}
  - {{type: direct, name: local}}
listeners:
  - name: first
    type: telegramWeb
    listen: '{addr}'
    domain: {FIRST}
    via: [resolver]
    keys: [{{name: phone, secret: dd000102030405060708090a0b0c0d0e0f}}]
    tls: {{mode: manual, cert: {FIRST}.crt, key: {FIRST}.key}}
    site: {{directory: '{path}/{FIRST}'}}
  - name: second
    type: telegramWeb
    listen: '{addr}'
    domain: {SECOND}
    via: [local]
    keys: [{{name: phone, secret: dd11111111111111111111111111111111}}]
    tls: {{mode: manual, cert: {SECOND}.crt, key: {SECOND}.key}}
    site: {{directory: '{path}/{SECOND}'}}
  - name: proxy
    type: https
    listen: '{addr}'
    auth: {{username: alice, password: test}}
    tls: {{mode: manual, domain: {PROXY}, cert: {PROXY}.crt, key: {PROXY}.key}}
    site: {{directory: '{path}/{PROXY}'}}
    via: [local]
mirror:
  listen: '{addr}'
  publicUrl: https://{MIRROR}
  via: [resolver]
  tls: {{mode: manual, cert: {MIRROR}.crt, key: {MIRROR}.key}}
  auth: {{password: fixture}}
"#,
		resolver.local_addr()?
	);
	if smart {
		yaml.push_str(&format!(
			r#"
smartDns:
  domain: {DNS}
  publicIp: 192.0.2.123
  tls: {{mode: manual, cert: {DNS}.crt, key: {DNS}.key}}
  dot: {{enabled: false}}
  sni: {{listen: '{addr}'}}
  rules:
    proxy: {{domains: [example.net, example.org]}}
    direct: {{domains: [direct.example.net]}}
  via: [resolver]
"#
		));
	}
	let file = dir.join("smart.yaml");
	for invalid in [
		yaml.replace(&format!("domain: {SECOND}"), &format!("domain: {FIRST}")),
		yaml.replace(&format!("domain: {PROXY}, "), ""),
		yaml.replace(&format!("domain: {PROXY}"), &format!("domain: {MIRROR}")),
	] {
		assert_ne!(invalid, yaml);
		fs::write(&file, invalid)?;
		assert!(!command(dir, "check").output().await?.status.success());
	}
	fs::write(file, &yaml)?;
	let check_config = command(dir, "check").output().await?;
	ensure!(
		check_config.status.success(),
		"{}",
		String::from_utf8_lossy(&check_config.stderr)
	);
	let mut server = common::start(&mut command(dir, "run"), &[addr, metrics]).await?;
	assert!(command(dir, "health").output().await?.status.success());

	let get = async |sni: &'static str, host: &str, path: &str| {
		let io = connect(addr, &tls, sni, b"http/1.1").await?;
		let (mut client, conn) = hyper::client::conn::http1::handshake(TokioIo::new(io)).await?;
		tokio::spawn(conn);
		let res = client
			.send_request(
				Request::get(path)
					.header("host", host)
					.body(Body::empty())?,
			)
			.await?;
		let status = res.status();
		let body = to_bytes(Body::new(res.into_body()), 128 * 1024).await?;
		Ok::<_, anyhow::Error>((status, body))
	};
	for host in [FIRST, SECOND, PROXY] {
		let (status, html) = get(host, host, "/").await?;
		assert_eq!(status, 200);
		assert_eq!(html.as_ref(), host.as_bytes());
	}
	assert_eq!(
		get(MIRROR, MIRROR, "/v2/").await?.0,
		StatusCode::UNAUTHORIZED
	);
	for (sni, host) in [(PROXY, FIRST), (MIRROR, PROXY)] {
		assert_eq!(
			get(sni, host, "/").await?.0,
			StatusCode::MISDIRECTED_REQUEST
		);
	}
	// Векторы WEB v1 для своего секрета и для секрета соседнего входа.
	const FIRST_BRIDGE: &str = "/?bridge=IpJrt3e7sKtzPyoXy6w-Zj6GGEvsvclN66JzQEfPYLA";
	const SECOND_BRIDGE: &str = "/?bridge=fbTlbqfw009SS9geqxx9dClCWdT2pR7EqZ1CvEc3Dvg";
	for (host, wrong) in [
		(
			FIRST,
			"/?bridge=NO4gF4n_ArIO4N3QNoY_wxYkTIqSkevwd3g-A_DHV58",
		),
		(
			SECOND,
			"/?bridge=pPt2KHq4E2beS5OGel00ye9UXditCk9WiabPhTxHn6o",
		),
	] {
		assert_eq!(get(host, host, wrong).await?.1.as_ref(), host.as_bytes());
	}
	assert_eq!(
		get(FIRST, SECOND, SECOND_BRIDGE).await?.0,
		StatusCode::MISDIRECTED_REQUEST
	);
	// Каждый из трёх входов получил по одному 421, у зеркала уже был 401.
	let mut scrape = TcpStream::connect(metrics).await?;
	scrape
		.write_all(b"GET /metrics HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
		.await?;
	let mut report = String::new();
	scrape.read_to_string(&mut report).await?;
	for (service, count) in [("telegramWeb", 1), ("http", 1), ("mirror", 2)] {
		let expected =
			format!("retriever_http_responses_total{{service=\"{service}\",code=\"4xx\"}} {count}");
		assert!(report.lines().any(|l| l == expected), "{expected}");
	}
	let token = regex::Regex::new(r"'([A-Za-z0-9_-]{43})'")?;
	let bridge = async |host: &'static str, path: &str| {
		let io = connect(addr, &tls, host, b"h2").await?;
		assert_eq!(io.get_ref().1.alpn_protocol(), Some(b"h2".as_slice()));
		let (mut client, conn) =
			hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(io)).await?;
		tokio::spawn(conn);
		// При общем SAN браузер может попробовать соседний домен на том же HTTP/2-соединении.
		let other = if host == FIRST { SECOND } else { FIRST };
		let wrong = client
			.send_request(Request::get(format!("https://{other}/")).body(Body::empty())?)
			.await?;
		assert_eq!(wrong.status(), StatusCode::MISDIRECTED_REQUEST);
		let res = client
			.send_request(Request::get(format!("https://{host}{path}")).body(Body::empty())?)
			.await?;
		assert_eq!(res.status(), 200);
		let html = to_bytes(Body::new(res.into_body()), 128 * 1024).await?;
		let bootstrap = token
			.captures(std::str::from_utf8(&html)?)
			.expect("WEB bootstrap");
		let session = client
			.send_request(
				Request::post(format!("https://{host}/api/v1/session"))
					.header("content-type", "application/octet-stream")
					.header("authorization", format!("Bearer {}", &bootstrap[1]))
					.body(Body::from(vec![16, 0, 0, 0, 0, 0, 0, 1, 1]))?,
			)
			.await?;
		assert_eq!(session.status(), 200);
		assert_eq!(session.headers()["x-carrier-mode"], "https-lanes");
		let welcome = to_bytes(Body::new(session.into_body()), 8).await?;
		assert_eq!(welcome.as_ref(), &[17, 0, 0, 0, 0, 0, 0, 0]);
		Ok::<_, anyhow::Error>(())
	};
	bridge(FIRST, FIRST_BRIDGE).await?;
	bridge(SECOND, SECOND_BRIDGE).await?;
	#[cfg(target_os = "linux")]
	{
		use retriever_core::engine;
		let mut inputs = engine::telegram_web_access(&engine::document(&yaml)?)?
			.into_iter()
			.map(|web| web.local());
		let first = inputs.next().unwrap();
		let second = inputs.next().unwrap();
		assert!(first.online() && second.online());
		let phone = &first.list()?[0];
		assert_eq!((phone.sessions, phone.ips), (1, 1));
		let disabled = first.set_enabled(&phone.id, false)?;
		assert_eq!(disabled.sessions, 0);
		assert_eq!(
			get(FIRST, FIRST, FIRST_BRIDGE).await?.1.as_ref(),
			FIRST.as_bytes()
		);
		assert_eq!(second.list()?[0].sessions, 1);
		bridge(SECOND, SECOND_BRIDGE).await?;
		assert_eq!(second.list()?[0].sessions, 2);
	}
	shared_connect(addr, &tls, PROXY).await?;
	assert!(connect(addr, &tls, UNKNOWN, b"http/1.1").await.is_err());
	let mut anonymous = tls.clone();
	anonymous.enable_sni = false;
	assert!(
		connect(addr, &anonymous, UNKNOWN, b"http/1.1")
			.await
			.is_err()
	);
	if smart {
		let url = format!(
			"/dns-query?dns={}",
			URL_SAFE_NO_PAD.encode(query(RecordType::A)?)
		);
		assert_eq!(
			get(DNS, PROXY, &url).await?.0,
			StatusCode::MISDIRECTED_REQUEST
		);
		let (status, reply) = get(DNS, DNS, &url).await?;
		assert_eq!(status, 200);
		check(&reply)?;
		assert!(
			connect(addr, &tls, "direct.example.net", b"h2")
				.await
				.is_err()
		);
	}
	assert!(
		timeout(Duration::from_millis(100), resolver.accept())
			.await
			.is_err()
	);
	if smart {
		// Только разрешённое правилами чужое имя попадает в SmartDNS.
		// Запрос к DoH завершается на локальной заглушке HTTP-прокси.
		let mut hello = Vec::new();
		let mut client = tokio_rustls::rustls::ClientConnection::new(
			Arc::new(tls.clone()),
			"sub.example.net".try_into()?,
		)?;
		while client.wants_write() {
			client.write_tls(&mut hello)?;
		}
		let mut stream = TcpStream::connect(addr).await?;
		stream.write_all(&hello).await?;
		let mut out = BufReader::new(resolver.accept().await?.0);
		let mut line = String::new();
		out.read_line(&mut line).await?;
		assert_eq!(line, "CONNECT 1.1.1.1:443 HTTP/1.1\r\n");
	}
	server.kill().await?;
	Ok(())
}

async fn shared_connect(addr: SocketAddr, tls: &ClientConfig, host: &'static str) -> Result<()> {
	let target = TcpListener::bind("127.0.0.1:0").await?;
	let dest = target.local_addr()?;
	for (auth, code) in [
		("", 407),
		("Proxy-Authorization: Basic YWxpY2U6dGVzdA==\r\n", 200),
	] {
		let mut stream = connect(addr, tls, host, b"http/1.1").await?;
		stream
			.write_all(format!("CONNECT {dest} HTTP/1.1\r\nHost: {dest}\r\n{auth}\r\n").as_bytes())
			.await?;
		stream.flush().await?;
		let mut header = Vec::new();
		while !header.ends_with(b"\r\n\r\n") {
			ensure!(header.len() < 4096, "oversized CONNECT response");
			header.push(stream.read_u8().await?);
		}
		assert!(header.starts_with(format!("HTTP/1.1 {code} ").as_bytes()));
		if code == 200 {
			let mut peer = target.accept().await?.0;
			stream.write_all(b"ping").await?;
			stream.flush().await?;
			let mut data = [0; 4];
			peer.read_exact(&mut data).await?;
			assert_eq!(&data, b"ping");
			peer.write_all(b"pong").await?;
			stream.read_exact(&mut data).await?;
			assert_eq!(&data, b"pong");
		}
	}
	Ok(())
}

async fn run() -> Result<()> {
	let temp = tempfile::tempdir()?;
	let dir = temp.path();
	let tls = cert(dir).await?;
	let ([dot_addr, addr, metrics], _held) = reserve()?;
	let out = TcpListener::bind("127.0.0.1:0").await?;
	fs::write(
		dir.join("smart.yaml"),
		format!(
			r#"
metrics: {{listen: '{metrics}'}}
smartDns:
  domain: dns.example.org
  publicIp: 192.0.2.123
  tls: {{mode: manual, cert: cert.pem, key: key.pem}}
  dot: {{listen: '{dot_addr}'}}
  access: {{allow: [127.0.0.0/8], deny: [127.0.0.2]}}
  sni: {{listen: '{addr}', access: {{deny: [127.0.0.2]}}}}
  rules:
    proxy: {{domains: [example.net]}}
    direct: {{domains: [direct.example.net]}}
mirror:
  listen: '{addr}'
  tls: {{mode: manual, cert: cert.pem, key: key.pem}}
  publicUrl: https://mirror.example.org
  auth: {{password: fixture}}
upstreams:
  - type: http
    address: '{}'
"#,
			out.local_addr()?
		),
	)?;
	let cfg = command(dir, "check").output().await?;
	ensure!(
		cfg.status.success(),
		"{}",
		String::from_utf8_lossy(&cfg.stderr)
	);
	for change in [
		"smartDns.domain=mirror.example.org",
		"smartDns.rules={}",
		"smartDns.tls={mode: off}",
		"mirror.tls={mode: off}",
		"smartDns.rules.proxy.domains=['*']",
		"dns.servers=[]",
	] {
		let result = command(dir, "check")
			.args(["--set", change])
			.output()
			.await?;
		ensure!(
			!result.status.success(),
			"invalid config accepted: {change}"
		);
	}
	for (access, warn) in [("{}", true), ("{allow: [127.0.0.1]}", false)] {
		let p = command(dir, "check")
			.args([
				"--set",
				"smartDns.rules.default=proxy",
				"--set",
				&format!("smartDns.sni.access={access}"),
			])
			.output()
			.await?;
		let stderr = String::from_utf8_lossy(&p.stderr);
		assert!(p.status.success(), "{stderr}");
		assert_eq!(
			stderr.contains("SNI proxy is the default route"),
			warn,
			"{stderr}"
		);
	}
	let mut process = common::start(&mut command(dir, "run"), &[dot_addr, addr, metrics]).await?;
	assert!(command(dir, "health").output().await?.status.success());

	let mut dot = connect(dot_addr, &tls, "dns.example.org", b"dot").await?;
	for kind in [RecordType::A, RecordType::AAAA, RecordType::HTTPS] {
		let query = query(kind)?;
		dot.write_u16(query.len() as u16).await?;
		dot.write_all(&query).await?;
		dot.flush().await?;
		let mut buf = vec![0; dot.read_u16().await? as usize];
		dot.read_exact(&mut buf).await?;
		if kind == RecordType::A {
			check(&buf)?;
		} else {
			let answer = Message::from_vec(&buf)?;
			assert!(answer.answers.is_empty());
			assert_eq!(answer.response_code, ResponseCode::NoError);
		}
	}

	let dns = connect(addr, &tls, "dns.example.org", b"h2").await?;
	assert_eq!(dns.get_ref().1.alpn_protocol(), Some(&b"h2"[..]));
	let (mut client, driver) =
		hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(dns)).await?;
	tokio::spawn(driver);
	let data = query(RecordType::A)?;
	for request in [
		Request::get(format!(
			"https://dns.example.org/dns-query?dns={}",
			URL_SAFE_NO_PAD.encode(&data)
		))
		.body(Body::empty())?,
		Request::post("https://dns.example.org/dns-query")
			.header("Content-Type", "application/dns-message")
			.body(Body::from(data))?,
	] {
		let answer = client.send_request(request).await?;
		assert_eq!(answer.status(), StatusCode::OK);
		check(&to_bytes(Body::new(answer.into_body()), 4096).await?)?;
	}

	let excluded = "127.0.0.2:0";
	for (target, host, alpn) in [
		(dot_addr, "dns.example.org", "dot"),
		(addr, "dns.example.org", "h2"),
		(addr, "sub.example.net", "h2"),
	] {
		assert!(
			connect_from(target, &tls, host, alpn.as_bytes(), excluded)
				.await
				.is_err(),
			"{target} {host}"
		);
	}
	// После ClientHello уже известен владелец порта, даже если рукопожатие прервётся.
	let mut hello = Vec::new();
	let mut handshake = tokio_rustls::rustls::ClientConnection::new(
		Arc::new(tls.clone()),
		"mirror.example.org".try_into()?,
	)?;
	handshake.write_tls(&mut hello)?;
	let mut aborted = TcpStream::connect(addr).await?;
	aborted.write_all(&hello).await?;
	aborted.shutdown().await?;
	aborted.read_to_end(&mut Vec::new()).await?;
	// Правила DNS и SNI не должны закрыть HTTPS-зеркало на том же порту.
	let mirror = connect_from(addr, &tls, "mirror.example.org", b"http/1.1", excluded).await?;
	let (mut client, driver) = hyper::client::conn::http1::handshake(TokioIo::new(mirror)).await?;
	tokio::spawn(driver);
	let response = client
		.send_request(
			Request::get("/v2/")
				.header("host", "mirror.example.org")
				.body(Body::empty())?,
		)
		.await?;
	assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

	loop {
		let mut scrape = TcpStream::connect(metrics).await?;
		scrape
			.write_all(b"GET /metrics HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
			.await?;
		let mut report = String::new();
		scrape.read_to_string(&mut report).await?;
		if report.contains("retriever_connection_errors_total{service=\"mirror\"} 1\n") {
			assert!(report.contains("retriever_connections_total{service=\"mirror\"} 2\n"));
			break;
		}
		tokio::time::sleep(Duration::from_millis(10)).await;
	}

	for denied in ["direct.example.net", "notexample.net"] {
		assert!(connect(addr, &tls, denied, b"h2").await.is_err());
	}
	assert!(
		timeout(Duration::from_millis(100), out.accept())
			.await
			.is_err()
	);
	process.kill().await?;
	Ok(())
}

async fn tcp_query(
	stream: &mut (impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin),
	kind: RecordType,
) -> Result<Vec<u8>> {
	let data = query(kind)?;
	stream.write_u16(data.len() as u16).await?;
	stream.write_all(&data).await?;
	stream.flush().await?;
	let mut buf = vec![0; stream.read_u16().await? as usize];
	stream.read_exact(&mut buf).await?;
	Ok(buf)
}

#[tokio::test]
async fn plain_dns_requires_explicit_lan_access() -> Result<()> {
	let root = tempfile::tempdir()?;
	let dir = root.path();
	fs::write(
		dir.join("smart.yaml"),
		"smartDns:\n  plain: {listen: '0.0.0.0:53'}\nupstreams: [{type: direct}]",
	)?;
	for (option, ok) in [
		("smartDns.plain.access.deny=[127.0.0.1]", false),
		("smartDns.plain.access.allow=[0.0.0.0/0]", false),
		("smartDns.access.allow=['::/0']", false),
		("smartDns.access.allow=[broken]", false),
		("smartDns.sni.access.allow=[127.0.0.1]", false),
		("smartDns.plain.access.allow=[192.168.10.0/24]", true),
		("smartDns.access.allow=[192.168.10.1]", true),
		("smartDns.plain.listen=127.0.0.1:53", true),
	] {
		let p = command(dir, "check")
			.args(["--set", option])
			.output()
			.await?;
		assert_eq!(
			p.status.success(),
			ok,
			"{option}: {}",
			String::from_utf8_lossy(&p.stderr)
		);
	}
	Ok(())
}

#[tokio::test]
async fn resolver_only_opens_neither_sni_nor_implicit_tls() -> Result<()> {
	let root = tempfile::tempdir()?;
	let dir = root.path();
	let ([addr], _held) = reserve()?;
	let reserved = TcpListener::bind("127.0.0.1:0").await?;
	let blocked = reserved.local_addr()?;
	fs::write(
		dir.join("smart.yaml"),
		format!(
			"smartDns:\n  plain: {{listen: '{addr}'}}\n  sni: {{listen: '{blocked}'}}\nupstreams: [{{type: direct}}]"
		),
	)?;
	for option in [
		"smartDns.rules.proxy.domains=[example.net]",
		"smartDns.dot.enabled=true",
		"smartDns.doh.enabled=true",
		"smartDns.plain.enabled=false",
	] {
		assert!(
			!command(dir, "check")
				.args(["--set", option])
				.output()
				.await?
				.status
				.success(),
			"{option}"
		);
	}
	let mut process = common::start(&mut command(dir, "run"), &[addr]).await?;
	assert!(command(dir, "health").output().await?.status.success());
	let mut stream = TcpStream::connect(addr).await?;
	let raw = timeout(
		Duration::from_secs(3),
		tcp_query(&mut stream, RecordType::ANY),
	)
	.await??;
	assert_eq!(
		Message::from_vec(&raw)?.response_code,
		ResponseCode::Refused
	);
	process.kill().await?;

	let tls = cert(dir).await?;
	fs::write(
		dir.join("smart.yaml"),
		format!(
			"smartDns:\n  domain: dns.example.org\n  tls: {{mode: manual, cert: cert.pem, key: key.pem}}\n  dot: {{listen: '{addr}'}}\n  doh: {{enabled: false}}\n  sni: {{listen: '{blocked}'}}\nupstreams: [{{type: direct}}]"
		),
	)?;
	let mut process = common::start(&mut command(dir, "run"), &[addr]).await?;
	assert!(
		connect(addr, &tls, "mirror.example.org", b"dot")
			.await
			.is_err()
	);
	let mut stream = connect(addr, &tls, "dns.example.org", b"dot").await?;
	let raw = timeout(
		Duration::from_secs(3),
		tcp_query(&mut stream, RecordType::ANY),
	)
	.await??;
	assert_eq!(
		Message::from_vec(&raw)?.response_code,
		ResponseCode::Refused
	);
	process.kill().await?;
	Ok(())
}

#[tokio::test]
async fn plain_dns_udp_tcp_and_separate_access_lists() -> Result<()> {
	timeout(Duration::from_secs(20), plain_access()).await?
}

async fn plain_access() -> Result<()> {
	use tokio::net::{TcpSocket, UdpSocket};
	let root = tempfile::tempdir()?;
	let dir = root.path();
	let ([addr, sni], _held) = reserve()?;
	let out = TcpListener::bind("127.0.0.1:0").await?;
	let tls = cert(dir).await?;
	fs::write(
		dir.join("smart.yaml"),
		format!(
			r#"
smartDns:
  publicIp: 192.0.2.123
  access: {{allow: [127.0.0.0/8], deny: [127.0.0.3]}}
  plain:
    listen: '{addr}'
    access: {{deny: [127.0.0.2]}}
  sni:
    listen: '{sni}'
    access: {{deny: [127.0.0.1]}}
  rules:
    proxy: {{domains: [example.net]}}
upstreams: [{{type: http, address: '{}'}}]
"#,
			out.local_addr()?
		),
	)?;
	let mut process = common::start(&mut command(dir, "run"), &[addr, sni]).await?;
	let data = query(RecordType::A)?;
	let mut buf = [0; 4096];
	let udp = UdpSocket::bind("127.0.0.1:0").await?;
	udp.send_to(&data, addr).await?;
	let (n, from) = udp.recv_from(&mut buf).await?;
	assert_eq!(from, addr);
	check(&buf[..n])?;
	let mut stream = TcpStream::connect(addr).await?;
	check(&tcp_query(&mut stream, RecordType::A).await?)?;
	for ip in ["127.0.0.2:0", "127.0.0.3:0"] {
		let udp = UdpSocket::bind(ip).await?;
		udp.send_to(&data, addr).await?;
		assert!(
			timeout(Duration::from_millis(100), udp.recv_from(&mut buf))
				.await
				.is_err()
		);
		let socket = TcpSocket::new_v4()?;
		socket.bind(ip.parse()?)?;
		let mut stream = socket.connect(addr).await?;
		assert!(tcp_query(&mut stream, RecordType::A).await.is_err());
	}
	assert!(connect(sni, &tls, "sub.example.net", b"h2").await.is_err());
	assert!(
		timeout(Duration::from_millis(100), out.accept())
			.await
			.is_err()
	);
	process.kill().await?;
	Ok(())
}

#[tokio::test]
async fn wildcard_udp_responds_from_the_address_the_client_queried() -> Result<()> {
	use nix::sys::socket::{getsockopt, sockopt};
	use tokio::net::UdpSocket;

	let root = tempfile::tempdir()?;
	let dir = root.path();
	let data = query(RecordType::ANY)?;
	for bind in ["0.0.0.0:0", "[::]:0"] {
		if bind.starts_with('[') && UdpSocket::bind("[::1]:0").await.is_err() {
			continue;
		}
		let (reservation, udp) = loop {
			let tcp = TcpListener::bind(bind).await?;
			match UdpSocket::bind(tcp.local_addr()?).await {
				Ok(udp) => break (tcp, udp),
				Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => continue,
				Err(e) => return Err(e.into()),
			}
		};
		let addr = reservation.local_addr()?;
		let local = SocketAddr::new(
			if addr.is_ipv4() { "127.0.0.1" } else { "::1" }.parse()?,
			addr.port(),
		);
		let mut targets = vec![local];
		if addr.is_ipv4() || !getsockopt(&udp, sockopt::Ipv6V6Only)? {
			targets.push(SocketAddr::new("127.0.0.2".parse()?, addr.port()));
		}
		fs::write(
			dir.join("smart.yaml"),
			format!(
				"smartDns:\n  plain:\n    listen: '{addr}'\n    access: {{allow: [127.0.0.0/8, '::1']}}\nupstreams: [{{type: direct}}]"
			),
		)?;
		drop((reservation, udp));
		let mut process = common::start(&mut command(dir, "run"), &[addr]).await?;
		for target in targets {
			let client = UdpSocket::bind(if target.is_ipv4() {
				"127.0.0.1:0"
			} else {
				"[::1]:0"
			})
			.await?;
			let mut buf = [0; 512];
			let (n, from) = timeout(Duration::from_secs(2), async {
				loop {
					client.send_to(&data, target).await?;
					if let Ok(result) =
						timeout(Duration::from_millis(100), client.recv_from(&mut buf)).await
					{
						break result;
					}
				}
			})
			.await??;
			assert_eq!(from, target, "bound at {addr}");
			assert_eq!(
				Message::from_vec(&buf[..n])?.response_code,
				ResponseCode::Refused
			);
		}
		process.kill().await?;
	}
	Ok(())
}
