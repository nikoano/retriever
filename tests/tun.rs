use std::{
	io,
	net::{IpAddr, SocketAddr},
	pin::Pin,
	task::{Context, Poll, ready},
	time::Duration,
};

use anyhow::{Context as _, Result, bail};
use etherparse::{
	IpHeaders, IpNumber, IpSlice, PacketBuilder, PacketBuilderStep, TcpSlice, UdpSlice,
};
use hickory_proto::op::{Message, ResponseCode};
use retriever_core::tun::{Options, run};
use tokio::{
	io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf},
	net::{TcpListener, TcpStream, UdpSocket},
	sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
	task::JoinHandle,
	time::timeout,
};
use tokio_util::sync::CancellationToken;

const WAIT: Duration = Duration::from_secs(5);
const QUIET: Duration = Duration::from_millis(150);
const DIRECT: &str = "
listeners: [{name: apps, type: mixed, listen: '127.0.0.1:7890', via: [local]}]
upstreams: [{name: local, type: direct}]
";

// В отличие от потока TCP, устройство сохраняет границы IP-пакетов.
struct Device {
	input: UnboundedReceiver<Vec<u8>>,
	output: UnboundedSender<Vec<u8>>,
}

impl AsyncRead for Device {
	fn poll_read(
		mut self: Pin<&mut Self>,
		cx: &mut Context<'_>,
		buf: &mut ReadBuf<'_>,
	) -> Poll<io::Result<()>> {
		if let Some(packet) = ready!(self.input.poll_recv(cx)) {
			buf.put_slice(&packet);
		}
		Poll::Ready(Ok(()))
	}
}

impl AsyncWrite for Device {
	fn poll_write(
		self: Pin<&mut Self>,
		_: &mut Context<'_>,
		bytes: &[u8],
	) -> Poll<io::Result<usize>> {
		self.output
			.send(bytes.to_vec())
			.map_err(|_| io::ErrorKind::BrokenPipe)?;
		Poll::Ready(Ok(bytes.len()))
	}

	fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
		Poll::Ready(Ok(()))
	}

	fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
		Poll::Ready(Ok(()))
	}
}

struct Tunnel {
	input: UnboundedSender<Vec<u8>>,
	output: UnboundedReceiver<Vec<u8>>,
	stop: CancellationToken,
	task: JoinHandle<Result<()>>,
}

fn options() -> Result<Options> {
	Ok(Options {
		listener: "apps".into(),
		routes: vec![],
		sources: vec!["10.77.0.2/32".parse()?, "fd00:77::2/128".parse()?],
		exclude: vec![],
		mtu: 1500,
	})
}

impl Tunnel {
	fn start(yaml: &str, options: Options) -> Result<Self> {
		retriever_core::init();
		let cfg = retriever_core::parse(&noyalib::from_str(yaml)?)?;
		Ok(Self::spawn(|device, stop| run(cfg, options, device, stop)))
	}

	fn spawn<F: Future<Output = Result<()>> + Send + 'static>(
		run: impl FnOnce(Device, CancellationToken) -> F,
	) -> Self {
		let (input, rx) = unbounded_channel();
		let (tx, output) = unbounded_channel();
		let device = Device {
			input: rx,
			output: tx,
		};
		let stop = CancellationToken::new();
		let task = tokio::spawn(run(device, stop.clone()));
		Self {
			input,
			output,
			stop,
			task,
		}
	}

	async fn stop(self) -> Result<()> {
		self.stop.cancel();
		timeout(WAIT, self.task).await???;
		assert!(self.input.is_closed());
		Ok(())
	}

	async fn packet(&mut self) -> Result<Vec<u8>> {
		timeout(WAIT, self.output.recv())
			.await?
			.context("TUN stopped")
	}

	fn udp(&self, src: SocketAddr, dst: SocketAddr, body: &[u8]) -> Result<()> {
		let mut frame = Vec::new();
		ip(src, dst)
			.udp(src.port(), dst.port())
			.write(&mut frame, body)?;
		self.input.send(frame)?;
		Ok(())
	}

	fn tcp(
		&self,
		src: SocketAddr,
		dst: SocketAddr,
		seq: u32,
		ack: Option<u32>,
		body: &[u8],
	) -> Result<()> {
		let tcp = ip(src, dst).tcp(src.port(), dst.port(), seq, 32768);
		let tcp = match ack {
			None => tcp.syn(),
			Some(n) if body.is_empty() => tcp.ack(n),
			Some(n) => tcp.ack(n).psh(),
		};
		let mut frame = Vec::new();
		tcp.write(&mut frame, body)?;
		self.input.send(frame)?;
		Ok(())
	}
}

fn ip(src: SocketAddr, dst: SocketAddr) -> PacketBuilderStep<IpHeaders> {
	match (src.ip(), dst.ip()) {
		(IpAddr::V4(a), IpAddr::V4(b)) => PacketBuilder::ipv4(a.octets(), b.octets(), 64),
		(IpAddr::V6(a), IpAddr::V6(b)) => PacketBuilder::ipv6(a.octets(), b.octets(), 64),
		_ => unreachable!(),
	}
}

fn reply(
	frame: &[u8],
	client: SocketAddr,
	server: SocketAddr,
	protocol: IpNumber,
) -> Result<&[u8]> {
	let packet = IpSlice::from_slice(frame)?;
	assert_eq!(packet.payload_ip_number(), protocol);
	assert_eq!(packet.source_addr(), server.ip());
	assert_eq!(packet.destination_addr(), client.ip());
	let payload = packet.payload().payload;
	assert_eq!(&payload[..2], &server.port().to_be_bytes());
	assert_eq!(&payload[2..4], &client.port().to_be_bytes());
	Ok(payload)
}

async fn udp_echo(src: SocketAddr, target: UdpSocket) -> Result<()> {
	let mut tun = Tunnel::start(DIRECT, options()?)?;
	let dst = target.local_addr()?;
	let other = SocketAddr::new(src.ip(), src.port() + 1);
	let mut buf = [0; 128];
	let mut damaged = vec![];
	ip(src, dst)
		.udp(src.port(), dst.port())
		.write(&mut damaged, b"bad")?;
	*damaged.last_mut().unwrap() ^= 1;
	tun.input.send(vec![0x45])?;
	tun.input.send(damaged)?;
	tun.udp(src, dst, b"one")?;
	let (n, first) = timeout(WAIT, target.recv_from(&mut buf)).await??;
	assert_eq!(&buf[..n], b"one");
	tun.udp(other, dst, b"two")?;
	let (n, second) = timeout(WAIT, target.recv_from(&mut buf)).await??;
	assert_eq!(&buf[..n], b"two");
	assert_ne!(first, second);
	for (addr, client, body) in [(second, other, b"two"), (first, src, b"one")] {
		target.send_to(body, addr).await?;
		let frame = tun.packet().await?;
		let udp = UdpSlice::from_slice(reply(&frame, client, dst, IpNumber::UDP)?)?;
		assert_eq!(udp.payload(), body);
		let header = udp.to_header();
		let checksum = match (dst.ip(), client.ip()) {
			(IpAddr::V4(a), IpAddr::V4(b)) => {
				header.calc_checksum_ipv4_raw(a.octets(), b.octets(), body)?
			}
			(IpAddr::V6(a), IpAddr::V6(b)) => {
				header.calc_checksum_ipv6_raw(a.octets(), b.octets(), body)?
			}
			_ => unreachable!(),
		};
		assert_eq!(header.checksum, checksum);
	}
	tun.stop().await
}

#[tokio::test]
async fn udp_flows_keep_their_source_ports_and_ip_family() -> Result<()> {
	udp_echo(
		"10.77.0.2:40000".parse()?,
		UdpSocket::bind("127.0.0.1:0").await?,
	)
	.await?;
	if let Ok(v6) = UdpSocket::bind("[::1]:0").await {
		udp_echo("[fd00:77::2]:40000".parse()?, v6).await?;
	}
	Ok(())
}

#[tokio::test]
async fn bad_ipv4_headers_do_not_fill_an_active_udp_queue() -> Result<()> {
	let tun = Tunnel::start(DIRECT, options()?)?;
	let target = UdpSocket::bind("127.0.0.1:0").await?;
	let src = "10.77.0.2:40000".parse()?;
	let dst = target.local_addr()?;
	let mut buf = [0; 32];
	tun.udp(src, dst, b"start")?;
	let (_, first) = timeout(WAIT, target.recv_from(&mut buf)).await??;
	let mut packet = vec![];
	ip(src, dst)
		.udp(src.port(), dst.port())
		.write(&mut packet, b"bad")?;
	packet[10] ^= 1;
	for _ in 0..128 {
		tun.input.send(packet.clone())?;
	}
	tun.udp(src, dst, b"again")?;
	let (n, next) = timeout(WAIT, target.recv_from(&mut buf)).await??;
	assert_eq!(&buf[..n], b"again");
	assert_eq!(first, next);
	tun.stop().await
}

#[tokio::test]
async fn ssh_with_direct_backup_cannot_expose_udp() -> Result<()> {
	use russh::keys;
	let key = keys::PrivateKey::random(&mut rand::rng(), keys::Algorithm::Ed25519)?;
	let yaml=format!("listeners: [{{name: apps, type: mixed, listen: '127.0.0.1:7890', via: [relay, local]}}]
upstreams:
  - {{name: relay, type: ssh, host: localhost, port: 2222, username: local, agent: true, serverHostKey: '{}'}}
  - {{name: local, type: direct}}",key.public_key().to_openssh()?);
	let tun = Tunnel::start(&yaml, options()?)?;
	let target = UdpSocket::bind("127.0.0.1:0").await?;
	let src = "10.77.0.2:40000".parse()?;
	tun.udp(src, target.local_addr()?, b"private")?;
	assert!(timeout(QUIET, target.recv(&mut [0; 32])).await.is_err());
	tun.stop().await
}

#[tokio::test]
async fn udp_never_skips_a_tcp_only_upstream_to_reach_direct() -> Result<()> {
	let proxy = TcpListener::bind("127.0.0.1:0").await?;
	let yaml = format!("listeners: [{{name: apps, type: mixed, listen: '127.0.0.1:7890', udp: true, via: [web, local]}}]
upstreams:
  - {{name: web, type: http, address: '{}'}}
  - {{name: local, type: direct}}",proxy.local_addr()?);
	let tun = Tunnel::start(&yaml, options()?)?;
	let target = UdpSocket::bind("127.0.0.1:0").await?;
	tun.udp("10.77.0.2:40000".parse()?, target.local_addr()?, b"blocked")?;
	assert!(timeout(QUIET, target.recv(&mut [0; 32])).await.is_err());
	tun.stop().await
}

#[tokio::test]
async fn foreign_source_exclusion_and_listener_address_do_not_reach_udp() -> Result<()> {
	let target = UdpSocket::bind("127.0.0.1:0").await?;
	let dst = target.local_addr()?;
	let src = "10.77.0.2:40000".parse()?;
	let mut excluded = options()?;
	excluded.exclude.push("127.0.0.1/32".parse()?);
	let own = DIRECT.replace("127.0.0.1:7890", &dst.to_string());
	for (yaml, cfg, source) in [
		(DIRECT, options()?, "10.77.0.3:40000".parse()?),
		(DIRECT, excluded, src),
		(own.as_str(), options()?, src),
	] {
		let tun = Tunnel::start(yaml, cfg)?;
		tun.udp(source, dst, b"blocked")?;
		assert!(timeout(QUIET, target.recv(&mut [0; 32])).await.is_err());
		tun.stop().await?;
	}
	Ok(())
}

async fn connect(proxy: &TcpListener, target: SocketAddr) -> Result<TcpStream> {
	let (mut stream, _) = proxy.accept().await?;
	let mut headers = Vec::new();
	while !headers.ends_with(b"\r\n\r\n") {
		if headers.len() >= 4096 {
			bail!("CONNECT headers too large");
		}
		headers.push(stream.read_u8().await?);
	}
	assert!(String::from_utf8(headers)?.starts_with(&format!("CONNECT {target} HTTP/1.1\r\n")));
	Ok(stream)
}

fn routed(default: SocketAddr, web: SocketAddr, route: &str) -> Result<Tunnel> {
	let yaml = format!(
		"dns: {{servers: ['https://1.1.1.1:8443/dns-query']}}
listeners:
  - {{name: apps, type: socks5, listen: '127.0.0.1:7890', via: [first]}}
  - {{name: routed, type: http, listen: '127.0.0.1:7891', via: [second]}}
upstreams:
  - {{name: first, type: http, address: '{default}'}}
  - {{name: second, type: http, address: '{web}'}}"
	);
	let mut opts = options()?;
	opts.routes.push(format!("{route}=routed"));
	Tunnel::start(&yaml, opts)
}

async fn tcp_relay(client: SocketAddr, dst: SocketAddr, route: &str) -> Result<()> {
	let default = TcpListener::bind("127.0.0.1:0").await?;
	let web = TcpListener::bind("127.0.0.1:0").await?;
	let tun = routed(default.local_addr()?, web.local_addr()?, route)?;
	exchange(tun, web, client, dst).await
}

async fn exchange(
	mut tun: Tunnel,
	web: TcpListener,
	client: SocketAddr,
	dst: SocketAddr,
) -> Result<()> {
	tun.tcp(client, dst, 100, None, &[])?;
	let frame = tun.packet().await?;
	let syn = TcpSlice::from_slice(reply(&frame, client, dst, IpNumber::TCP)?)?;
	assert!(syn.syn() && syn.ack() && !syn.rst());
	assert_eq!(syn.acknowledgment_number(), 101);
	let seq = syn.sequence_number().wrapping_add(1);
	tun.tcp(client, dst, 101, Some(seq), &[])?;
	tun.tcp(client, dst, 101, Some(seq), b"ping")?;
	let mut upstream = connect(&web, dst).await?;
	upstream.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await?;
	let mut data = [0; 4];
	upstream.read_exact(&mut data).await?;
	assert_eq!(&data, b"ping");
	upstream.write_all(b"pong").await?;
	let mut received = Vec::new();
	while received.len() < 4 {
		let frame = tun.packet().await?;
		let segment = TcpSlice::from_slice(reply(&frame, client, dst, IpNumber::TCP)?)?;
		assert!(!segment.rst() && segment.ack());
		if !segment.payload().is_empty() {
			assert_eq!(
				segment.sequence_number(),
				seq.wrapping_add(received.len() as u32)
			);
			assert_eq!(segment.acknowledgment_number(), 105);
			received.extend_from_slice(segment.payload());
			tun.tcp(
				client,
				dst,
				105,
				Some(seq.wrapping_add(received.len() as u32)),
				&[],
			)?;
		}
	}
	assert_eq!(received, b"pong");
	tun.stop().await?;
	assert_eq!(upstream.read(&mut data).await?, 0);
	Ok(())
}

#[tokio::test]
async fn tcp_handshake_and_bidirectional_relay_follow_cidr_routes() -> Result<()> {
	for (source, target, route) in [
		("10.77.0.2:40000", "198.51.100.27:443", "198.51.100.0/24"),
		(
			"[fd00:77::2]:40000",
			"[2001:db8:23::a]:443",
			"2001:db8:23::/64",
		),
	] {
		timeout(WAIT, tcp_relay(source.parse()?, target.parse()?, route)).await??;
	}
	Ok(())
}

#[tokio::test]
async fn dns_uses_the_domain_route_and_returns_servfail_when_doh_breaks() -> Result<()> {
	let default = TcpListener::bind("127.0.0.1:0").await?;
	let web = TcpListener::bind("127.0.0.1:0").await?;
	let mut tun = routed(default.local_addr()?, web.local_addr()?, "example.org")?;
	let client = "10.77.0.2:40000".parse()?;
	let dns = "127.0.0.1:53".parse()?;
	let query =
		b"\x41\x23\x01\x00\x00\x01\x00\x00\x00\x00\x00\x00\x07example\x03org\x00\x00\x01\x00\x01";
	tun.udp(client, dns, query)?;
	// Доходим до ClientHello и обрываем соединение на локальном прокси.
	let mut upstream = timeout(WAIT, connect(&web, "1.1.1.1:8443".parse()?)).await??;
	upstream.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await?;
	assert_eq!(timeout(WAIT, upstream.read_u8()).await??, 0x16);
	drop(upstream);
	let frame = tun.packet().await?;
	let udp = UdpSlice::from_slice(reply(&frame, client, dns, IpNumber::UDP)?)?;
	let answer = Message::from_vec(udp.payload())?;
	assert_eq!(answer.id, 0x4123);
	assert_eq!(answer.response_code, ResponseCode::ServFail);
	assert_eq!(answer.queries, Message::from_vec(query)?.queries);
	tun.stop().await
}

#[tokio::test]
async fn socks_udp_excludes_multicast_and_the_upstream_itself() -> Result<()> {
	let proxy = TcpListener::bind("127.0.0.1:0").await?;
	let relay = UdpSocket::bind("127.0.0.1:0").await?;
	let yaml = format!(
		"listeners: [{{name: apps, type: socks5, listen: '127.0.0.1:7890'}}]
upstreams: [{{type: socks5, address: '{}'}}]",
		proxy.local_addr()?
	);
	let mut tun = Tunnel::start(&yaml, options()?)?;
	let client = "10.77.0.2:40000".parse()?;
	tun.udp(client, proxy.local_addr()?, b"loop")?;
	tun.udp(client, "224.0.0.251:5353".parse()?, b"multicast")?;
	assert!(timeout(QUIET, proxy.accept()).await.is_err());
	let dst = "198.51.100.27:443".parse()?;
	tun.udp(client, dst, b"quic")?;
	timeout(WAIT, async {
		let (mut control, _) = proxy.accept().await?;
		let mut buf = [0; 128];
		control.read_exact(&mut buf[..3]).await?;
		assert_eq!(&buf[..3], &[5, 1, 0]);
		control.write_all(&[5, 0]).await?;
		control.read_exact(&mut buf[..10]).await?;
		assert_eq!(&buf[..4], &[5, 3, 0, 1]);
		control.write_all(&[5, 0, 0, 1, 127, 0, 0, 1]).await?;
		control.write_u16(relay.local_addr()?.port()).await?;
		let (n, peer) = relay.recv_from(&mut buf).await?;
		assert_eq!(&buf[..n], b"\0\0\0\x01\xc6\x33\x64\x1b\x01\xbbquic");
		relay.send_to(&buf[..n], peer).await?;
		let frame = tun.packet().await?;
		let udp = UdpSlice::from_slice(reply(&frame, client, dst, IpNumber::UDP)?)?;
		assert_eq!(udp.payload(), b"quic");
		tun.stop().await?;
		assert_eq!(control.read(&mut buf).await?, 0);
		Ok::<_, anyhow::Error>(())
	})
	.await?
}

#[tokio::test]
async fn protected_addresses_and_invalid_sources_are_filtered_before_syn_ack() -> Result<()> {
	use russh::keys;
	let proxy = TcpListener::bind("127.0.0.1:0").await?;
	let key = keys::PrivateKey::random(&mut rand::rng(), keys::Algorithm::Ed25519)?;
	let yaml = format!(
		"dns: {{servers: ['https://1.1.1.1:8443/dns-query']}}
management:
  agent: {{url: 'https://[2001:db8:23::a]:9200', token: 'test-secret-token-123', via: [web]}}
listeners: [{{name: apps, type: mixed, listen: '127.0.0.1:7890', via: [web]}}]
upstreams:
  - {{name: web, type: http, address: '{}'}}
  - {{name: ssh, type: ssh, host: 127.0.0.1, port: 2222, username: local, agent: true, serverHostKey: '{}'}}",
		proxy.local_addr()?,
		key.public_key().to_openssh()?
	);
	let mut opts = options()?;
	opts.exclude.push("198.51.100.0/24".parse()?);
	let mut tun = Tunnel::start(&yaml, opts)?;
	let src = "10.77.0.2:40000".parse()?;
	for dst in [
		"1.1.1.1:8443",
		"127.0.0.1:7890",
		"127.0.0.1:2222",
		"198.51.100.25:443",
	] {
		tun.tcp(src, dst.parse()?, 100, None, &[])?;
	}
	tun.tcp(src, proxy.local_addr()?, 100, None, &[])?;
	tun.tcp(
		"[fd00:77::2]:40000".parse()?,
		"[2001:db8:23::a]:9200".parse()?,
		100,
		None,
		&[],
	)?;
	let allowed = "127.0.0.1:2223".parse()?;
	tun.tcp("10.77.0.3:40000".parse()?, allowed, 100, None, &[])?;
	assert!(timeout(QUIET, tun.output.recv()).await.is_err());
	assert!(timeout(QUIET, proxy.accept()).await.is_err());
	tun.tcp(src, allowed, 100, None, &[])?;
	let frame = tun.packet().await?;
	let syn = TcpSlice::from_slice(reply(&frame, src, allowed, IpNumber::TCP)?)?;
	assert!(syn.syn() && syn.ack());
	tun.stop().await
}

#[tokio::test]
async fn lost_device_is_an_error_unless_the_tunnel_was_cancelled() -> Result<()> {
	let tun = Tunnel::start(DIRECT, options()?)?;
	drop(tun.input);
	assert!(timeout(WAIT, tun.task).await??.is_err());
	Ok(())
}

#[tokio::test]
async fn mobile_vpn_counts_traffic_for_hub_without_direct_fallback() -> Result<()> {
	use retriever_core::tun::{AppMatch, Direct, Flow, SplitMode, SplitPlatform, SplitRules, Vpn};
	use std::sync::Arc;
	struct Mobile;

	#[async_trait::async_trait]
	impl SplitPlatform for Mobile {
		async fn app_match(&self, _: Flow) -> AppMatch {
			AppMatch::Unknown
		}
		async fn tcp(&self, _: SocketAddr) -> Result<Direct<tokio::net::TcpSocket>> {
			bail!("unexpected direct connection")
		}
		async fn udp(&self, _: SocketAddr) -> Result<Direct<UdpSocket>> {
			bail!("unexpected direct connection")
		}
	}

	let web = TcpListener::bind("127.0.0.1:0").await?;
	let yaml = format!(
		"listeners: [{{name: apps, type: mixed, listen: '127.0.0.1:7890'}}]
upstreams: [{{type: http, address: '{}'}}]",
		web.local_addr()?
	);
	let cfg = retriever_core::parse(&noyalib::from_str(&yaml)?)?;
	let rules = SplitRules::parse(SplitMode::Include, true, "")?;
	let vpn = Arc::new(Vpn::prepare_mobile(cfg, options()?, rules, Arc::new(Mobile)).await?);
	let worker = vpn.clone();
	let tun = Tunnel::spawn(|device, stop| async move { worker.run(device, stop).await });
	timeout(
		WAIT,
		exchange(
			tun,
			web,
			"10.77.0.2:40000".parse()?,
			"198.51.100.27:443".parse()?,
		),
	)
	.await??;
	let snapshot = vpn.stats();
	vpn.close().await;
	let totals = snapshot.totals;
	assert_eq!((totals.total, totals.active, totals.errors), (1, 0, 0));
	assert_eq!((totals.rx, totals.tx), (4, 4));
	Ok(())
}

#[tokio::test]
async fn vpn_routes_tcp_through_the_pinned_https_relay() -> Result<()> {
	use retriever_core::{engine::Engine, tun::Vpn};
	use std::sync::Arc;
	retriever_core::init();
	let dir = tempfile::tempdir()?;
	let cert = rcgen::generate_simple_self_signed(vec!["edge.invalid".into()])?;
	let ca = dir.path().join("cert.pem");
	let key = dir.path().join("key.pem");
	std::fs::write(&ca, cert.cert.pem())?;
	std::fs::write(&key, cert.signing_key.serialize_pem())?;
	let web = TcpListener::bind("127.0.0.1:0").await?;
	let socket = tokio::net::TcpSocket::new_v4()?;
	socket.set_reuseaddr(true)?;
	socket.bind("127.0.0.1:0".parse()?)?;
	let edge = socket.local_addr()?;
	let server = Engine::start(noyalib::to_value(&serde_json::json!({
		"http": {"listen":edge,"auth":{"username":"relay","password":"fixture"},
			"tls":{"mode":"manual","cert":ca,"key":key}},
		"upstreams":[{"type":"direct"}]
	}))?)
	.await?;
	let doc = noyalib::to_value(&serde_json::json!({
		"listeners":[{"name":"apps","type":"mixed","listen":"127.0.0.1:7890"}],
		"upstreams":[{"type":"http","address":web.local_addr()?,
			"httpsRelay":{"address":format!("edge.invalid:{}",edge.port()),"ip":edge.ip(),
				"auth":{"username":"relay","password":"fixture"},"caFile":ca}}]
	}))?;
	let vpn = Arc::new(Vpn::prepare(retriever_core::parse(&doc)?, options()?).await?);
	assert_eq!(vpn.endpoints().len(), 1);
	assert_eq!(vpn.endpoints()[0].addr, edge);
	assert!(!vpn.endpoints()[0].udp);
	let worker = vpn.clone();
	let tun = Tunnel::spawn(|device, stop| async move { worker.run(device, stop).await });
	timeout(
		WAIT,
		exchange(
			tun,
			web,
			"10.77.0.2:40000".parse()?,
			"198.51.100.27:443".parse()?,
		),
	)
	.await??;
	vpn.close().await;
	let stats = server.stats().context("missing HTTPS relay")?;
	assert_eq!(stats.upstreams[0].traffic.total, 1);
	assert!(stats.upstreams[0].traffic.tx >= 4);
	server.stop().await
}

#[tokio::test]
async fn explicit_tunnel_dns_leaves_other_resolvers_on_the_remote_route() -> Result<()> {
	use retriever_core::tun::Vpn;
	use std::sync::Arc;
	let web = TcpListener::bind("127.0.0.1:0").await?;
	let doc = format!(
		"listeners: [{{name: apps, type: mixed, listen: '127.0.0.1:7890'}}]
upstreams: [{{type: http, address: '{}'}}]",
		web.local_addr()?
	);
	let cfg = retriever_core::parse(&noyalib::from_str(&doc)?)?;
	let vpn = Arc::new(
		Vpn::prepare_with_dns(
			cfg,
			options()?,
			["10.77.0.1".parse()?, "fd00:77::1".parse()?],
		)
		.await?,
	);
	let worker = vpn.clone();
	let tun = Tunnel::spawn(|device, stop| async move { worker.run(device, stop).await });
	timeout(
		WAIT,
		exchange(
			tun,
			web,
			"10.77.0.2:40000".parse()?,
			"198.51.100.27:53".parse()?,
		),
	)
	.await??;
	vpn.close().await;
	Ok(())
}

#[tokio::test]
async fn udp_burst_during_socks_setup_does_not_accumulate_without_limit() -> Result<()> {
	let proxy = TcpListener::bind("127.0.0.1:0").await?;
	let relay = UdpSocket::bind("127.0.0.1:0").await?;
	let yaml = format!(
		"listeners: [{{name: apps, type: mixed, listen: '127.0.0.1:7890'}}]
upstreams: [{{type: socks5, address: '{}'}}]",
		proxy.local_addr()?
	);
	let mut tun = Tunnel::start(&yaml, options()?)?;
	let client = "10.77.0.2:40000".parse()?;
	let dst = "198.51.100.27:443".parse()?;
	tun.udp(client, dst, b"start")?;
	for n in 0..2048_u16 {
		tun.udp(client, dst, &n.to_be_bytes())?;
	}
	let (mut control, _) = timeout(WAIT, proxy.accept()).await??;
	let mut buf = [0; 128];
	control.read_exact(&mut buf[..3]).await?;
	// Ответ на SYN подтверждает, что стек прочитал предыдущую серию.
	tun.tcp(client, dst, 1, None, &[])?;
	let frame = tun.packet().await?;
	assert!(TcpSlice::from_slice(reply(&frame, client, dst, IpNumber::TCP)?)?.syn());
	control.write_all(&[5, 0]).await?;
	control.read_exact(&mut buf[..10]).await?;
	control.write_all(&[5, 0, 0, 1, 127, 0, 0, 1]).await?;
	control.write_u16(relay.local_addr()?.port()).await?;
	let n = timeout(WAIT, relay.recv(&mut buf)).await??;
	assert_eq!(&buf[10..n], b"start");
	let mut count = 1;
	while timeout(QUIET, relay.recv(&mut buf)).await.is_ok() {
		count += 1;
		assert!(count <= 128, "UDP backlog exceeded 128 packets");
	}
	tun.udp(client, dst, b"again")?;
	let n = timeout(WAIT, relay.recv(&mut buf)).await??;
	assert_eq!(&buf[10..n], b"again");
	tun.stop().await
}
