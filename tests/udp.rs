use std::{io::Write, net::SocketAddr, process::Stdio, time::Duration};

use anyhow::{Context, Result, ensure};
use tokio::{
	io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
	net::{TcpListener, TcpStream, UdpSocket},
	process::{Child, Command},
	time::timeout,
};

const AUTH: &str = "{username: alice, password: test}";
const WAIT: Duration = Duration::from_secs(5);

async fn launch(extra: &str, exits: &str) -> Result<(Child, SocketAddr)> {
	static START: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
	let _guard = START.lock().await;
	let reserved = TcpListener::bind("127.0.0.1:0").await?;
	let addr = reserved.local_addr()?;
	let mut yaml = tempfile::NamedTempFile::new()?;
	writeln!(
		yaml,
		"socks: {{listen: '{addr}'{extra}}}\nupstreams: [{exits}]"
	)?;
	drop(reserved);
	let mut child = Command::new(env!("CARGO_BIN_EXE_retriever"))
		.arg("run")
		.arg("-c")
		.arg(yaml.path())
		.env_clear()
		.env("TOKIO_WORKER_THREADS", "2")
		.stderr(Stdio::piped())
		.kill_on_drop(true)
		.spawn()?;
	let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
	timeout(WAIT, async {
		while let Some(line) = lines.next_line().await? {
			if line.contains("listening on") {
				return Ok::<_, anyhow::Error>(());
			}
			eprintln!("{line}");
		}
		anyhow::bail!("listener not started")
	})
	.await??;
	Ok((child, addr))
}

async fn control(addr: SocketAddr, auth: bool) -> Result<TcpStream> {
	let mut tcp = TcpStream::connect(addr).await?;
	let method = if auth { 2 } else { 0 };
	tcp.write_all(&[5, 1, method]).await?;
	assert_eq!(tcp.read_u16().await?, 0x0500 | u16::from(method));
	if auth {
		tcp.write_all(b"\x01\x05alice\x04test").await?;
		assert_eq!(tcp.read_u16().await?, 0x0100);
	}
	Ok(tcp)
}

async fn associate(tcp: &mut TcpStream, port: u16, expected: u8) -> Result<SocketAddr> {
	let mut request = [5, 3, 0, 1, 0, 0, 0, 0, 0, 0];
	request[8..].copy_from_slice(&port.to_be_bytes());
	tcp.write_all(&request).await?;
	let mut response = [0; 10];
	timeout(WAIT, tcp.read_exact(&mut response)).await??;
	assert_eq!(response[..4], [5, expected, 0, 1]);
	let [_, _, _, _, a, b, c, d, hi, lo] = response;
	Ok(SocketAddr::from((
		[a, b, c, d],
		u16::from_be_bytes([hi, lo]),
	)))
}

fn packet(dst: SocketAddr, data: &[u8]) -> Vec<u8> {
	let mut header = vec![0, 0, 0];
	match dst {
		SocketAddr::V4(v) => {
			header.push(1);
			header.extend(v.ip().octets());
		}
		SocketAddr::V6(v) => {
			header.push(4);
			header.extend(v.ip().octets());
		}
	}
	header.extend(dst.port().to_be_bytes());
	header.extend(data);
	header
}

async fn receive(socket: &UdpSocket, payload: &[u8]) -> Result<SocketAddr> {
	let mut buf = [0; 512];
	let (len, peer) = timeout(WAIT, socket.recv_from(&mut buf)).await??;
	assert_eq!(&buf[..len], payload);
	Ok(peer)
}
async fn quiet(socket: &UdpSocket) {
	assert!(
		timeout(Duration::from_millis(120), socket.recv(&mut [0; 16]))
			.await
			.is_err()
	);
}

#[tokio::test]
async fn disabled_by_default_and_requires_udp_exit() -> Result<()> {
	let (_p, addr) = launch("", "{type: direct}").await?;
	let mut tcp = control(addr, false).await?;
	associate(&mut tcp, 0, 7).await?;
	let status = Command::new(env!("CARGO_BIN_EXE_retriever"))
		.env_clear()
		.env("RETR_SOCKS__LISTEN", "127.0.0.1:1080")
		.env(
			"RETR_UPSTREAMS",
			"[{type: http, address: '127.0.0.1:3128'}]",
		)
		.arg("check")
		.args(["--set", "socks.udp=true"])
		.output()
		.await?;
	assert!(!status.status.success());
	Ok(())
}

#[tokio::test]
async fn direct_udp_is_bound_to_clients_and_destinations() -> Result<()> {
	let (_p, addr) = launch(&format!(", udp: true, auth: {AUTH}"), "{type: direct}").await?;
	let mut invalid = TcpStream::connect(addr).await?;
	invalid.write_all(&[5, 1, 0]).await?;
	assert_eq!(invalid.read_u16().await?, 0x05ff);

	let mut tcp = control(addr, true).await?;
	let client = UdpSocket::bind("127.0.0.1:0").await?;
	let udp = associate(&mut tcp, client.local_addr()?.port(), 0).await?;
	ensure!(udp.ip() == addr.ip() && udp.port() != 0);
	let target = UdpSocket::bind("127.0.0.1:0").await?;
	let other = UdpSocket::bind("127.0.0.1:0").await?;
	let query = packet(target.local_addr()?, b"ping");
	other.send_to(&query, udp).await?;
	let mut fragments = query.clone();
	fragments[2] = 1;
	client.send_to(&fragments, udp).await?;
	client.send_to(&[0, 0, 0, 3, 255], udp).await?;
	quiet(&target).await;

	client.send_to(&query, udp).await?;
	let outgoing = receive(&target, b"ping").await?;
	other.send_to(b"unrequested", outgoing).await?;
	quiet(&client).await;
	target.send_to(b"pong", outgoing).await?;
	assert_eq!(
		receive(&client, &packet(target.local_addr()?, b"pong")).await?,
		udp
	);
	tcp.shutdown().await?;
	assert_eq!(timeout(WAIT, tcp.read(&mut [0])).await??, 0);
	client.send_to(&query, udp).await?;
	quiet(&target).await;
	Ok(())
}

#[tokio::test]
async fn socks_upstream_and_fallback() -> Result<()> {
	let (_first, unavailable) = launch("", "{type: direct}").await?;
	let (_second, remote) = launch(&format!(", udp: true, auth: {AUTH}"), "{type: direct}").await?;
	let exits = format!(
		"{{type: socks5, address: '{unavailable}'}},{{type: socks5, address: '{remote}', auth: {AUTH}}}"
	);
	let (_proxy, addr) = launch(", udp: true", &exits).await?;
	let mut tcp = control(addr, false).await?;
	let relay = associate(&mut tcp, 0, 0).await?;
	let client = UdpSocket::bind("127.0.0.1:0").await?;
	let target = UdpSocket::bind("127.0.0.1:0").await?;
	let request = packet(target.local_addr()?, b"through upstream");
	client.send_to(&request, relay).await?;
	let peer = receive(&target, b"through upstream").await?;
	target.send_to(b"reply", peer).await?;
	assert_eq!(
		receive(&client, &packet(target.local_addr()?, b"reply")).await?,
		relay
	);
	Ok(())
}

#[tokio::test]
async fn socks_remote_dns_preserves_domain() -> Result<()> {
	let mock = TcpListener::bind("127.0.0.1:0").await?;
	let relay = UdpSocket::bind("127.0.0.1:0").await?;
	let exits = format!("{{type: socks5, address: '{}'}}", mock.local_addr()?);
	let (_proxy, addr) = launch(", udp: true", &exits).await?;
	let mut tcp = control(addr, false).await?;
	let client = UdpSocket::bind("127.0.0.1:0").await?;
	let request = b"\0\0\0\x03\x0drelay.invalid\0\x35probe";
	let upstream = async {
		let (mut sock, _) = mock.accept().await?;
		let mut hello = [0; 3];
		sock.read_exact(&mut hello).await?;
		assert_eq!(hello, [5, 1, 0]);
		sock.write_all(&[5, 0]).await?;
		let mut associate = [0; 10];
		sock.read_exact(&mut associate).await?;
		assert_eq!(&associate[..4], &[5, 3, 0, 1]);
		let mut reply = vec![5, 0, 0, 1, 0, 0, 0, 0];
		reply.extend(relay.local_addr()?.port().to_be_bytes());
		sock.write_all(&reply).await?;
		let from = receive(&relay, request).await?;
		relay.send_to(request, from).await?;
		Ok::<_, anyhow::Error>(sock)
	};
	let downstream = async {
		let addr = associate(&mut tcp, 0, 0).await?;
		client.send_to(request, addr).await?;
		receive(&client, request).await?;
		Ok(())
	};
	let (upstream, ()) = timeout(WAIT, async { tokio::try_join!(upstream, downstream) }).await??;
	drop(upstream);
	assert_eq!(
		timeout(WAIT, tcp.read(&mut [0]))
			.await
			.context("remote close")??,
		0
	);
	Ok(())
}

#[tokio::test]
async fn udp_claimed_peer_is_checked_and_ipv6_roundtrips() -> Result<()> {
	let (_proxy, addr) = launch(", udp: true", "{type: direct}").await?;
	let mut mismatch = control(addr, false).await?;
	mismatch
		.write_all(&[5, 3, 0, 1, 127, 0, 0, 2, 0, 0])
		.await?;
	assert_eq!(timeout(WAIT, mismatch.read_u16()).await??, 0x0502);
	let Ok(target) = UdpSocket::bind("[::1]:0").await else {
		return Ok(());
	};
	let mut tcp = control(addr, false).await?;
	let relay = associate(&mut tcp, 0, 0).await?;
	let client = UdpSocket::bind("127.0.0.1:0").await?;
	let other = UdpSocket::bind("127.0.0.1:0").await?;
	let body = packet(target.local_addr()?, b"v6");
	client.send_to(&body, relay).await?;
	let peer = receive(&target, b"v6").await?;
	target.send_to(b"v6", peer).await?;
	receive(&client, &body).await?;
	other.send_to(&body, relay).await?;
	quiet(&target).await;
	Ok(())
}

#[tokio::test]
async fn udp_failed_upstream_never_becomes_direct() -> Result<()> {
	let (_remote, remote) = launch(&format!(", udp: true, auth: {AUTH}"), "{type: direct}").await?;
	let exits = format!(
		"{{type: socks5, address: '{remote}', auth: {{username: alice, password: wrong}}}}"
	);
	let (_proxy, addr) = launch(", udp: true", &exits).await?;
	let mut tcp = control(addr, false).await?;
	associate(&mut tcp, 0, 1).await?;
	Ok(())
}

#[tokio::test]
async fn closing_while_udp_is_opening_cancels_handshake() -> Result<()> {
	let mock = TcpListener::bind("127.0.0.1:0").await?;
	let exits = format!("{{type: socks5, address: '{}'}}", mock.local_addr()?);
	let (_proxy, addr) = launch(", udp: true", &exits).await?;
	let mut tcp = control(addr, false).await?;
	tcp.write_all(&[5, 3, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
	let (mut remote, _) = timeout(WAIT, mock.accept()).await??;
	let mut hello = [0; 3];
	timeout(WAIT, remote.read_exact(&mut hello)).await??;
	drop(tcp);
	assert_eq!(timeout(WAIT, remote.read(&mut hello)).await??, 0);
	Ok(())
}

#[tokio::test]
async fn udp_resolves_localhost_for_direct_exit() -> Result<()> {
	let (_proxy, addr) = launch(", udp: true", "{type: direct}").await?;
	let mut tcp = control(addr, false).await?;
	let relay = associate(&mut tcp, 0, 0).await?;
	let client = UdpSocket::bind("127.0.0.1:0").await?;
	let v4 = UdpSocket::bind("127.0.0.1:0").await?;
	let port = v4.local_addr()?.port();
	let v6 = UdpSocket::bind(("::1", port)).await.ok();
	let mut request = b"\0\0\0\x03\x09localhost".to_vec();
	request.extend(port.to_be_bytes());
	request.extend(b"name");
	client.send_to(&request, relay).await?;
	let (origin, from) = if let Some(v6) = &v6 {
		tokio::select! {
			r = receive(&v4, b"name") => (&v4, r?),
			r = receive(v6, b"name") => (v6, r?),
		}
	} else {
		(&v4, receive(&v4, b"name").await?)
	};
	origin.send_to(b"reply", from).await?;
	assert_eq!(
		receive(&client, &packet(origin.local_addr()?, b"reply")).await?,
		relay
	);
	Ok(())
}
