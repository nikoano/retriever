use std::{io::Write, net::SocketAddr, time::Duration};

use anyhow::{Context, Result, bail};
use tokio::{
	io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
	net::{TcpListener, TcpStream},
	process::{Child, Command},
	time::{sleep, timeout},
};

const AUTH: &str = "{username: alice, password: test}";
const BASIC: &str = "Proxy-Authorization: Basic YWxpY2U6dGVzdA==\r\n";
const LIMIT: Duration = Duration::from_secs(10);

async fn listen() -> Result<TcpListener> {
	Ok(TcpListener::bind("127.0.0.1:0").await?)
}

// Между fork и exec соседний процесс может кратко удерживать чужой зарезервированный порт.
async fn start(
	config: impl FnOnce(SocketAddr) -> String,
) -> Result<(Child, SocketAddr, TcpStream)> {
	static START: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
	let _start = START.lock().await;
	let reserved = listen().await?;
	let addr = reserved.local_addr()?;
	let mut yaml = tempfile::NamedTempFile::new()?;
	yaml.write_all(config(addr).as_bytes())?;
	drop(reserved);
	let mut child = Command::new(env!("CARGO_BIN_EXE_retriever"))
		.arg("run")
		.arg("--config")
		.arg(yaml.path())
		.env_clear()
		.env("TOKIO_WORKER_THREADS", "2")
		.stderr(std::process::Stdio::piped())
		.kill_on_drop(true)
		.spawn()?;
	// Другой процесс между fork и exec может унаследовать временный слушающий сокет.
	// Ждём открытия порта именно тем процессом, который прочитал этот YAML.
	let mut lines = BufReader::new(child.stderr.take().context("missing stderr")?).lines();
	timeout(LIMIT, async {
		while let Some(line) = lines.next_line().await? {
			if line.contains("listening on") && line.contains(&addr.to_string()) {
				return Ok(());
			}
			eprintln!("{line}");
		}
		bail!("retriever exited before listening")
	})
	.await
	.context("listener failed to start")??;
	tokio::spawn(async move {
		while let Ok(Some(message)) = lines.next_line().await {
			eprintln!("{message}");
		}
	});
	let socket = timeout(LIMIT, TcpStream::connect(addr)).await??;
	Ok((child, addr, socket))
}

async fn headers(socket: &mut TcpStream) -> Result<String> {
	let mut data = Vec::new();
	while !data.ends_with(b"\r\n\r\n") {
		if data.len() > 8192 {
			bail!("unexpected HTTP response")
		}
		data.push(socket.read_u8().await?);
	}
	Ok(String::from_utf8(data)?)
}

async fn roundtrip(mut client: TcpStream, listener: TcpListener) -> Result<()> {
	let (mut server, _) = listener.accept().await?;
	let mut message = vec![42; 131072];
	let (send, recv) = tokio::join!(
		async {
			client.write_all(&message).await?;
			client.shutdown().await
		},
		async {
			let mut data = Vec::new();
			server.read_to_end(&mut data).await?;
			Ok::<_, std::io::Error>(data)
		}
	);
	send?;
	assert_eq!(recv?, message);
	message.truncate(1024);
	server.write_all(&message).await?;
	server.shutdown().await?;
	let mut data = Vec::new();
	client.read_to_end(&mut data).await?;
	assert_eq!(data, message);
	Ok(())
}

#[tokio::test]
async fn authenticated_socks5() -> Result<()> {
	let (_child, proxy, mut socket) = start(|addr| {
		format!("socks: {{listen: '{addr}', auth: {AUTH}}}\nupstreams: [{{type: direct}}]")
	})
	.await?;
	timeout(LIMIT, async {
		socket.write_all(&[5, 1, 0]).await?;
		assert_eq!(socket.read_u16().await?, 0x05ff);
		let mut wrong = TcpStream::connect(proxy).await?;
		wrong.write_all(&[5, 1, 2]).await?;
		assert_eq!(wrong.read_u16().await?, 0x0502);
		wrong.write_all(b"\x01\x05alice\x04fail").await?;
		assert_eq!(wrong.read_u16().await?, 0x0101);
		let dst = listen().await?;
		let client = tokio_socks::tcp::Socks5Stream::connect_with_password(
			proxy,
			dst.local_addr()?,
			"alice",
			"test",
		)
		.await?;
		roundtrip(client.into_inner(), dst).await
	})
	.await?
}

#[tokio::test]
async fn http_auth_forward_and_connect() -> Result<()> {
	let (_child, proxy, mut socket) = start(|addr| {
		format!("http: {{listen: '{addr}', auth: {AUTH}}}\nupstreams: [{{type: direct}}]")
	})
	.await?;
	timeout(LIMIT, async {
		let dst = listen().await?;
		let addr = dst.local_addr()?;
		let connect = |auth: &str| format!("CONNECT {addr} HTTP/1.1\r\nHost: {addr}\r\n{auth}\r\n");
		socket.write_all(connect("").as_bytes()).await?;
		assert!(headers(&mut socket).await?.starts_with("HTTP/1.1 407 "));
		let mut wrong = TcpStream::connect(proxy).await?;
		wrong
			.write_all(connect("Proxy-Authorization: Basic YWxpY2U6ZmFpbA==\r\n").as_bytes())
			.await?;
		assert!(headers(&mut wrong).await?.starts_with("HTTP/1.1 407 "));

		let mut req = TcpStream::connect(proxy).await?;
		let request = format!(
			"GET http://{addr}/hello?q=ok HTTP/1.1\r\nHost: ignored.test\r\n{BASIC}Connection: close\r\nConnection: X-Local\r\nX-Local: request\r\n\r\n"
		);
		req.write_all(request.as_bytes()).await?;
		let (mut origin, _) = dst.accept().await?;
		let request = headers(&mut origin).await?;
		assert!(request.starts_with("GET /hello?q=ok HTTP/1.1\r\n"));
		assert!(
			request
				.to_ascii_lowercase()
				.contains(&format!("host: {addr}\r\n"))
		);
		assert!(!request.to_ascii_lowercase().contains("proxy-authorization"));
		assert!(!request.to_ascii_lowercase().contains("x-local"));
		origin
			.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\nConnection: X-Local\r\nX-Local: response\r\nContent-Length: 2\r\n\r\nok")
			.await?;
		let response = headers(&mut req).await?;
		assert!(response.starts_with("HTTP/1.1 200 "));
		assert!(!response.to_ascii_lowercase().contains("x-local"));
		let mut body = [0; 2];
		req.read_exact(&mut body).await?;
		assert_eq!(&body, b"ok");

		let mut good = TcpStream::connect(proxy).await?;
		good.write_all(connect(BASIC).as_bytes()).await?;
		assert!(headers(&mut good).await?.starts_with("HTTP/1.1 200 "));
		roundtrip(good, dst).await
	})
	.await?
}

#[tokio::test]
async fn direct_tcp_tunnel() -> Result<()> {
	let dst = listen().await?;
	let target = dst.local_addr()?;
	let (_child, _, socket) = start(|addr| {
		format!(
			"tunnels: [{{listen: '{addr}', target: '{target}'}}]\nupstreams: [{{type: direct}}]"
		)
	})
	.await?;
	timeout(LIMIT, roundtrip(socket, dst)).await?
}

#[tokio::test]
async fn tunnel_retries_via_http_and_socks_upstreams() -> Result<()> {
	let dst = listen().await?;
	let target = dst.local_addr()?;
	let unavailable = listen().await?;
	let failed = unavailable.local_addr()?;
	let (_socks, socks, _) = start(|addr| {
		format!("socks: {{listen: '{addr}', auth: {AUTH}}}\nupstreams: [{{type: direct}}]")
	})
	.await?;
	let (_http, http, _) = start(|addr| {
		format!(
			"http: {{listen: '{addr}', auth: {AUTH}}}
upstreams: [{{type: socks5, address: '{socks}', auth: {AUTH}}}]"
		)
	})
	.await?;
	let (_child, _, socket) = start(|addr| {
		format!(
			"tunnels: [{{listen: '{addr}', target: '{target}'}}]
upstreams:
  - {{type: http, address: '{failed}'}}
  - {{type: http, address: '{http}', auth: {AUTH}}}"
		)
	})
	.await?;
	timeout(LIMIT, async {
		let (mut first, _) = unavailable.accept().await?;
		assert!(
			headers(&mut first)
				.await?
				.starts_with(&format!("CONNECT {target} HTTP/1.1"))
		);
		first
			.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n")
			.await?;
		roundtrip(socket, dst).await
	})
	.await?
}

#[tokio::test]
async fn health_does_not_open_a_tunnel() -> Result<()> {
	let dst = listen().await?;
	let target = dst.local_addr()?;
	let config = |addr| {
		format!(
			"tunnels: [{{listen: '{addr}', target: '{target}'}}]\nupstreams: [{{type: direct}}]"
		)
	};
	let (_child, addr, first) = start(config).await?;
	drop(first);
	drop(timeout(LIMIT, dst.accept()).await??);
	let mut yaml = tempfile::NamedTempFile::new()?;
	yaml.write_all(config(addr).as_bytes())?;
	let result = Command::new(env!("CARGO_BIN_EXE_retriever"))
		.args(["health", "-c"])
		.arg(yaml.path())
		.env_clear()
		.output()
		.await?;
	assert!(result.status.success(), "{:?}", result.stderr);
	assert!(
		timeout(Duration::from_millis(300), dst.accept())
			.await
			.is_err()
	);
	Ok(())
}

#[tokio::test]
async fn one_target_error_does_not_disable_a_healthy_proxy() -> Result<()> {
	let primary = listen().await?;
	let secondary = listen().await?;
	let (_child, proxy, mut first) = start(|addr| format!(
		"http: {{listen: '{addr}'}}\nupstreams:\n  - {{type: http, address: '{}'}}\n  - {{type: http, address: '{}'}}",
		primary.local_addr().unwrap(), secondary.local_addr().unwrap()
	)).await?;
	timeout(LIMIT, async {
		first
			.write_all(b"CONNECT one.test:443 HTTP/1.1\r\nHost: one.test:443\r\n\r\n")
			.await?;
		for upstream in [&primary, &secondary] {
			let (mut stream, _) = upstream.accept().await?;
			assert!(
				headers(&mut stream)
					.await?
					.starts_with("CONNECT one.test:443 ")
			);
			stream
				.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n")
				.await?;
		}
		assert!(headers(&mut first).await?.starts_with("HTTP/1.1 502 "));
		let mut second = TcpStream::connect(proxy).await?;
		second
			.write_all(b"CONNECT two.test:443 HTTP/1.1\r\nHost: two.test:443\r\n\r\n")
			.await?;
		let (mut stream, _) = tokio::select! {
			res = primary.accept() => res?,
			_ = secondary.accept() => anyhow::bail!("primary incorrectly skipped"),
		};
		assert!(
			headers(&mut stream)
				.await?
				.starts_with("CONNECT two.test:443 ")
		);
		stream.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await?;
		assert!(headers(&mut second).await?.starts_with("HTTP/1.1 200 "));
		Ok(())
	})
	.await?
}

async fn terminate(child: &Child) -> Result<()> {
	let status = Command::new("kill")
		.args(["-TERM", &child.id().context("missing pid")?.to_string()])
		.status()
		.await?;
	assert!(status.success());
	Ok(())
}

#[tokio::test]
async fn termination_drains_established_tunnel() -> Result<()> {
	timeout(LIMIT, async {
		let dst = listen().await?;
		let target = dst.local_addr()?;
		let (mut child, listen_addr, mut socket) = start(|addr| {
			format!(
				"tunnels: [{{listen: '{addr}', target: '{target}'}}]\nupstreams: [{{type: direct}}]"
			)
		})
		.await?;
		let (mut remote, _) = dst.accept().await?;
		terminate(&child).await?;
		// Вторая проба сразу после сигнала сама могла открыть ещё один туннель до остановки.
		sleep(Duration::from_millis(5200)).await;
		assert!(TcpStream::connect(listen_addr).await.is_err());
		remote.write_all(b"last bytes").await?;
		remote.shutdown().await?;
		let mut bytes = Vec::new();
		socket.read_to_end(&mut bytes).await?;
		assert_eq!(bytes, b"last bytes");
		socket.shutdown().await?;
		assert!(child.wait().await?.success());
		Ok(())
	})
	.await?
}

#[tokio::test]
async fn shutdown_timeout_limits_stuck_tunnel() -> Result<()> {
	let dst = listen().await?;
	let target = dst.local_addr()?;
	let (mut child, _, _socket) = start(|addr| {
		format!("shutdownTimeout: 250ms\ntunnels: [{{listen: '{addr}', target: '{target}'}}]\nupstreams: [{{type: direct}}]")
	}).await?;
	let (_remote, _) = timeout(LIMIT, dst.accept()).await??;
	let started = std::time::Instant::now();
	terminate(&child).await?;
	assert!(
		timeout(Duration::from_secs(3), child.wait())
			.await??
			.success()
	);
	assert!(started.elapsed() >= Duration::from_millis(200));
	Ok(())
}

#[tokio::test]
async fn shutdown_closes_idle_http_keepalive() -> Result<()> {
	let (mut child, addr, mut socket) = start(|addr| {
		format!("mirror: {{listen: '{addr}', publicUrl: 'http://{addr}', auth: {{password: test}}}}\nupstreams: [{{type: direct}}]")
	}).await?;
	socket
		.write_all(
			format!(
				"GET /v2/ HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Basic cmVhZGVyOnRlc3Q=\r\n\r\n"
			)
			.as_bytes(),
		)
		.await?;
	assert!(
		timeout(LIMIT, headers(&mut socket))
			.await??
			.starts_with("HTTP/1.1 200 ")
	);
	let mut body = [0; 2];
	socket.read_exact(&mut body).await?;
	assert_eq!(&body, b"{}");
	terminate(&child).await?;
	assert!(
		timeout(Duration::from_secs(3), child.wait())
			.await??
			.success()
	);
	Ok(())
}
