mod common;

use common::reserve;
use std::{fs, net::SocketAddr, path::Path, sync::Arc, time::Duration};

use anyhow::{Context, Result, bail, ensure};
use tokio::{
	io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
	net::{TcpListener, TcpStream, UdpSocket},
	process::{Child, Command},
	time::timeout,
};
use tokio_rustls::{
	TlsConnector,
	rustls::{ClientConfig, RootCertStore},
};
use tokio_socks::tcp::Socks5Stream;

const WAIT: Duration = Duration::from_secs(20);

fn cli(root: &Path, action: &str) -> Command {
	let mut cmd = common::cli(action);
	cmd.current_dir(root);
	cmd
}

async fn get(addr: SocketAddr, route: &str) -> Result<String> {
	let mut socket = TcpStream::connect(addr).await?;
	socket
		.write_all(
			format!("GET {route} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
				.as_bytes(),
		)
		.await?;
	let mut text = String::new();
	socket.read_to_string(&mut text).await?;
	ensure!(text.starts_with("HTTP/1.1 200 "));
	Ok(text
		.split_once("\r\n\r\n")
		.context("missing body")?
		.1
		.to_string())
}

async fn metrics(addr: SocketAddr) -> Result<String> {
	get(addr, "/metrics").await
}

async fn verify_sessions(dashboard: SocketAddr) -> Result<()> {
	let text = get(dashboard, "/stats.json").await?;
	let report: serde_json::Value = serde_json::from_str(&text)?;
	let listeners = report["listeners"]
		.as_array()
		.context("missing listeners")?;
	let upstreams = report["upstreams"]
		.as_array()
		.context("missing upstreams")?;
	assert_eq!(upstreams.len(), 4);
	let auto = listeners
		.iter()
		.find(|l| l["name"] == "auto")
		.context("missing automatic listener")?;
	assert_eq!(auto["via"], serde_json::json!(["fi", "nl"]));
	for input in listeners.iter().filter(|l| l["kind"] == "socks5") {
		assert_eq!(input["traffic"]["active"], 1);
		for field in ["rx", "tx"] {
			ensure!(
				input["traffic"][field].as_u64().unwrap_or_default() >= 4,
				"no {field} bytes on listener"
			);
		}
	}
	for up in upstreams {
		let n = if up["name"] == "fi" { 2 } else { 1 };
		assert_eq!(up["status"], "ok");
		assert_eq!(up["traffic"]["active"], n);
		let sessions = up["ssh"]["sessions"]
			.as_array()
			.context("missing pool sessions")?;
		assert_eq!(sessions.len(), 1);
		assert_eq!(sessions[0]["channels"], n);
		for field in ["rx", "tx"] {
			for traffic in [&up["traffic"], &sessions[0]] {
				ensure!(
					traffic[field].as_u64().unwrap_or_default() >= n * 4,
					"missing {field} bytes for {}",
					up["name"]
				);
			}
		}
	}
	Ok(())
}

async fn launch(root: &Path, yaml: &str, monitor: SocketAddr) -> Result<Child> {
	let path = root.join(format!("{}.yaml", monitor.port()));
	fs::write(&path, format!("metrics: {{listen: '{monitor}'}}\n{yaml}"))?;
	let child = common::start(cli(root, "run").arg("-c").arg(path), &[monitor]).await?;
	// Ответ на /metrics подтверждает, что готовы все входы, в том числе SSH.
	metrics(monitor).await?;
	Ok(child)
}

async fn keypair(dir: &Path, key: &str) -> Result<()> {
	let status = Command::new("ssh-keygen")
		.current_dir(dir)
		.args(["-q", "-t", "ed25519", "-N", "", "-C", "", "-f", key])
		.status()
		.await?;
	ensure!(status.success(), "ssh-keygen failed");
	Ok(())
}

async fn roundtrip(client: &mut TcpStream, target: &mut TcpStream) -> Result<()> {
	client.write_all(b"ping").await?;
	let mut data = [0u8; 4];
	target.read_exact(&mut data).await?;
	assert_eq!(&data, b"ping");
	target.write_all(b"pong").await?;
	client.read_exact(&mut data).await?;
	assert_eq!(&data, b"pong");
	Ok(())
}

async fn via_socks(proxy: SocketAddr, target: &TcpListener) -> Result<(TcpStream, TcpStream)> {
	let mut client = Socks5Stream::connect(proxy, target.local_addr()?)
		.await?
		.into_inner();
	let (mut endpoint, _) = target.accept().await?;
	roundtrip(&mut client, &mut endpoint).await?;
	Ok((client, endpoint))
}

fn gauge(metrics: &str, key: &str, count: usize) -> Result<()> {
	let expected = format!("retriever_{key} {count}");
	ensure!(
		metrics.lines().any(|line| line == expected),
		"missing {expected}"
	);
	Ok(())
}

#[tokio::test]
async fn four_ssh_exits_share_pools_only_by_name() -> Result<()> {
	timeout(WAIT, ssh_routes())
		.await
		.context("multiple SSH listeners timed out")?
}

async fn ssh_routes() -> Result<()> {
	let home = tempfile::tempdir()?;
	let dir = home.path();
	keypair(dir, "client").await?;
	let names = ["de", "fi", "nl", "us"];
	let mut servers = Vec::new();
	let mut counters = Vec::new();
	let mut config = String::from("upstreams:\n");
	for name in names {
		keypair(dir, name).await?;
		let ([ssh, monitor], _held) = reserve()?;
		let server = format!(
			"server: {{listen: '{ssh}', username: {name}, hostKey: {name}, authorizedKeys: client.pub}}"
		);
		servers.push(launch(dir, &server, monitor).await?);
		counters.push(monitor);
		let public = fs::read_to_string(dir.join(format!("{name}.pub")))?;
		config.push_str(&format!(
			"  - name: {name}\n    type: ssh\n    host: 127.0.0.1\n    port: {}\n    username: {name}\n    privateKey: client\n    serverHostKey: '{}'\n    pool: {{maxConnections: 1, timeout: 2s}}\n",
			ssh.port(), public.trim()
		));
	}
	let (ports, _held) = reserve::<7>()?;
	let (auto, monitor, dashboard) = (ports[4], ports[5], ports[6]);
	config.push_str("listeners:\n");
	for (name, addr) in names.iter().zip(ports) {
		config.push_str(&format!(
			"  - {{name: socks-{name}, type: socks5, listen: '{addr}', via: [{name}]}}\n"
		));
	}
	// Порядок via специально отличается от порядка объявлений upstreams.
	config.push_str(&format!(
		"  - {{name: auto, type: socks5, listen: '{auto}', via: [fi, nl]}}\n"
	));
	config.push_str(&format!("dashboard: {{listen: '{dashboard}'}}\n"));
	let mut client = launch(dir, &config, monitor).await?;
	let target = TcpListener::bind("127.0.0.1:0").await?;
	let mut tunnels = Vec::new();
	for (i, name) in names.iter().enumerate() {
		tunnels.push(via_socks(ports[i], &target).await?);
		gauge(
			&metrics(counters[i]).await?,
			"connections_total{service=\"ssh\"}",
			1,
		)?;
		let report = metrics(monitor).await?;
		gauge(&report, &format!("ssh_channels{{upstream=\"{name}\"}}"), 1)?;
		gauge(
			&report,
			&format!("listener_connections_active{{listener=\"socks-{name}\",type=\"socks5\"}}"),
			1,
		)?;
	}
	let _first = via_socks(auto, &target).await?;
	let report = metrics(monitor).await?;
	gauge(&report, "ssh_connections{upstream=\"fi\"}", 1)?;
	gauge(&report, "ssh_channels{upstream=\"fi\"}", 2)?;
	gauge(
		&metrics(counters[1]).await?,
		"connections_total{service=\"ssh\"}",
		1,
	)?;

	verify_sessions(dashboard).await?;
	servers[1].kill().await?;
	assert!(
		Socks5Stream::connect(ports[1], target.local_addr()?)
			.await
			.is_err()
	);
	let _backup = via_socks(auto, &target).await?;
	let report = metrics(monitor).await?;
	gauge(&report, "ssh_channels{upstream=\"nl\"}", 2)?;
	gauge(
		&metrics(counters[2]).await?,
		"connections_total{service=\"ssh\"}",
		1,
	)?;
	for index in [0, 2, 3] {
		let (client, endpoint) = &mut tunnels[index];
		roundtrip(client, endpoint).await?;
	}
	servers[2].kill().await?;
	assert!(
		Socks5Stream::connect(auto, target.local_addr()?)
			.await
			.is_err()
	);
	let _still_works = via_socks(ports[0], &target).await?;
	client.kill().await?;
	Ok(())
}

#[tokio::test]
async fn http_https_vless_and_tunnel_follow_the_selected_exit() -> Result<()> {
	timeout(WAIT, tcp_routes())
		.await
		.context("HTTP routing timed out")?
}

async fn tcp_routes() -> Result<()> {
	let home = tempfile::tempdir()?;
	let dir = home.path();
	let cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()])?;
	fs::write(dir.join("cert.pem"), cert.cert.pem())?;
	fs::write(dir.join("key.pem"), cert.signing_key.serialize_pem())?;
	let mut roots = RootCertStore::empty();
	roots.add(cert.cert.der().clone())?;
	let config = ClientConfig::builder_with_provider(Arc::new(
		tokio_rustls::rustls::crypto::aws_lc_rs::default_provider(),
	))
	.with_safe_default_protocol_versions()?
	.with_root_certificates(roots)
	.with_no_client_auth();
	let tls = TlsConnector::from(Arc::new(config));
	let hop = TcpListener::bind("127.0.0.1:0").await?;
	let unused = TcpListener::bind("127.0.0.1:0").await?;
	let ([http, https, vless, tunnel, monitor], _held) = reserve()?;
	let dest = unused.local_addr()?;
	let yaml = format!("upstreams:
  - {{name: local, type: direct}}
  - {{name: hop, type: http, address: '{}'}}
listeners:
  - {{name: web, type: http, listen: '{http}', via: [hop]}}
  - {{name: secure, type: http, listen: '{https}', via: [hop], tls: {{mode: manual, cert: cert.pem, key: key.pem}}}}
  - name: inbound
    type: vless
    listen: '{vless}'
    via: [hop]
    uuid: 11111111-1111-1111-1111-111111111111
    tls: {{mode: manual, cert: cert.pem, key: key.pem}}
  - {{name: tcp, type: tunnel, listen: '{tunnel}', target: '{dest}', via: [hop]}}", hop.local_addr()?);
	let mut child = launch(dir, &yaml, monitor).await?;
	let command = format!("CONNECT {dest} HTTP/1.1\r\nHost: {dest}\r\n\r\n");
	for addr in [http, https, vless, tunnel] {
		let tcp = TcpStream::connect(addr).await?;
		let mut stream: Box<dyn AsyncSocket> = if addr == https || addr == vless {
			Box::new(tls.connect(addr.ip().into(), tcp).await?)
		} else {
			Box::new(tcp)
		};
		if addr == vless {
			let mut request = vec![0];
			request.extend([0x11; 16]);
			request.extend([0, 1]);
			request.extend(dest.port().to_be_bytes());
			request.extend([1, 127, 0, 0, 1]);
			stream.write_all(&request).await?;
		} else if addr != tunnel {
			stream.write_all(command.as_bytes()).await?;
		}
		let mut proxy = tokio::select! {
			res = hop.accept() => BufReader::new(res?.0),
			_ = unused.accept() => bail!("unexpected direct route"),
		};
		let mut line = String::new();
		proxy.read_line(&mut line).await?;
		assert_eq!(line, format!("CONNECT {dest} HTTP/1.1\r\n"));
		proxy.write_all(b"HTTP/1.1 200 OK\r\n\r\npayload").await?;
		let mut data = Vec::new();
		while !data.ends_with(b"payload") {
			ensure!(data.len() < 1024);
			data.push(stream.read_u8().await?);
		}
		if addr == vless {
			assert_eq!(data, b"\0\0payload");
		} else if addr == tunnel {
			assert_eq!(data, b"payload");
		} else {
			assert!(data.starts_with(b"HTTP/1.1 200 "));
		}
	}
	let health = cli(dir, "health")
		.arg("-c")
		.arg(format!("{}.yaml", monitor.port()))
		.output()
		.await?;
	ensure!(health.status.success(), "health failed");
	assert!(
		timeout(Duration::from_millis(150), hop.accept())
			.await
			.is_err()
	);
	child.kill().await?;
	Ok(())
}

trait AsyncSocket: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin> AsyncSocket for T {}

#[tokio::test]
async fn authentication_and_udp_are_per_listener() -> Result<()> {
	timeout(WAIT, udp_routes())
		.await
		.context("SOCKS5 auth and UDP timed out")?
}

async fn udp_routes() -> Result<()> {
	let home = tempfile::tempdir()?;
	let ([anon, locked, monitor], _held) = reserve()?;
	let proxy = TcpListener::bind("127.0.0.1:0").await?;
	let config = format!("upstreams:
  - {{name: local, type: direct}}
  - {{name: other, type: socks5, address: '{}'}}
listeners:
  - {{name: free, type: socks5, listen: '{anon}', via: [local], udp: true, auth: {{enabled: false}}}}
  - {{name: locked, type: socks5, listen: '{locked}', via: [other], udp: true, auth: {{username: alice, password: test}}}}", proxy.local_addr()?);
	let mut child = launch(home.path(), &config, monitor).await?;
	let mut unauth = TcpStream::connect(locked).await?;
	unauth.write_all(&[5, 1, 0]).await?;
	assert_eq!(unauth.read_u16().await?, 0x05ff);
	let mut ctl = TcpStream::connect(locked).await?;
	ctl.write_all(&[5, 1, 2]).await?;
	assert_eq!(ctl.read_u16().await?, 0x0502);
	ctl.write_all(b"\x01\x05alice\x04test").await?;
	assert_eq!(ctl.read_u16().await?, 0x0100);
	let request = [5, 3, 0, 1, 0, 0, 0, 0, 0, 0];
	ctl.write_all(&request).await?;
	let (mut upstream, _) = proxy.accept().await?;
	assert_eq!(upstream.read_u8().await?, 5);
	upstream.write_all(&[5, 255]).await?;
	// Отказ SOCKS5 не открывает UDP напрямую через соседнюю цепочку.
	assert_eq!(ctl.read_u16().await?, 0x0501);
	let mut tcp = TcpStream::connect(anon).await?;
	tcp.write_all(&[5, 1, 0]).await?;
	assert_eq!(tcp.read_u16().await?, 0x0500);
	tcp.write_all(&request).await?;
	assert_eq!(tcp.read_u16().await?, 0x0500);
	assert_eq!(tcp.read_u16().await?, 1);
	let relay = SocketAddr::from((tcp.read_u32().await?.to_be_bytes(), tcp.read_u16().await?));
	let client = UdpSocket::bind("127.0.0.1:0").await?;
	let target = UdpSocket::bind("127.0.0.1:0").await?;
	let mut query = vec![0, 0, 0, 1, 127, 0, 0, 1];
	query.extend(target.local_addr()?.port().to_be_bytes());
	query.extend(b"data");
	client.send_to(&query, relay).await?;
	let mut packet = [0; 512];
	let (n, peer) = target.recv_from(&mut packet).await?;
	assert_eq!(&packet[..n], b"data");
	target.send_to(&packet[..n], peer).await?;
	let n = client.recv(&mut packet).await?;
	assert_eq!(&packet[..n], query);
	child.kill().await?;
	Ok(())
}

#[tokio::test]
async fn mixed_counts_both_protocols_and_supports_udp_associate() -> Result<()> {
	let home = tempfile::tempdir()?;
	let ([addr, monitor], _held) = reserve()?;
	let config = format!(
		"upstreams: [{{type: direct}}]\nlisteners: [{{name: shared, type: mixed, listen: '{addr}', udp: true}}]"
	);
	let mut child = launch(home.path(), &config, monitor).await?;
	timeout(WAIT, async {
		let mut socks = TcpStream::connect(addr).await?;
		socks.write_all(&[5]).await?;
		let body = get(addr, &format!("http://{monitor}/metrics")).await?;
		assert!(body.contains("retriever_connections_total"));
		socks.write_all(&[1, 0]).await?;
		assert_eq!(socks.read_u16().await?, 0x0500);
		socks.write_all(&[5, 3, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
		assert_eq!(socks.read_u16().await?, 0x0500);
		let text = metrics(monitor).await?;
		gauge(
			&text,
			r#"listener_connections_total{listener="shared",type="mixed"}"#,
			2,
		)?;
		gauge(&text, r#"connections_total{service="socks"}"#, 1)?;
		gauge(&text, r#"connections_total{service="http"}"#, 1)?;
		Ok::<_, anyhow::Error>(())
	})
	.await??;
	child.kill().await?;
	Ok(())
}

#[tokio::test]
async fn check_rejects_bad_routes_and_implicit_public_socks() -> Result<()> {
	let home = tempfile::tempdir()?;
	let check = |listeners: String| {
		let mut cmd = cli(home.path(), "check");
		cmd.env(
			"RETR_UPSTREAMS",
			"[{type: direct, name: local}, {name: proxy, type: http, address: '127.0.0.1:9999'}]",
		)
		.env("RETR_LISTENERS", listeners);
		cmd
	};
	let single = |kind: &str, addr: &str, via: &str, extra: &str| {
		format!("[{{name: one, type: {kind}, listen: '{addr}:1080', via: [{via}]{extra}}}]")
	};
	for (name, via, extra, ok) in [
		("127.0.0.1", "local", "", true),
		("0.0.0.0", "local", "", false),
		("0.0.0.0", "local", ", auth: {enabled: false}", true),
		(
			"0.0.0.0",
			"local",
			", auth: {username: user, password: pass}",
			true,
		),
		("127.0.0.1", "local", ", auth: {username: user}", false),
		(
			"127.0.0.1",
			"local",
			", auth: {enabled: false, username: user, password: pass}",
			false,
		),
		("127.0.0.1", "local, local", "", false),
		("127.0.0.1", "missing", "", false),
		("127.0.0.1", "", "", false),
		("127.0.0.1", "proxy", ", udp: true", false),
	] {
		let result = check(single("socks5", name, via, extra)).output().await?;
		assert_eq!(result.status.success(), ok, "{name} / {via} / {extra}");
	}
	for (addr, via, extra, ok) in [
		("127.0.0.1", "local", "", true),
		("0.0.0.0", "local", "", false),
		("0.0.0.0", "local", ", auth: {enabled: false}", false),
		(
			"0.0.0.0",
			"local",
			", auth: {username: user, password: pass}",
			true,
		),
		("127.0.0.1", "proxy", ", udp: true", false),
		(
			"127.0.0.1",
			"local",
			", tls: {mode: auto, domain: test.example}",
			false,
		),
		("127.0.0.1", "local", ", site: {theme: ceramics}", false),
	] {
		let cfg = single("mixed", addr, via, extra);
		let result = check(cfg).output().await?;
		assert_eq!(
			result.status.success(),
			ok,
			"mixed {addr} / {via} / {extra}"
		);
	}
	let cfg = single("socks5", "127.0.0.1", "local", "");
	for (key, value) in [
		(
			"RETR_UPSTREAMS",
			"[{type: direct, name: local}, {type: direct, name: local}]",
		),
		(
			"RETR_LISTENERS",
			"[{name: a, type: socks5, listen: '127.0.0.1:1080', via: [local]}, {name: a, type: http, listen: '127.0.0.1:1081', via: [local]}]",
		),
		("RETR_HTTP__LISTEN", "127.0.0.1:1080"),
		(
			"RETR_LISTENERS",
			"[{name: a, type: socks5, listen: '127.0.0.1:1080'}]",
		),
	] {
		assert!(
			!check(cfg.clone())
				.env(key, value)
				.output()
				.await?
				.status
				.success(),
			"{key}"
		);
	}
	let mut cmd = check(cfg);
	cmd.env("RETR_TELEGRAM__TOKEN", "123:test")
		.env("RETR_TELEGRAM__ADMINS", "[17]")
		.env("RETR_TELEGRAM__VIA", "[missing]");
	assert!(!cmd.output().await?.status.success());
	cmd.env("RETR_TELEGRAM__VIA", "[local]");
	assert!(cmd.output().await?.status.success());
	Ok(())
}

#[tokio::test]
async fn nested_environment_fields_override_sections_before_cli_flags() -> Result<()> {
	let mut cmd = common::cli("check");
	cmd.env("RETR_UPSTREAMS", "[{type: direct}]")
		.env("RETR_SOCKS", "{listen: '127.0.0.1:0'}")
		.env("RETR_SOCKS__LISTEN", "127.0.0.1:1080");
	assert!(cmd.output().await?.status.success());
	cmd.env("RETR_SOCKS__LISTEN", "127.0.0.1:0");
	assert!(!cmd.output().await?.status.success());
	cmd.args(["--set", "socks.listen=127.0.0.1:1081"]);
	assert!(cmd.output().await?.status.success());
	Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn invalid_unicode_in_environment_does_not_panic_or_reveal_values() -> Result<()> {
	use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
	let mut cmd = common::cli("check");
	let secret = OsStr::from_bytes(b"fixture-private-value\xff");
	cmd.env("UNRELATED", secret)
		.env("RETR_SOCKS__LISTEN", "127.0.0.1:1080")
		.env("RETR_UPSTREAMS", "[{type: direct}]");
	assert!(cmd.output().await?.status.success());
	let result = cmd
		.env("RETR_SOCKS__AUTH__PASSWORD", secret)
		.output()
		.await?;
	let err = String::from_utf8_lossy(&result.stderr);
	assert!(!result.status.success());
	assert!(err.contains("RETR_SOCKS__AUTH__PASSWORD"));
	assert!(!err.contains("fixture-private-value") && !err.contains("panicked"));
	Ok(())
}
