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
	io::{AsyncReadExt, AsyncWriteExt},
	net::{TcpStream, UdpSocket},
	sync::Semaphore,
	time::{Instant, sleep_until, timeout},
};

use crate::{
	BoxIo,
	config::Proxy,
	net::{CONNECT_TIMEOUT, Network},
};

static ASSOCIATIONS: Semaphore = Semaphore::const_new(128);
const MAX_TARGETS: usize = 128;
const MAX_LOOKUPS: usize = 4;
const MAX_DATAGRAM: usize = 65_507;
const IDLE: Duration = Duration::from_secs(300);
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

async fn upstream(proxy: &Proxy) -> Result<(UdpSocket, TcpStream)> {
	let mut tcp = TcpStream::connect(&proxy.address).await?;
	let method = if proxy.auth.is_some() { 2 } else { 0 };
	tcp.write_all(&[5, 1, method]).await?;
	ensure!(
		tcp.read_u16().await? == 0x0500 | u16::from(method),
		"SOCKS5 method rejected"
	);
	if let Some(login) = &proxy.auth {
		tcp.write_all(&[1, login.username.len().try_into()?])
			.await?;
		tcp.write_all(login.username.as_bytes()).await?;
		tcp.write_u8(login.password.len().try_into()?).await?;
		tcp.write_all(login.password.as_bytes()).await?;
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
			let (host, _) = crate::config::authority(&proxy.address)?;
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
	Socks(UdpSocket),
}

impl Exit {
	async fn open(net: &Network) -> Result<(Self, Option<TcpStream>)> {
		for (index, proxy, stats) in net.udp_exits() {
			if let Some(proxy) = proxy {
				if let Ok(Ok((udp, tcp))) = timeout(CONNECT_TIMEOUT, upstream(proxy)).await {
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

	fn response<'a>(
		&self,
		buf: &'a mut [u8],
		n: usize,
		from: Option<SocketAddr>,
	) -> Option<(&'a [u8], usize)> {
		if let Some(addr) = from {
			if !self.allows(&Target::Socket(addr)) {
				return None;
			}
			let head = header(addr);
			if n + head.len() > MAX_DATAGRAM {
				return None;
			}
			buf.copy_within(..n, head.len());
			buf[..head.len()].copy_from_slice(&head);
			Some((&buf[..n + head.len()], head.len()))
		} else {
			let (target, start) = parse(&buf[..n])?;
			self.allows(&target).then_some((&buf[..n], start))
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
					deadline = Instant::now() + IDLE;
				}
				continue;
			}
		};
		if let Some((address, size)) = sent {
			allowed.record(address);
			net.metrics.udp(true, size);
			deadline = Instant::now() + IDLE;
		}
	}
}

async fn upstream_closed(control: Option<TcpStream>) {
	match control {
		Some(mut tcp) => {
			let _ = tcp.read_u8().await;
		}
		None => pending().await,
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
		result = Exit::open(net) => result,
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
			let (exit, _) = Exit::open(&net).await?;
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
			output: Output::Socks(sender),
		};
		let mut packet = b"\0\0\0\x03\x09localhost".to_vec();
		packet.extend(5353u16.to_be_bytes());
		packet.extend(b"payload");
		for mode in ["auto", "system"] {
			let config = noyalib::from_str(&format!("mode: {mode}"))?;
			let net = Network::new(
				vec![crate::config::Upstream::Socks5(Proxy {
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
