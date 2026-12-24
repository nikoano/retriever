use std::{
	collections::HashMap,
	future::pending,
	io,
	net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
	time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use futures_util::{StreamExt, stream::FuturesUnordered};
use tokio::{
	io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
	net::{TcpStream, UdpSocket},
	sync::Semaphore,
	time::{Instant, sleep_until, timeout, timeout_at},
};
use zeroize::Zeroizing;

use crate::{
	BoxIo,
	config::{Login, Proxy},
	net::{CONNECT_TIMEOUT, Network},
};

static ASSOCIATIONS: Semaphore = Semaphore::const_new(128);
const MAX_TARGETS: usize = 128;
const MAX_LOOKUPS: usize = 4;
const MAX_DATAGRAM: usize = 65_507;
pub(crate) const IDLE: Duration = Duration::from_secs(300);
const REPLY_WINDOW: Duration = Duration::from_secs(120);

pub(super) struct Endpoints {
	local: IpAddr,
	peer: IpAddr,
}
impl Endpoints {
	pub fn new(tcp: &TcpStream) -> io::Result<Self> {
		Ok(Self {
			local: tcp.local_addr()?.ip().to_canonical(),
			peer: tcp.peer_addr()?.ip().to_canonical(),
		})
	}
}

#[derive(Hash, PartialEq, Eq, Clone)]
enum Target {
	Socket(SocketAddr),
	Name(String, u16),
}

fn valid(addr: SocketAddr) -> bool {
	let ip = addr.ip().to_canonical();
	addr.port() != 0 && !ip.is_multicast() && !ip.is_unspecified() && ip != Ipv4Addr::BROADCAST
}

// RFC 1928 §7. Отдельные фрагменты не пересылаются.
fn parse(data: &[u8]) -> Option<(Target, usize)> {
	if !data.starts_with(&[0, 0, 0]) || data.len() > MAX_DATAGRAM {
		return None;
	}
	let end = match data.get(3)? {
		1 => 8,
		4 => 20,
		3 => 5 + usize::from(*data.get(4)?),
		_ => return None,
	};
	let port = u16::from_be_bytes(data.get(end..end + 2)?.try_into().ok()?);
	if port == 0 {
		return None;
	}
	let ip = match data[3] {
		1 => IpAddr::from(<[u8; 4]>::try_from(&data[4..end]).ok()?),
		4 => IpAddr::from(<[u8; 16]>::try_from(&data[4..end]).ok()?).to_canonical(),
		_ => {
			let name = std::str::from_utf8(&data[5..end]).ok()?;
			if name.is_empty() || name.chars().any(|c| c.is_control() || c.is_whitespace()) {
				return None;
			}
			return Some((Target::Name(name.to_ascii_lowercase(), port), end + 2));
		}
	};
	let dst = SocketAddr::new(ip, port);
	valid(dst).then_some((Target::Socket(dst), end + 2))
}

fn header(address: SocketAddr) -> Vec<u8> {
	let mut data = vec![0, 0, 0];
	match address.ip().to_canonical() {
		IpAddr::V4(ip) => {
			data.push(1);
			data.extend(ip.octets());
		}
		IpAddr::V6(ip) => {
			data.push(4);
			data.extend(ip.octets());
		}
	}
	data.extend(address.port().to_be_bytes());
	data
}

async fn reply(tcp: &mut BoxIo, code: u8, addr: Option<SocketAddr>) -> Result<()> {
	let mut response = header(addr.unwrap_or_else(|| SocketAddr::from(([0; 4], 0))));
	response[0] = 5;
	response[1] = code;
	tcp.write_all(&response).await?;
	ensure!(code == 0, "UDP association rejected");
	Ok(())
}

type Control = Box<dyn AsyncRead + Unpin + Send>;

enum Socks {
	Socket(UdpSocket),
	Turn(Box<crate::turn::udp::Socket>),
}

impl Socks {
	async fn send(&self, data: &[u8]) -> Result<()> {
		match self {
			Self::Socket(socket) => {
				socket.send(data).await?;
				Ok(())
			}
			Self::Turn(socket) => socket.send(data).await,
		}
	}

	async fn recv(&self, data: &mut [u8]) -> io::Result<usize> {
		match self {
			Self::Socket(socket) => socket.recv(data).await,
			Self::Turn(socket) => socket.recv(data).await,
		}
	}
}

async fn upstream(net: &Network, index: usize, proxy: &Proxy) -> Result<(Socks, Control)> {
	let deadline = Instant::now() + CONNECT_TIMEOUT;
	if proxy.turn_relay.is_some() {
		let (socket, control) = net.turn_association(index, proxy, deadline).await?;
		return Ok((Socks::Turn(Box::new(socket)), Box::new(control)));
	}
	let tcp = net.udp_control(index, proxy, deadline).await?;
	let auth = credentials(proxy.auth.as_ref())?;
	let (udp, tcp) = timeout_at(deadline, handshake(&proxy.address, &auth, tcp)).await??;
	Ok((Socks::Socket(udp), Box::new(tcp)))
}

pub(crate) fn credentials(auth: Option<&Login>) -> Result<Zeroizing<Vec<u8>>> {
	let mut data = Zeroizing::new(Vec::new());
	if let Some(login) = auth {
		data.reserve_exact(3 + login.username.len() + login.password.len());
		data.extend([1, login.username.len().try_into()?]);
		data.extend_from_slice(login.username.as_bytes());
		data.push(login.password.len().try_into()?);
		data.extend_from_slice(login.password.as_bytes());
	}
	Ok(data)
}

pub(crate) async fn handshake(
	address: &str,
	auth: &[u8],
	mut tcp: TcpStream,
) -> Result<(UdpSocket, TcpStream)> {
	let method = if auth.is_empty() { 0 } else { 2 };
	tcp.write_all(&[5, 1, method]).await?;
	ensure!(
		tcp.read_u16().await? == 0x0500 | u16::from(method),
		"SOCKS5 method rejected"
	);
	if !auth.is_empty() {
		tcp.write_all(auth).await?;
		ensure!(
			tcp.read_u16().await? == 0x0100,
			"SOCKS5 authentication failed"
		);
	}
	// Внешняя сторона может видеть другой адрес и порт из-за NAT.
	tcp.write_all(&[5, 3, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
	let mut response = [0; 4];
	tcp.read_exact(&mut response).await?;
	ensure!(response[..3] == [5, 0, 0], "SOCKS5 rejected UDP ASSOCIATE");
	let peer = tcp.peer_addr()?.ip().to_canonical();
	let ip = match response[3] {
		1 => IpAddr::from(tcp.read_u32().await?.to_be_bytes()),
		4 => IpAddr::from(tcp.read_u128().await?.to_be_bytes()).to_canonical(),
		3 => {
			let mut name = vec![0; tcp.read_u8().await? as usize];
			tcp.read_exact(&mut name).await?;
			let (host, _) = crate::config::authority(address)?;
			ensure!(
				host.as_bytes().eq_ignore_ascii_case(&name),
				"unexpected SOCKS5 relay name"
			);
			peer
		}
		_ => bail!("unsupported UDP relay address"),
	};
	let port = tcp.read_u16().await?;
	ensure!(
		(ip == peer || ip.is_unspecified()) && port != 0,
		"unexpected SOCKS5 relay"
	);
	let socket = UdpSocket::bind(SocketAddr::new(tcp.local_addr()?.ip().to_canonical(), 0)).await?;
	socket.connect(SocketAddr::new(peer, port)).await?;
	Ok((socket, tcp))
}

struct Exit {
	index: usize,
	output: Output,
}

enum Output {
	Direct {
		v4: Option<UdpSocket>,
		v6: Option<UdpSocket>,
	},
	Socks(Socks),
}

impl Exit {
	async fn open<'a>(
		net: &Network,
		exits: impl IntoIterator<Item = crate::net::UdpExit<'a>>,
	) -> Result<(Self, Option<Control>)> {
		let mut exits = exits.into_iter().peekable();
		while let Some((index, proxy, stats)) = exits.next() {
			if let Some(proxy) = proxy {
				// Последний совместимый выход пробуем и во время паузы.
				if exits.peek().is_some() && net.backoff_active(index) {
					continue;
				}
				if let Ok((udp, tcp)) = upstream(net, index, proxy).await {
					stats.udp_setup(true);
					return Ok((
						Self {
							index,
							output: Output::Socks(udp),
						},
						Some(tcp),
					));
				}
			} else {
				let v4 = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await.ok();
				let v6 = UdpSocket::bind((Ipv6Addr::UNSPECIFIED, 0)).await.ok();
				if v4.is_some() || v6.is_some() {
					stats.udp_setup(true);
					return Ok((
						Self {
							index,
							output: Output::Direct { v4, v6 },
						},
						None,
					));
				}
			}
			stats.udp_setup(false);
		}
		bail!("no usable UDP exit")
	}

	async fn send(
		&self,
		dst: Target,
		packet: &[u8],
		start: usize,
		net: &Network,
	) -> Result<Target> {
		let addr = match dst {
			Target::Socket(addr) => addr,
			Target::Name(ref name, port) if net.resolve_udp(self.index) => net
				.udp_addresses(self.index, name, port)
				.await?
				.into_iter()
				.find(|addr| {
					valid(*addr)
						&& match &self.output {
							Output::Socks(_) => true,
							Output::Direct { v4, v6 } => {
								if addr.is_ipv4() {
									v4.is_some()
								} else {
									v6.is_some()
								}
							}
						}
				})
				.context("no UDP address")?,
			Target::Name(..) => {
				let Output::Socks(s) = &self.output else {
					bail!("missing local UDP resolution")
				};
				s.send(packet).await?;
				return Ok(dst);
			}
		};
		match &self.output {
			Output::Socks(s) => {
				if matches!(dst, Target::Name(..)) {
					let mut data = header(addr);
					data.extend_from_slice(&packet[start..]);
					ensure!(data.len() <= MAX_DATAGRAM, "UDP datagram too large");
					s.send(&data).await?;
				} else {
					s.send(packet).await?;
				}
			}
			Output::Direct { v4, v6 } => {
				let socket = if addr.is_ipv4() { v4 } else { v6 };
				socket
					.as_ref()
					.context("unavailable address family")?
					.send_to(&packet[start..], addr)
					.await?;
			}
		}
		Ok(Target::Socket(addr))
	}

	async fn send_timed(
		&self,
		dst: Target,
		packet: &[u8],
		start: usize,
		net: &Network,
	) -> Option<(Target, usize)> {
		let address = timeout(Duration::from_secs(5), self.send(dst, packet, start, net))
			.await
			.ok()?
			.ok()?;
		Some((address, packet.len() - start))
	}

	async fn receive(&self, buf: &mut [u8]) -> io::Result<(usize, Option<SocketAddr>)> {
		async fn readable(socket: &Option<UdpSocket>) -> io::Result<&UdpSocket> {
			let Some(s) = socket else {
				return pending().await;
			};
			s.readable().await?;
			Ok(s)
		}
		match &self.output {
			Output::Socks(s) => Ok((s.recv(buf).await?, None)),
			Output::Direct { v4, v6 } => loop {
				let socket = tokio::select! {
					s = readable(v4) => s?,
					s = readable(v6) => s?,
				};
				match socket.try_recv_from(buf) {
					Ok((n, peer)) => return Ok((n, Some(peer))),
					Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
					Err(e) => return Err(e),
				}
			},
		}
	}
}

#[derive(Default)]
struct Targets(HashMap<Target, Instant>);
impl Targets {
	fn record(&mut self, addr: Target) {
		if self.0.len() >= MAX_TARGETS
			&& !self.0.contains_key(&addr)
			&& let Some((old, _)) = self.0.iter().min_by_key(|(_, t)| *t)
		{
			self.0.remove(&old.clone());
		}
		self.0.insert(addr, Instant::now());
	}
	fn allows(&self, addr: &Target) -> bool {
		if self.0.get(addr).is_some_and(|t| t.elapsed() < REPLY_WINDOW) {
			return true;
		}
		// Внешний SOCKS5 может вернуть IP вместо домена, который он разрешил сам.
		// В этом случае UDP-сокет всё равно принимает данные только от выбранного ретранслятора.
		let Target::Socket(addr) = addr else {
			return false;
		};
		self.0.iter().any(|(target, t)| {
			matches!(target, Target::Name(_, p) if *p == addr.port()) && t.elapsed() < REPLY_WINDOW
		})
	}

	fn payload_start(&self, packet: &[u8], from: Option<SocketAddr>) -> Option<usize> {
		let (target, start) = match from {
			Some(addr) => (Target::Socket(addr), 0),
			None => parse(packet)?,
		};
		self.allows(&target).then_some(start)
	}

	fn response<'a>(
		&self,
		buf: &'a mut [u8],
		n: usize,
		from: Option<SocketAddr>,
	) -> Option<(&'a [u8], usize)> {
		let start = self.payload_start(&buf[..n], from)?;
		if let Some(addr) = from {
			let head = header(addr);
			if n + head.len() > MAX_DATAGRAM {
				return None;
			}
			buf.copy_within(..n, head.len());
			buf[..head.len()].copy_from_slice(&head);
			Some((&buf[..n + head.len()], head.len()))
		} else {
			Some((&buf[..n], start))
		}
	}
}

// UDP может вернуть ошибку ICMP для предыдущей отправки в следующем recv.
fn destination_error(error: &io::Error) -> bool {
	matches!(
		error.kind(),
		io::ErrorKind::ConnectionRefused
			| io::ErrorKind::ConnectionReset
			| io::ErrorKind::HostUnreachable
			| io::ErrorKind::NetworkUnreachable
	)
}

async fn relay(
	front: UdpSocket,
	peer: IpAddr,
	mut port: u16,
	exit: Exit,
	net: &Network,
) -> Result<()> {
	let stats = net
		.upstream_stats()
		.nth(exit.index)
		.map(|(_, stats, _)| stats)
		.context("missing UDP exit")?;
	let _association = stats.associate();
	let mut requests = vec![0; 65_536];
	let mut responses = vec![0; 65_536];
	let mut allowed = Targets::default();
	let mut lookups = FuturesUnordered::new();
	let mut deadline = Instant::now() + IDLE;
	loop {
		let sent = tokio::select! {
			_ = sleep_until(deadline) => return Ok(()),
			Some(result) = lookups.next(), if !lookups.is_empty() => result,
			event = front.recv_from(&mut requests) => {
				let (len, src) = match event {
					Ok(result) => result,
					Err(err) if destination_error(&err) => continue,
					Err(err) => return Err(err.into()),
				};
				if src.ip() != peer || (port != 0 && src.port() != port) {
					continue;
				}
				let packet = &requests[..len];
				let Some((dst, start)) = parse(packet) else { continue };
				port = src.port();
				if matches!(dst, Target::Name(..)) && net.resolve_udp(exit.index) {
					// Ожидание DNS не останавливает ответы и запросы по IP.
					if lookups.len() < MAX_LOOKUPS {
						let packet = packet.to_vec();
						let exit = &exit;
						lookups.push(async move { exit.send_timed(dst, &packet, start,net).await });
					}
					continue;
				}
				exit.send_timed(dst, packet, start,net).await
			}
			event = exit.receive(&mut responses) => {
				let (n, from) = match event {
					Ok(result) => result,
					Err(err) if destination_error(&err) => continue,
					Err(err) => return Err(err.into()),
				};
				let Some((packet, start)) = allowed.response(&mut responses, n, from) else { continue };
				if front.send_to(packet, SocketAddr::new(peer, port)).await.is_ok() {
					net.metrics.udp(false, packet.len() - start);
					stats.datagram(false,packet.len()-start);
					deadline = Instant::now() + IDLE;
				}
				continue;
			}
		};
		if let Some((address, size)) = sent {
			allowed.record(address);
			net.metrics.udp(true, size);
			stats.datagram(true, size);
			deadline = Instant::now() + IDLE;
		}
	}
}

async fn upstream_closed(control: Option<Control>) {
	match control {
		Some(mut tcp) => {
			let _ = tcp.read_u8().await;
		}
		None => pending().await,
	}
}

pub(crate) async fn tun(
	mut stream: crate::tun::Datagram,
	net: &Network,
	mtu: u16,
	allowed: impl Fn() -> bool + Send,
) -> Result<()> {
	if !allowed() {
		return Ok(());
	}
	let dst = stream.peer_addr();
	ensure!(valid(dst), "invalid UDP destination");
	let limit = usize::from(mtu)
		.checked_sub(if dst.is_ipv4() { 28 } else { 48 })
		.context("MTU too small for UDP")?;
	// udp_exits пропускает TCP-выходы. Для TUN даже явный direct после SSH был бы обходом маршрута.
	let Some(first @ (0, _, stats)) = net.udp_exits().next() else {
		bail!("first exit does not support UDP");
	};
	let (exit, control) = tokio::select! {
		biased;
		_ = net.shutdown.stop.cancelled() => return Ok(()),
		result = Exit::open(net, [first]) => result?,
	};
	let _association = net.metrics.associate();
	let _upstream = stats.associate();
	let relay = async move {
		let mut requests = header(dst);
		let offset = requests.len();
		// ipstack обрезает длинные пакеты. Нужен запас, чтобы отбросить их целиком.
		requests.resize(offset + limit + 1, 0);
		let mut responses = vec![0; usize::from(mtu)];
		let mut targets = Targets::default();
		let mut deadline = Instant::now() + IDLE;
		loop {
			let (up, bytes) = tokio::select! {
				_ = sleep_until(deadline) => return Ok(()),
				event = stream.read(&mut requests[offset..]) => {
					let n = match event {
						Ok(n) => n,
						Err(err) if err.kind() == io::ErrorKind::TimedOut => return Ok(()),
						Err(err) => return Err(err.into()),
					};
					if !allowed() {
						return Ok(());
					}
					if n > limit || (matches!(exit.output, Output::Socks(_)) && n + offset > MAX_DATAGRAM) {
						continue;
					}
					let packet = &requests[..offset + n];
					let Some((address, size)) = exit.send_timed(Target::Socket(dst), packet, offset, net).await else {
						continue;
					};
					targets.record(address);
					(true, size)
				}
				event = exit.receive(&mut responses) => {
					let (n, from) = match event {
						Ok(result) => result,
						Err(err) if destination_error(&err) => continue,
						Err(err) => return Err(err.into()),
					};
					let Some(start) = targets.payload_start(&responses[..n], from) else { continue };
					let payload = &responses[start..n];
					if payload.len() > limit {
						continue;
					}
					if !allowed() {
						return Ok(());
					}
					ensure!(stream.write(payload).await? == payload.len(), "short UDP write");
					(false, payload.len())
				}
			};
			net.metrics.udp(up, bytes);
			stats.datagram(up, bytes);
			deadline = Instant::now() + IDLE;
		}
	};
	tokio::select! {
		biased;
		_ = net.shutdown.stop.cancelled() => Ok(()),
		_ = upstream_closed(control) => Ok(()),
		result = relay => result,
	}
}

pub(super) async fn associate(
	mut tcp: BoxIo,
	ep: Endpoints,
	hint: SocketAddr,
	net: &Network,
) -> Result<()> {
	if !hint.ip().is_unspecified() && hint.ip().to_canonical() != ep.peer {
		return reply(&mut tcp, 2, None).await;
	}
	let Ok(_permit) = ASSOCIATIONS.try_acquire() else {
		return reply(&mut tcp, 1, None).await;
	};
	let Ok(front) = UdpSocket::bind(SocketAddr::new(ep.local, 0)).await else {
		return reply(&mut tcp, 1, None).await;
	};
	let opened = tokio::select! {
		biased;
		_ = net.shutdown.stop.cancelled() => return Ok(()),
		_ = tcp.read_u8() => return Ok(()),
		result = Exit::open(net, net.udp_exits()) => result,
	};
	let Ok((exit, upstream)) = opened else {
		return reply(&mut tcp, 1, None).await;
	};
	let _association = net.metrics.associate();
	reply(&mut tcp, 0, Some(front.local_addr()?)).await?;
	tokio::select! {
		biased;
		_ = net.shutdown.stop.cancelled() => Ok(()),
		_ = tcp.read_u8() => Ok(()),
		_ = upstream_closed(upstream) => Ok(()),
		result = relay(front, ep.peer, hint.port(), exit, net) => result,
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::config::Upstream;
	use ipstack::{IpStack, IpStackConfig, IpStackStream};
	use tokio::{io::DuplexStream, net::TcpListener};

	const MTU: u16 = 1280;
	const WAIT: Duration = Duration::from_secs(3);

	fn tun_packet(dst: SocketAddr) -> Result<Vec<u8>> {
		use etherparse::PacketBuilder;
		let mut packet = vec![];
		match dst.ip() {
			IpAddr::V4(dst) => PacketBuilder::ipv4([192, 0, 2, 1], dst.octets(), 64),
			IpAddr::V6(dst) => PacketBuilder::ipv6(Ipv6Addr::LOCALHOST.octets(), dst.octets(), 64),
		}
		.udp(51515, dst.port())
		.write(&mut packet, b"ping")?;
		Ok(packet)
	}

	async fn tun_flow(dst: SocketAddr) -> Result<(IpStack, DuplexStream, crate::tun::Datagram)> {
		let (mut client, device) = tokio::io::duplex(4096);
		let mut config = IpStackConfig::default();
		config.mtu(MTU)?;
		let mut stack = IpStack::new(config, device);
		client.write_all(&tun_packet(dst)?).await?;
		let IpStackStream::Udp(stream) = timeout(WAIT, stack.accept()).await?? else {
			bail!("expected a UDP stream");
		};
		Ok((stack, client, crate::tun::Datagram::for_test(stream)))
	}

	fn config(addr: SocketAddr) -> Proxy {
		Proxy {
			address: addr.to_string(),
			https_relay: None,
			turn_relay: None,
			ca_file: None,
			auth: None,
		}
	}

	#[tokio::test]
	async fn udp_shares_tcp_backoff_only_when_another_udp_exit_exists() -> Result<()> {
		let socket = tokio::net::TcpSocket::new_v4()?;
		socket.bind("127.0.0.1:0".parse()?)?;
		let addr = socket.local_addr()?;
		let network = |backup| {
			Network::new(
				vec![Upstream::Socks5(config(addr)), backup],
				true,
				false,
				false,
				&Default::default(),
			)
		};
		let errors = |net: &Network| {
			crate::metrics::snapshot(net, None).upstreams[0]
				.traffic
				.errors
		};
		let net = network(Upstream::Direct)?;
		for _ in 0..2 {
			assert_eq!(Exit::open(&net, net.udp_exits()).await?.0.index, 1);
			assert!(net.backoff_active(0));
			assert_eq!(errors(&net), 1);
		}
		net.recover();
		let target = TcpListener::bind("127.0.0.1:0").await?;
		net.connect("127.0.0.1", target.local_addr()?.port())
			.await?;
		assert!(net.backoff_active(0));
		assert_eq!(errors(&net), 2);
		assert_eq!(Exit::open(&net, net.udp_exits()).await?.0.index, 1);
		assert_eq!(errors(&net), 2);

		let net = network(Upstream::Http(config(addr)))?;
		for expected in 1..=2 {
			assert!(Exit::open(&net, net.udp_exits()).await.is_err());
			assert_eq!(errors(&net), expected);
		}
		Ok(())
	}

	#[tokio::test]
	async fn tun_never_falls_through_to_direct() -> Result<()> {
		let proxy = TcpListener::bind("127.0.0.1:0").await?;
		let target = UdpSocket::bind("127.0.0.1:0").await?;
		let addr = proxy.local_addr()?;
		for first in [Upstream::Http(config(addr)), Upstream::Socks5(config(addr))] {
			let socks = matches!(first, Upstream::Socks5(_));
			let net = Network::new(
				vec![first, Upstream::Direct],
				true,
				false,
				false,
				&Default::default(),
			)?;
			let (_stack, _client, stream) = tun_flow(target.local_addr()?).await?;
			let refuse = async {
				if socks {
					let (mut control, _) = proxy.accept().await?;
					control.read_exact(&mut [0; 3]).await?;
					control.write_all(&[5, 255]).await?;
				}
				Ok::<_, anyhow::Error>(())
			};
			let (result, rejected) = timeout(WAIT, async {
				tokio::join!(tun(stream, &net, MTU, || true), refuse)
			})
			.await?;
			rejected?;
			assert!(result.is_err());
			assert!(!net.backoff_active(0));
			let stats = crate::metrics::snapshot(&net, None);
			assert_eq!(stats.upstreams[0].traffic.errors, u64::from(socks));
			assert_eq!(stats.upstreams[1].traffic.total, 0);
			assert_eq!(stats.udp.packets_in, 0);
			assert!(
				timeout(Duration::from_millis(50), target.recv(&mut [0; 8]))
					.await
					.is_err()
			);
			if !socks {
				assert_eq!(Exit::open(&net, net.udp_exits()).await?.0.index, 1);
			}
		}
		Ok(())
	}

	#[tokio::test]
	async fn tun_direct_rejects_spoofed_and_oversized_replies() -> Result<()> {
		let target = UdpSocket::bind("127.0.0.1:0").await?;
		let other = UdpSocket::bind("127.0.0.1:0").await?;
		let net = Network::new(
			vec![Upstream::Direct],
			true,
			false,
			false,
			&Default::default(),
		)?;
		let (_stack, mut client, stream) = tun_flow(target.local_addr()?).await?;
		let exchange = async {
			let mut buf = [0; 1280];
			let (n, from) = target.recv_from(&mut buf).await?;
			assert_eq!(&buf[..n], b"ping");
			other.send_to(b"spoof", from).await?;
			target.send_to(&[1; 1253], from).await?;
			target.send_to(&[2; 1252], from).await?;
			client.read_exact(&mut buf).await?;
			assert_eq!(&buf[28..], &[2; 1252]);
			net.shutdown.stop.cancel();
			Ok::<_, anyhow::Error>(())
		};
		timeout(WAIT, async {
			tokio::try_join!(tun(stream, &net, MTU, || true), exchange)
		})
		.await??;
		let stats = net.metrics.udp_totals();
		assert_eq!((stats.active, stats.rx, stats.tx), (0, 4, 1252));
		assert_eq!((stats.packets_in, stats.packets_out), (1, 1));
		Ok(())
	}

	#[tokio::test]
	async fn tun_route_change_blocks_requests_and_replies() -> Result<()> {
		use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
		let net = Network::new(
			vec![Upstream::Direct],
			true,
			false,
			false,
			&Default::default(),
		)?;
		for reply in [false, true] {
			let allowed = AtomicBool::new(true);
			let target = UdpSocket::bind("127.0.0.1:0").await?;
			let dst = target.local_addr()?;
			let (_stack, mut client, stream) = tun_flow(dst).await?;
			let revoke = async {
				let mut buf = [0; 8];
				let (_, from) = target.recv_from(&mut buf).await?;
				allowed.store(false, Relaxed);
				if reply {
					target.send_to(b"late", from).await?;
				} else {
					client.write_all(&tun_packet(dst)?).await?;
				}
				Ok::<_, anyhow::Error>(())
			};
			timeout(WAIT, async {
				tokio::try_join!(tun(stream, &net, MTU, || allowed.load(Relaxed)), revoke)
			})
			.await??;
		}
		let stats = net.metrics.udp_totals();
		assert_eq!(
			(stats.active, stats.packets_in, stats.packets_out),
			(0, 2, 0)
		);
		Ok(())
	}

	#[tokio::test]
	async fn tun_socks_checks_the_ipv6_destination_and_stops_with_control() -> Result<()> {
		let proxy = TcpListener::bind("127.0.0.1:0").await?;
		let direct = config(proxy.local_addr()?);
		check_socks_tun(&proxy, direct).await
	}

	#[tokio::test]
	async fn turn_socks_preserves_filters_and_propagates_control_eof() -> Result<()> {
		let proxy = TcpListener::bind("127.0.0.1:0").await?;
		let fixture = crate::turn::tests::Fixture::new("socks5", proxy.local_addr()?).await?;
		let mut server = config("127.0.0.1:1".parse()?);
		server.turn_relay = Some(serde_json::from_value(fixture.relay.clone())?);
		check_socks_tun(&proxy, server).await?;
		fixture.stop().await
	}

	async fn check_socks_tun(proxy: &TcpListener, upstream: Proxy) -> Result<()> {
		let relay = UdpSocket::bind("127.0.0.1:0").await?;
		let net = Network::new(
			vec![Upstream::Socks5(upstream), Upstream::Direct],
			true,
			false,
			false,
			&Default::default(),
		)?;
		let dst: SocketAddr = "[::1]:443".parse()?;
		let (_stack, mut client, stream) = tun_flow(dst).await?;
		let exchange = async {
			let (mut control, _) = proxy.accept().await?;
			let mut buf = [0; 1280];
			control.read_exact(&mut buf[..3]).await?;
			assert_eq!(&buf[..3], &[5, 1, 0]);
			control.write_all(&[5, 0]).await?;
			control.read_exact(&mut buf[..10]).await?;
			assert_eq!(&buf[..4], &[5, 3, 0, 1]);
			let mut bound = header(relay.local_addr()?);
			bound[0] = 5;
			control.write_all(&bound).await?;
			let (n, from) = relay.recv_from(&mut buf).await?;
			let mut packet = header(dst);
			let offset = packet.len();
			packet.extend(b"ping");
			assert_eq!(&buf[..n], packet);
			packet[offset - 1] ^= 1;
			relay.send_to(&packet, from).await?;
			packet[offset - 1] ^= 1;
			packet[offset..].copy_from_slice(b"pong");
			relay.send_to(&packet, from).await?;
			client.read_exact(&mut buf[..52]).await?;
			assert_eq!(&buf[48..52], b"pong");
			assert_eq!(net.metrics.udp_totals().active, 1);
			control.shutdown().await?;
			Ok::<_, anyhow::Error>(())
		};
		timeout(WAIT, async {
			tokio::try_join!(tun(stream, &net, MTU, || true), exchange)
		})
		.await??;
		let stats = crate::metrics::snapshot(&net, None);
		assert_eq!((stats.udp.active, stats.udp.rx, stats.udp.tx), (0, 4, 4));
		assert_eq!(stats.upstreams[0].traffic.active, 0);
		assert_eq!(stats.upstreams[1].traffic.total, 0);
		Ok(())
	}

	#[tokio::test]
	async fn turn_socks_keeps_associations_separate_and_never_bypasses_the_relay() -> Result<()> {
		let origin = TcpListener::bind("127.0.0.1:0").await?;
		let addr = TcpListener::bind("127.0.0.1:0").await?.local_addr()?;
		let config_yaml = format!(
			"socks: {{listen: '{addr}', udp: true, auth: {{username: alice, password: secret}}}}\nupstreams: [{{type: direct}}]"
		);
		let proxy = crate::engine::Engine::start(crate::engine::document(&config_yaml)?).await?;
		let fixture = crate::turn::tests::Fixture::new("socks5", addr).await?;
		let mut server = config(origin.local_addr()?);
		server.turn_relay = Some(serde_json::from_value(fixture.relay.clone())?);
		let network = |password: &str| {
			let mut server = server.clone();
			server.auth = Some(Login {
				username: "alice".into(),
				password: password.into(),
			});
			Network::new(
				vec![Upstream::Socks5(server)],
				true,
				false,
				false,
				&Default::default(),
			)
		};
		let denied = network("incorrect")?;
		assert!(
			timeout(WAIT, Exit::open(&denied, denied.udp_exits()))
				.await?
				.is_err()
		);
		assert!(!denied.backoff_active(0));
		let net = network("secret")?;
		let dst = UdpSocket::bind("127.0.0.1:0").await?;
		let (first, second) = timeout(WAIT, async {
			tokio::try_join!(
				Exit::open(&net, net.udp_exits()),
				Exit::open(&net, net.udp_exits())
			)
		})
		.await??;
		let send = async |exit: &Exit, value| -> Result<_> {
			let address = dst.local_addr()?;
			let mut request = header(address);
			let offset = request.len();
			request.extend([value; 2400]);
			exit.send(Target::Socket(address), &request, offset, &net)
				.await?;
			let mut buf = [0; 2500];
			let (size, from) = timeout(WAIT, dst.recv_from(&mut buf)).await??;
			assert_eq!(&buf[..size], &[value; 2400]);
			Ok(from)
		};
		let one = send(&first.0, 1).await?;
		let two = send(&second.0, 2).await?;
		assert_ne!(one, two);
		dst.send_to(b"second", two).await?;
		dst.send_to(b"first", one).await?;
		for (exit, body) in [
			(&first.0, b"first".as_slice()),
			(&second.0, b"second".as_slice()),
		] {
			let mut response = [0; 128];
			let (size, from) = timeout(WAIT, exit.receive(&mut response)).await??;
			assert!(from.is_none());
			let mut expected = header(dst.local_addr()?);
			expected.extend_from_slice(body);
			assert_eq!(&response[..size], expected);
		}
		drop(first);
		proxy.stop().await?;
		timeout(WAIT, upstream_closed(second.1)).await?;
		assert!(
			timeout(Duration::from_millis(50), origin.accept())
				.await
				.is_err()
		);
		fixture.stop().await
	}

	#[test]
	fn stalled_resolver_does_not_block_udp_requests_or_responses() -> Result<()> {
		let rt = tokio::runtime::Builder::new_current_thread()
			.enable_all()
			.max_blocking_threads(1)
			.build()?;
		rt.block_on(async {
			let net = Network::new(
				vec![crate::config::Upstream::Direct],
				false,
				false,
				false,
				&Default::default(),
			)?;
			let (exit, _) = Exit::open(&net, net.udp_exits()).await?;
			let front = UdpSocket::bind("127.0.0.1:0").await?;
			let addr = front.local_addr()?;
			let client = UdpSocket::bind("127.0.0.1:0").await?;
			let target = UdpSocket::bind("127.0.0.1:0").await?;

			// lookup_host использует блокирующий пул Tokio. Занимаем его единственный поток.
			let (release, wait) = std::sync::mpsc::channel::<()>();
			let (ready, start) = tokio::sync::oneshot::channel();
			let worker = tokio::task::spawn_blocking(move || {
				let _ = ready.send(());
				let _ = wait.recv_timeout(Duration::from_secs(5));
			});
			start.await?;
			let pump = tokio::spawn(async move { relay(front, addr.ip(), 0, exit, &net).await });
			let mut named = b"\0\0\0\x03\x09localhost".to_vec();
			named.extend(target.local_addr()?.port().to_be_bytes());
			named.extend(b"name");
			for _ in 0..=MAX_LOOKUPS {
				client.send_to(&named, addr).await?;
			}
			let mut packet = header(target.local_addr()?);
			packet.extend(b"data");
			client.send_to(&packet, addr).await?;
			let mut buf = [0; 64];
			let limit = Duration::from_secs(2);
			let (n, from) = timeout(limit, target.recv_from(&mut buf)).await??;
			assert_eq!(&buf[..n], b"data");
			target.send_to(&buf[..n], from).await?;
			let n = timeout(limit, client.recv(&mut buf)).await??;
			assert_eq!(&buf[..n], packet);
			pump.abort();
			let _ = pump.await;
			drop(release);
			worker.await?;
			Ok(())
		})
	}

	#[tokio::test]
	async fn socks_udp_preserves_names_except_when_forcing_local_resolution() -> Result<()> {
		let receiver = UdpSocket::bind("127.0.0.1:0").await?;
		let sender = UdpSocket::bind("127.0.0.1:0").await?;
		sender.connect(receiver.local_addr()?).await?;
		let relay = Exit {
			index: 0,
			output: Output::Socks(Socks::Socket(sender)),
		};
		let mut packet = b"\0\0\0\x03\x09localhost".to_vec();
		packet.extend(5353u16.to_be_bytes());
		packet.extend(b"payload");
		for mode in ["auto", "system"] {
			let config = noyalib::from_str(&format!("mode: {mode}"))?;
			let net = Network::new(
				vec![crate::config::Upstream::Socks5(Proxy {
					https_relay: None,
					turn_relay: None,
					ca_file: None,
					address: receiver.local_addr()?.to_string(),
					auth: None,
				})],
				false,
				false,
				false,
				&config,
			)?;
			let (target, start) = parse(&packet).unwrap();
			let sent = relay.send(target, &packet, start, &net).await?;
			let mut buf = [0; 64];
			let n = timeout(Duration::from_secs(2), receiver.recv(&mut buf)).await??;
			let (observed, offset) = parse(&buf[..n]).unwrap();
			assert!(observed == sent);
			match observed {
				Target::Socket(addr) => {
					assert_eq!(mode, "system");
					assert!(addr.ip().is_loopback());
					assert_eq!(addr.port(), 5353);
				}
				Target::Name(_, _) => {
					assert_eq!(mode, "auto");
					assert_eq!(&packet[..], &buf[..n]);
				}
			}
			assert_eq!(&buf[offset..n], b"payload");
		}
		Ok(())
	}

	#[test]
	fn only_recent_requested_udp_endpoints_are_allowed() {
		let mut targets = Targets::default();
		let address = |port| Target::Socket(SocketAddr::from(([127, 0, 0, 1], port)));
		let stale = address(1);
		targets
			.0
			.insert(stale.clone(), Instant::now() - REPLY_WINDOW);
		assert!(!targets.allows(&stale));
		for port in 2..=(MAX_TARGETS as u16 + 1) {
			targets.record(address(port));
		}
		assert_eq!(targets.0.len(), MAX_TARGETS);
		assert!(!targets.0.contains_key(&stale));
		assert!(targets.allows(&address(2)));
		assert!(!targets.allows(&address(9000)));
		assert!(!targets.allows(&Target::Socket(SocketAddr::from(([127, 0, 0, 2], 2)))));
		targets.record(Target::Name("relay.invalid".into(), 9000));
		assert!(targets.allows(&address(9000)));
		assert!(!targets.allows(&Target::Name("other.invalid".into(), 9000)));
		assert!(!targets.allows(&address(9001)));
	}
}
