mod common;

use anyhow::{Context, Result, ensure};
use common::{cli, reserve};
use std::{fs, net::SocketAddr, time::Duration};
use tokio::{
	io::{AsyncReadExt, AsyncWriteExt},
	net::{TcpListener, TcpStream},
	time::{sleep, timeout},
};

const SCRAPE: &str = "Basic bWV0cmljczpjb2xsZWN0LW9ubHk=";
const MIRROR: &str = "Basic cmVhZGVyOmdhdGV3YXktc2VjcmV0";

#[tokio::test]
async fn metrics_requires_auth_outside_loopback() -> Result<()> {
	for (addr, local) in [
		("127.0.0.1:9090", true),
		("[::1]:9090", true),
		("0.0.0.0:9090", false),
		("[::]:9090", false),
	] {
		let mut check = cli("check");
		check.args(["--metrics-listen", addr]);
		assert_eq!(check.output().await?.status.success(), local, "{addr}");
		check
			.env("RETR_METRICS__AUTH__USERNAME", "metrics")
			.env("RETR_METRICS__AUTH__PASSWORD", "collect-only");
		assert!(
			check.output().await?.status.success(),
			"with auth on {addr}"
		);
	}
	Ok(())
}

#[tokio::test]
async fn busy_metrics_port_is_not_a_ready_child() -> Result<()> {
	let occupied = TcpListener::bind("127.0.0.1:0").await?;
	let addr = occupied.local_addr()?;
	let error = common::start(
		cli("run").args(["--metrics-listen", &addr.to_string()]),
		&[addr],
	)
	.await
	.expect_err("another listener already owns the metrics port");
	assert!(
		format!("{error:#}").contains(&format!("bind {addr}")),
		"{error:#}"
	);
	Ok(())
}

async fn request(addr: SocketAddr, method_path: &str, auth: &str, status: &str) -> Result<String> {
	let mut socket = TcpStream::connect(addr).await?;
	let mut request = format!("{method_path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
	if !auth.is_empty() {
		request.push_str(&format!("Authorization: {auth}\r\n"));
	}
	request.push_str("\r\n");
	socket.write_all(request.as_bytes()).await?;
	let mut reply = String::new();
	socket.read_to_string(&mut reply).await?;
	assert_eq!(
		reply.split_whitespace().nth(1),
		Some(status),
		"{method_path}"
	);
	Ok(reply)
}

async fn exchange(
	addr: SocketAddr,
	target: &TcpListener,
	request: &[u8],
	answer: &[u8],
) -> Result<(TcpStream, TcpStream)> {
	let mut stream = TcpStream::connect(addr).await?;
	stream.write_all(request).await?;
	let (mut peer, _) = target.accept().await?;
	let mut buf = vec![0; request.len()];
	peer.read_exact(&mut buf).await?;
	assert_eq!(buf, request);
	peer.write_all(answer).await?;
	// Клиент может получить байты раньше, чем poll_write обновит счётчики.
	// EOF в одном направлении подтверждает завершение записи, оставляя туннель активным.
	peer.shutdown().await?;
	buf.clear();
	stream.read_to_end(&mut buf).await?;
	assert_eq!(buf, answer);
	Ok((stream, peer))
}

#[tokio::test]
async fn isolated_scrape_records_traffic_and_cache_hits() -> Result<()> {
	let root = tempfile::tempdir()?;
	let dir = root.path().join("retriever-v1");
	fs::create_dir(&dir)?;
	// SHA-256 от "https://charts.invalid/test.tar.tgz\n", без Accept.
	let key = "db7694045744039cd5f447a905ded7e98338fc9bb8861b8399e7f5469b46ab42";
	let data = b"[[\"content-length\",\"3\"]]\nabc";
	fs::write(dir.join(key), data)?;

	let ([metrics, mirror, tunnel], _held) = reserve()?;
	let target = TcpListener::bind("127.0.0.1:0").await?;
	let mut cmd = cli("run");
	cmd.args([
		"--metrics-listen",
		&metrics.to_string(),
		"--cache",
		"--cache-max-size",
		"1MiB",
	])
	.env("RETR_METRICS__AUTH__USERNAME", "metrics")
	.env("RETR_METRICS__AUTH__PASSWORD", "collect-only")
	.env("RETR_MIRROR__LISTEN", mirror.to_string())
	.env("RETR_MIRROR__PUBLIC_URL", format!("http://{mirror}"))
	.env("RETR_MIRROR__AUTH__PASSWORD", "gateway-secret")
	.env(
		"RETR_MIRROR__SOURCES__HELM__TEST",
		"https://charts.invalid/",
	)
	.env("RETR_CACHE__DIRECTORY", root.path())
	.env("RETR_UPSTREAMS", "[{type: direct}]")
	.env(
		"RETR_TUNNELS",
		format!(
			"[{{listen: '{tunnel}', target: '{}'}}]",
			target.local_addr()?
		),
	);
	let mut child = common::start(&mut cmd, &[metrics, mirror, tunnel]).await?;
	timeout(Duration::from_secs(8), async {
		request(metrics, "GET /metrics", "", "401").await?;
		request(metrics, "GET /metrics", MIRROR, "401").await?;
		request(metrics, "GET /v2/", SCRAPE, "404").await?;
		request(metrics, "POST /metrics", SCRAPE, "405").await?;
		let head = request(metrics, "HEAD /metrics", SCRAPE, "200").await?;
		assert!(head.ends_with("\r\n\r\n"));
		let before = request(metrics, "GET /metrics", SCRAPE, "200").await?;
		assert!(before.contains("retriever_cache_lookups_total{result=\"hit\"} 0\n"));
		assert!(before.contains("retriever_connections_total{service=\"tunnel\"} 0\n"));
		request(mirror, "GET /metrics", MIRROR, "400").await?;
		let get = "GET /helm/test/test.tar.tgz";
		request(mirror, get, SCRAPE, "401").await?;
		assert!(request(mirror, get, MIRROR, "200").await?.ends_with("abc"));

		let traffic = exchange(tunnel, &target, b"ping", b"pong").await?;
		let report = request(metrics, "GET /metrics", SCRAPE, "200").await?;
		for secret in [
			SCRAPE,
			MIRROR,
			"collect-only",
			"gateway-secret",
			"charts.invalid",
			"test.tar.tgz",
		] {
			assert!(!report.contains(secret), "sensitive data in metrics");
		}
		let (headers, body) = report
			.split_once("\r\n\r\n")
			.context("missing metrics body")?;
		assert!(headers.contains("text/plain; version=0.0.4"));
		for line in [
			"http_responses_total{service=\"mirror\",code=\"2xx\"} 1",
			"http_responses_total{service=\"mirror\",code=\"4xx\"} 2",
			"connections_total{service=\"tunnel\"} 1",
			"connections_active{service=\"tunnel\"} 1",
			"received_bytes_total{service=\"tunnel\"} 4",
			"sent_bytes_total{service=\"tunnel\"} 4",
			"upstream_dials_total{upstream=\"1\",transport=\"direct\",result=\"success\"} 1",
			"cache_lookups_total{result=\"hit\"} 1",
			"cache_lookups_total{result=\"miss\"} 0",
			"cache_files 1",
			"cache_pending 0",
			&format!("cache_bytes {}", data.len()),
		] {
			ensure!(
				body.lines()
					.any(|v| v.strip_prefix("retriever_") == Some(line)),
				"missing {line}"
			);
		}
		drop(traffic);
		loop {
			let after = request(metrics, "GET /metrics", SCRAPE, "200").await?;
			if after.contains("retriever_connections_active{service=\"tunnel\"} 0\n") {
				break;
			}
			sleep(Duration::from_millis(10)).await;
		}
		Ok::<_, anyhow::Error>(())
	})
	.await
	.context("metrics test timeout")??;
	child.kill().await?;
	Ok(())
}

#[tokio::test]
async fn vless_transport_labels_match_security_and_flow() -> Result<()> {
	let ([addr], _held) = reserve()?;
	let uuid = "49ccf012-982f-477f-87cd-4735e12364f2";
	let key = "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE";
	let mut upstreams = Vec::new();
	let modes = [
		"vless-tls",
		"vless-tls-vision",
		"vless-reality",
		"vless-reality-vision",
	];
	for mode in modes {
		let mut cfg = format!("- type: vless\n  uuid: {uuid}\n  address: proxy.test:443\n");
		if mode.ends_with("-vision") {
			cfg.push_str("  flow: xtls-rprx-vision\n");
		}
		if mode.contains("-reality") {
			cfg.push_str(&format!(
				"  serverName: site.test\n  reality: {{publicKey: '{key}',shortId: '0123'}}\n"
			));
		}
		upstreams.push(cfg);
	}
	let mut child = common::start(
		cli("run")
			.args(["--metrics-listen", &addr.to_string()])
			.env("RETR_UPSTREAMS", upstreams.concat()),
		&[addr],
	)
	.await?;
	let text = timeout(
		Duration::from_secs(6),
		request(addr, "GET /metrics", "", "200"),
	)
	.await??;
	for (i, mode) in modes.iter().enumerate() {
		assert!(text.contains(&format!(
			"retriever_upstream_backoff{{upstream=\"{}\",transport=\"{mode}\"}} 0",
			i + 1
		)));
	}
	assert!(!text.contains(key) && !text.contains(uuid) && !text.contains("proxy.test"));
	child.kill().await?;
	Ok(())
}

#[tokio::test]
async fn named_listeners_and_upstreams_keep_distinct_traffic() -> Result<()> {
	let ([metrics, left, right], _held) = reserve()?;
	let target = TcpListener::bind("127.0.0.1:0").await?;
	let destination = target.local_addr()?;
	let mut cmd = cli("run");
	cmd.args(["--metrics-listen",&metrics.to_string()])
		.env("RETR_UPSTREAMS","[{name: blue, type: direct}, {name: green, type: direct}]")
		.env("RETR_LISTENERS",format!("[{{name: left, type: tunnel, listen: '{left}', target: '{destination}', via: [green]}},{{name: right, type: tunnel, listen: '{right}', target: '{destination}', via: [blue]}}]"));
	let mut child = common::start(&mut cmd, &[metrics, left, right]).await?;
	timeout(Duration::from_secs(8), async {
		let _traffic = exchange(left, &target, b"request", b"answer").await?;
		let text = request(metrics, "GET /metrics", "", "200").await?;
		for line in [
			"retriever_connections_active{service=\"tunnel\"} 1",
			"retriever_listener_connections_total{listener=\"left\",type=\"tunnel\"} 1",
			"retriever_listener_connections_total{listener=\"right\",type=\"tunnel\"} 0",
			"retriever_listener_received_bytes_total{listener=\"left\",type=\"tunnel\"} 7",
			"retriever_listener_sent_bytes_total{listener=\"left\",type=\"tunnel\"} 6",
			"retriever_upstream_connections_active{upstream=\"green\",transport=\"direct\"} 1",
			"retriever_upstream_connections_active{upstream=\"blue\",transport=\"direct\"} 0",
			"retriever_upstream_sent_bytes_total{upstream=\"green\",transport=\"direct\"} 7",
			"retriever_upstream_received_bytes_total{upstream=\"green\",transport=\"direct\"} 6",
			"retriever_upstream_dials_total{upstream=\"green\",transport=\"direct\",result=\"success\"} 1",
		] {
			ensure!(text.lines().any(|metric| metric == line), "missing {line}");
		}
		assert!(!text.contains(&destination.to_string()));
		Ok::<_, anyhow::Error>(())
	})
	.await??;
	child.kill().await?;
	Ok(())
}
