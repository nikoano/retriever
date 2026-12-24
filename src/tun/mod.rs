#[cfg(any(windows, target_os = "linux", target_os = "android"))]
mod device;
mod dns;
#[cfg(any(windows, target_os = "linux", target_os = "android"))]
pub use device::Device;
pub(crate) mod split;
pub use split::{AppMatch, Direct, Flow, SplitMode, SplitPlatform, SplitRules};
use split::{Path, Split};
mod vpn;
pub use vpn::{Endpoint, Vpn};
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::linux;

use crate::{
	config::{Config, Input, Upstream},
	net::Network,
	proxy, runtime,
	smart_dns::rules,
};
use anyhow::{Context, Result, ensure};
use etherparse::{IpNumber, IpSlice, UdpSlice, checksum::Sum16BitWords};
use ipnet::IpNet;
use ipstack::{IpStack, IpStackConfig, IpStackStream};
use std::{
	collections::{HashMap, HashSet},
	io,
	net::{IpAddr, Ipv4Addr, SocketAddr},
	pin::Pin,
	sync::{Arc, Mutex},
	task::{Context as TaskContext, Poll, ready},
	time::Duration,
};
use tokio::{
	io::{AsyncRead, AsyncWrite, ReadBuf, copy_bidirectional},
	task::JoinSet,
};
use tokio_util::sync::CancellationToken;

const MAX_FLOWS: usize = 512;

pub struct Options {
	pub listener: String,
	pub routes: Vec<String>,
	pub sources: Vec<IpNet>,
	pub exclude: Vec<IpNet>,
	pub mtu: u16,
}

struct Router {
	root: Arc<Network>,
	paths: Vec<Arc<Network>>,
	before_direct: Vec<Option<Arc<Network>>>,
	domains: HashMap<String, usize>,
	subnets: Vec<(IpNet, usize)>,
	dns: dns::Cache<dns::Binding>,
	split: Option<Split>,
	dns_addresses: Option<[IpAddr; 2]>,
}

impl Router {
	fn new(mut cfg: Config, options: &Options) -> Result<Self> {
		Self::build(&mut cfg, options, &[])
	}

	fn build(cfg: &mut Config, options: &Options, pins: &[(usize, SocketAddr)]) -> Result<Self> {
		ensure!(
			(1280..=9000).contains(&options.mtu),
			"TUN requires MTU 1280..9000"
		);
		ensure!(
			!options.sources.is_empty(),
			"TUN client source range required"
		);
		ensure!(!cfg.dns.system(), "TUN DNS requires auto or doh");
		for net in options.sources.iter().chain(&options.exclude) {
			ensure!(net.trunc() == *net, "host bits set in TUN subnet");
		}
		let mut chains = Vec::new();
		let mut route = |name: &str| -> Result<usize> {
			let listener = cfg
				.listeners
				.iter()
				.find(|l| l.route.name == name)
				.context("unknown TUN listener")?;
			ensure!(
				matches!(
					listener.kind,
					Input::Http(_) | Input::Socks(..) | Input::Mixed(_)
				),
				"TUN requires a SOCKS5, HTTP(S) or mixed listener"
			);
			let via = &listener.route.via;
			if let Some(i) = chains.iter().position(|v| v == via) {
				return Ok(i);
			}
			chains.push(via.clone());
			Ok(chains.len() - 1)
		};
		route(&options.listener)?;
		let mut domains = HashMap::new();
		let mut subnets = Vec::new();
		for rule in &options.routes {
			let (suffix, name) = rule
				.split_once('=')
				.context("expected domain or CIDR=listener")?;
			let index = route(name)?;
			if suffix.contains('/') {
				let net = suffix.parse::<IpNet>().context("invalid TUN subnet")?;
				ensure!(
					net.trunc() == net && !subnets.iter().any(|(n, _)| n == &net),
					"duplicate TUN subnet or host bits set"
				);
				subnets.push((net, index));
			} else {
				let domain = rules::normalize(suffix).context("invalid TUN domain")?;
				ensure!(
					domains.insert(domain, index).is_none(),
					"duplicate TUN domain"
				);
			}
		}
		subnets.sort_by_key(|(net, _)| std::cmp::Reverse(net.prefix_len()));
		let direct: Vec<_> = chains
			.iter()
			.map(|chain| {
				chain
					.iter()
					.position(|&i| matches!(cfg.upstreams[i], Upstream::Direct))
			})
			.collect();
		runtime::disable_forwards(cfg);
		let mut root = Network::configured(cfg, false)?;
		if !pins.is_empty() {
			Network::pin(&mut root, pins)?;
		}
		let before_direct = chains
			.iter()
			.zip(direct)
			.map(|(chain, index)| {
				index.map(|end| {
					root.subset(&chain[..end], root.shutdown.clone(), root.metrics.clone())
				})
			})
			.collect();
		let paths = chains
			.iter()
			.map(|chain| root.subset(chain, root.shutdown.clone(), root.metrics.clone()))
			.collect();
		Ok(Self {
			root,
			paths,
			before_direct,
			domains,
			subnets,
			dns: Default::default(),
			split: None,
			dns_addresses: None,
		})
	}

	fn has_domains(&self) -> bool {
		!self.domains.is_empty() || self.split.as_ref().is_some_and(Split::has_domains)
	}

	fn suffix(&self, mut host: &str) -> Option<usize> {
		loop {
			if let Some(&via) = self.domains.get(host) {
				return Some(via);
			}
			host = host.split_once('.')?.1;
		}
	}

	fn domain(&self, host: &str) -> usize {
		self.suffix(host).unwrap_or(0)
	}

	fn subnet(&self, ip: IpAddr) -> usize {
		self.subnets
			.iter()
			.find(|(net, _)| net.contains(&ip))
			.map_or(0, |(_, via)| *via)
	}

	fn destination(&self, host: &str, ip: IpAddr) -> usize {
		self.suffix(host).unwrap_or_else(|| self.subnet(ip))
	}

	fn binding(&self, host: &str, ip: IpAddr) -> dns::Binding {
		dns::Binding {
			route: self.destination(host, ip),
			listed: self
				.split
				.as_ref()
				.is_some_and(|s| s.domain(host) || s.subnet(ip)),
		}
	}

	fn lookup(&self, ip: IpAddr) -> Result<dns::Binding> {
		let ip = ip.to_canonical();
		Ok(self.dns.lookup(ip)?.unwrap_or_else(|| dns::Binding {
			route: self.subnet(ip),
			listed: self.split.as_ref().is_some_and(|s| s.subnet(ip)),
		}))
	}

	fn path(&self, ip: IpAddr, app: AppMatch) -> Result<Path> {
		let binding = self.lookup(ip)?;
		Ok(match &self.split {
			Some(s) => s.path(binding.listed, app, binding.route),
			None => Path::Tunnel(binding.route),
		})
	}

	async fn classify(&self, flow: Flow) -> Result<(Path, AppMatch)> {
		let ip = flow.dst.ip();
		let Some(split) = &self.split else {
			return Ok((self.path(ip, AppMatch::No)?, AppMatch::No));
		};
		let binding = self.lookup(ip)?;
		// При совпадении назначения приложение уже не влияет на решение.
		if binding.listed || !split.apps() {
			let app = if binding.listed {
				AppMatch::Unknown
			} else {
				AppMatch::No
			};
			return Ok((split.path(binding.listed, app, binding.route), app));
		}
		let app = split.owner(flow).await;
		// Пока ОС искала процесс, привязка DNS могла измениться.
		Ok((self.path(ip, app)?, app))
	}

	#[cfg(test)]
	fn select(&self, ip: IpAddr) -> Result<usize> {
		match self.path(ip, AppMatch::Unknown)? {
			Path::Tunnel(n) => Ok(n),
			Path::Direct => anyhow::bail!("direct split route"),
		}
	}

	fn net(&self, index: usize) -> &Network {
		&self.paths[index]
	}

	// connect на UDP-сокете только выбирает маршрут, не отправляя пакет.
	// Если ОС снова выбрала адрес клиента TUN, direct создал бы петлю.
	fn data_path(&self, index: usize, src: IpAddr, dst: SocketAddr) -> &Network {
		if let Some(prefix) = &self.before_direct[index] {
			let chosen = || -> io::Result<IpAddr> {
				let socket =
					std::net::UdpSocket::bind(if dst.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" })?;
				socket.connect(dst)?;
				Ok(socket.local_addr()?.ip())
			};
			if !chosen().is_ok_and(|ip| ip != src) {
				return prefix;
			}
		}
		self.net(index)
	}

	fn tunnel_dns(&self, dst: SocketAddr) -> bool {
		dst.port() == 53 && self.dns_addresses.is_none_or(|ips| ips.contains(&dst.ip()))
	}

	async fn forward(&self, stream: IpStackStream, mtu: u16, queues: UdpQueues) -> Result<()> {
		let src = stream.local_addr().ip();
		let dst = stream.peer_addr();
		let flow = Flow {
			src: stream.local_addr(),
			dst,
			udp: matches!(&stream, IpStackStream::Udp(_)),
		};
		let mut tcp = match stream {
			IpStackStream::Udp(udp) => {
				let udp = queues.track(udp);
				if self.tunnel_dns(dst) {
					return dns::udp(udp, self, mtu, flow).await;
				}
				let (path, app) = self.classify(flow).await?;
				return match path {
					Path::Direct => {
						self.split
							.as_ref()
							.context("missing split policy")?
							.udp(self, flow, udp, mtu)
							.await
					}
					Path::Tunnel(index) => {
						proxy::udp::tun(udp, self.data_path(index, src, dst), mtu, || {
							self.path(dst.ip(), app).is_ok_and(|p| p == path)
						})
						.await
					}
				};
			}
			IpStackStream::Tcp(tcp) if self.tunnel_dns(dst) => {
				let app = match &self.split {
					Some(split) => split.owner(flow).await,
					None => AppMatch::No,
				};
				return dns::tcp(tcp, self, app).await;
			}
			IpStackStream::Tcp(tcp) => tcp,
			_ => return Ok(()),
		};
		let (path, app) = self.classify(flow).await?;
		match path {
			Path::Direct => {
				self.split
					.as_ref()
					.context("missing split policy")?
					.tcp(self, flow, app, tcp)
					.await
			}
			Path::Tunnel(index) => {
				let metrics = &self.root.metrics;
				let service = crate::metrics::Service::Tunnel;
				let connection = metrics.enabled.then(|| metrics.connection(service));
				let mut upstream = self
					.data_path(index, src, dst)
					.connect(&dst.ip().to_string(), dst.port())
					.await
					.inspect_err(|_| {
						if connection.is_some() {
							metrics.fail(service);
						}
					})?;
				ensure!(
					self.path(dst.ip(), app)? == path,
					"TUN route changed during connection"
				);
				if let Some(counter) = connection {
					copy_bidirectional(&mut counter.measure(tcp), &mut upstream).await?;
				} else {
					copy_bidirectional(&mut tcp, &mut upstream).await?;
				}
				Ok(())
			}
		}
	}
}

type UdpKey = (SocketAddr, SocketAddr);

struct Slot {
	pending: usize,
	unclaimed: Option<tokio::time::Instant>,
}

#[derive(Default)]
struct Backlog {
	counts: HashMap<UdpKey, Slot>,
	total: usize,
	sweep: Option<tokio::time::Instant>,
}

impl Backlog {
	fn forget(&mut self, key: UdpKey) {
		if let Some(slot) = self.counts.remove(&key) {
			self.total -= slot.pending;
		}
	}
}

#[derive(Clone)]
struct UdpQueues {
	backlog: Arc<Mutex<Backlog>>,
	limit: usize,
}

// В ipstack входная очередь потока не ограничена. Особенно заметно при
// медленном UDP ASSOCIATE. Считаем пакеты до копирования в эту очередь,
// включая первую серию до возврата потока из accept().
impl UdpQueues {
	fn new(mtu: u16) -> Self {
		Self {
			backlog: Default::default(),
			limit: 8 * 1024 * 1024 / usize::from(mtu),
		}
	}

	fn admit(&self, key: UdpKey) -> bool {
		let mut state = self.backlog.lock().unwrap();
		let now = tokio::time::Instant::now();
		// Не держим место за пакетом, если стек не создал для него поток.
		if state.sweep.is_none_or(|next| now >= next) {
			let Backlog {
				counts,
				total,
				sweep,
			} = &mut *state;
			counts.retain(|_, slot| {
				if slot.unclaimed.is_some_and(|until| now >= until) {
					*total -= slot.pending;
					return false;
				}
				true
			});
			*sweep = Some(now + Duration::from_secs(1));
		}
		if state.total >= self.limit
			|| state.counts.len() >= 2 * MAX_FLOWS && !state.counts.contains_key(&key)
		{
			return false;
		}
		let slot = state.counts.entry(key).or_insert_with(|| Slot {
			pending: 0,
			unclaimed: Some(now + Duration::from_secs(2)),
		});
		if slot.pending >= 128 {
			return false;
		}
		slot.pending += 1;
		state.total += 1;
		true
	}

	fn track(self, stream: ipstack::IpStackUdpStream) -> Datagram {
		let key = (stream.local_addr(), stream.peer_addr());
		let mut state = self.backlog.lock().unwrap();
		state
			.counts
			.entry(key)
			.or_insert(Slot {
				pending: 0,
				unclaimed: None,
			})
			.unclaimed = None;
		drop(state);
		Datagram {
			stream,
			key,
			queues: self,
		}
	}
}

pub(crate) struct Datagram {
	stream: ipstack::IpStackUdpStream,
	key: UdpKey,
	queues: UdpQueues,
}

impl Datagram {
	pub(crate) fn peer_addr(&self) -> SocketAddr {
		self.key.1
	}

	pub(crate) async fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
		use tokio::io::AsyncReadExt;
		let n = self.stream.read(data).await?;
		let mut state = self.queues.backlog.lock().unwrap();
		if let Some(slot) = state.counts.get_mut(&self.key)
			&& slot.pending > 0
		{
			slot.pending -= 1;
			state.total -= 1;
		}
		Ok(n)
	}

	pub(crate) async fn write(&mut self, data: &[u8]) -> io::Result<usize> {
		use tokio::io::AsyncWriteExt;
		self.stream.write(data).await
	}

	#[cfg(test)]
	pub(crate) fn for_test(stream: ipstack::IpStackUdpStream) -> Self {
		UdpQueues::new(1500).track(stream)
	}
}

impl Drop for Datagram {
	fn drop(&mut self) {
		self.queues.backlog.lock().unwrap().forget(self.key);
	}
}

// Проверяем пакет до выделения TCP-сессии и отправки SYN-ACK.
#[derive(Clone)]
struct Filter {
	sources: Vec<IpNet>,
	exclude: Vec<IpNet>,
	endpoints: HashSet<SocketAddr>,
	turn: HashSet<(SocketAddr, IpNumber)>,
	socks: HashSet<IpAddr>,
	wildcards: Vec<SocketAddr>,
}

impl Filter {
	async fn new(
		cfg: &Config,
		options: &Options,
		mut pins: Option<&mut Vec<(usize, SocketAddr)>>,
	) -> Result<Self> {
		let mut endpoints: HashSet<_> = cfg.dns.targets()?.into_iter().collect();
		let mut wildcards = vec![];
		for addr in cfg.local_listeners() {
			if addr.ip().is_unspecified() {
				wildcards.push(addr);
			} else {
				endpoints.insert(addr);
			}
		}
		let mut protect = Vec::new();
		let mut turn = HashSet::new();
		let mut meetings = Vec::new();
		for (i, upstream) in cfg.upstreams.iter().enumerate() {
			if let Some(relay) = upstream.turn()
				&& relay.provider.is_some()
			{
				relay.available()?;
				meetings.push((i, relay));
			} else if let Some((host, port)) = upstream.first_hop()? {
				let socks = upstream.turn().is_none() && upstream.udp();
				protect.push((i, host, port, socks));
			}
		}
		if pins.is_none()
			&& let Some(agent) = &cfg.management.agent
		{
			let url = agent.endpoint()?;
			protect.push((
				cfg.upstreams.len(),
				url.host_str()
					.context("missing Hub address")?
					.trim_matches(['[', ']'])
					.to_owned(),
				url.port().unwrap_or(443),
				false,
			));
		}
		let mut socks = HashSet::new();
		let resolve = async {
			// До включения фильтров выбираем адрес одного разрешённого сеанса.
			// В туннеле его замена требует новой подготовки маршрутов.
			for (i, relay) in meetings {
				let addr = relay.pin_meeting().await?;
				ensure!(
					addr.port() != 53
						&& !options.sources.iter().any(|net| net.contains(&addr.ip())),
					"invalid meeting TURN endpoint"
				);
				protect.push((i, addr.ip().to_string(), addr.port(), false));
			}
			protect.sort_by_key(|(index, ..)| *index);
			for (i, host, port, relay) in protect {
				let addrs = tokio::net::lookup_host((host.as_str(), port))
					.await
					.context("resolving TUN service address")?;
				let mut found = false;
				for addr in addrs {
					let ip = addr.ip().to_canonical();
					let addr = SocketAddr::new(ip, port);
					if let Some(list) = pins.as_mut() {
						if ip.is_unspecified() || ip.is_multicast() || ip == Ipv4Addr::BROADCAST {
							continue;
						}
						if found {
							break;
						}
						list.push((i, addr));
					}
					if let Some(hop) = cfg.upstreams.get(i).and_then(Upstream::turn) {
						let proto = if hop.tun_transport()? == crate::turn::Transport::Udp {
							IpNumber::UDP
						} else {
							IpNumber::TCP
						};
						turn.insert((addr, proto));
					} else {
						endpoints.insert(addr);
					}
					// ASSOCIATE может назначить произвольный порт на том же IP.
					if relay {
						socks.insert(ip);
					}
					found = true;
				}
				ensure!(found, "TUN service address not resolved");
			}
			Ok::<_, anyhow::Error>(())
		};
		tokio::time::timeout(crate::net::CONNECT_TIMEOUT, resolve)
			.await
			.context("TUN service resolution timed out")??;
		Ok(Self {
			sources: options.sources.clone(),
			exclude: options.exclude.clone(),
			endpoints,
			turn,
			socks,
			wildcards,
		})
	}

	fn accepts(&self, bytes: &[u8], queues: &UdpQueues) -> bool {
		let Ok(ip) = IpSlice::from_slice(bytes) else {
			return false;
		};
		let (src, dst) = (ip.source_addr(), ip.destination_addr());
		if ip.is_fragmenting_payload()
			|| [src, dst].iter().any(|a| {
				a.is_multicast()
					|| a.is_unspecified()
					|| *a == Ipv4Addr::BROADCAST
					|| a.to_canonical() != *a
			})
			|| src == dst
			|| !self.sources.iter().any(|n| n.contains(&src))
			|| self.exclude.iter().any(|n| n.contains(&dst))
		{
			return false;
		}
		let data = ip.payload().payload;
		let mut udp_source = None;
		let port = match ip.payload_ip_number() {
			IpNumber::TCP => {
				let Ok(tcp) = etherparse::TcpSlice::from_slice(data) else {
					return false;
				};
				tcp.destination_port()
			}
			IpNumber::UDP => {
				if self.socks.contains(&dst) {
					return false;
				}
				// ipstack отбрасывает такие пакеты до read, поэтому место в очереди не вернётся.
				if let IpSlice::Ipv4(v4) = &ip
					&& Sum16BitWords::new()
						.add_slice(v4.header().slice())
						.ones_complement()
						!= 0
				{
					return false;
				}
				let Ok(udp) = UdpSlice::from_slice(data) else {
					return false;
				};
				let h = udp.to_header();
				if usize::from(h.length) != data.len() {
					return false;
				}
				let valid = match (src, dst) {
					(IpAddr::V4(a), IpAddr::V4(b)) => {
						h.checksum == 0
							|| h.calc_checksum_ipv4_raw(a.octets(), b.octets(), udp.payload())
								== Ok(h.checksum)
					}
					(IpAddr::V6(a), IpAddr::V6(b)) => {
						h.calc_checksum_ipv6_raw(a.octets(), b.octets(), udp.payload())
							== Ok(h.checksum)
					}
					_ => false,
				};
				if !valid {
					return false;
				}
				udp_source = Some(SocketAddr::new(src, h.source_port));
				h.destination_port
			}
			_ => return false,
		};
		let addr = SocketAddr::new(dst, port);
		port != 0
			&& !self.endpoints.contains(&addr)
			&& !self.turn.contains(&(addr, ip.payload_ip_number()))
			&& !self.wildcards.iter().any(|addr| {
				addr.port() == port && crate::net::points_to_listener(*addr, &[dst]).unwrap_or(true)
			})
			&& udp_source.is_none_or(|src| queues.admit((src, SocketAddr::new(dst, port))))
	}
}

struct Filtered<D> {
	queues: UdpQueues,
	device: D,
	filter: Filter,
	_closed: tokio_util::sync::DropGuard,
}
impl<D: AsyncRead + Unpin> AsyncRead for Filtered<D> {
	fn poll_read(
		mut self: Pin<&mut Self>,
		cx: &mut TaskContext<'_>,
		buf: &mut ReadBuf<'_>,
	) -> Poll<io::Result<()>> {
		let start = buf.filled().len();
		loop {
			let budget = ready!(tokio::task::coop::poll_proceed(cx));
			ready!(Pin::new(&mut self.device).poll_read(cx, buf))?;
			budget.made_progress();
			let data = &buf.filled()[start..];
			if data.is_empty() || self.filter.accepts(data, &self.queues) {
				return Poll::Ready(Ok(()));
			}
			buf.set_filled(start);
		}
	}
}
impl<D: AsyncWrite + Unpin> AsyncWrite for Filtered<D> {
	fn poll_write(
		mut self: Pin<&mut Self>,
		cx: &mut TaskContext<'_>,
		data: &[u8],
	) -> Poll<io::Result<usize>> {
		let n = ready!(Pin::new(&mut self.device).poll_write(cx, data))?;
		if n != data.len() {
			return Poll::Ready(Err(io::ErrorKind::WriteZero.into()));
		}
		Poll::Ready(Ok(n))
	}
	fn poll_flush(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
		Pin::new(&mut self.device).poll_flush(cx)
	}
	fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
		Pin::new(&mut self.device).poll_shutdown(cx)
	}
}

/// Устройство принимает и возвращает по одному IP-пакету без заголовка TUN PI.
/// Платформа должна исключить из захвата соединения самого Retriever.
pub async fn run<D>(cfg: Config, options: Options, device: D, stop: CancellationToken) -> Result<()>
where
	D: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
	let filter = tokio::select! {
		_ = stop.cancelled()=>return Ok(()),
		filter=Filter::new(&cfg,&options,None)=>filter?,
	};
	let router = Arc::new(Router::new(cfg, &options)?);
	let _shutdown = router.root.shutdown.stop.clone().drop_guard();
	router.root.start();
	let result = serve(router.clone(), filter, options.mtu, device, stop).await;
	router.root.retire(None, true);
	router.root.drain().await;
	result
}

async fn serve<D>(
	router: Arc<Router>,
	filter: Filter,
	mtu: u16,
	device: D,
	stop: CancellationToken,
) -> Result<()>
where
	D: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
	let mut stack_cfg = IpStackConfig::default();
	stack_cfg.mtu(mtu)?.udp_timeout(Duration::from_secs(60));
	let closed = CancellationToken::new();
	let queues = UdpQueues::new(mtu);
	let mut stack = IpStack::new(
		stack_cfg,
		Filtered {
			queues: queues.clone(),
			device,
			filter,
			_closed: closed.clone().drop_guard(),
		},
	);
	let mut flows = JoinSet::new();
	let result = loop {
		tokio::select! {
			biased;
			_ = stop.cancelled()=> break Ok(()),
			Some(task)=flows.join_next()=>if let Err(err)=task {break Err(err.into());},
			result=stack.accept()=> {
				let Ok(stream)=result else {break Err(anyhow::anyhow!("TUN device stopped"));};
				if flows.len()>=MAX_FLOWS {
					if let IpStackStream::Udp(stream) = stream {
						queues.backlog.lock().unwrap().forget((stream.local_addr(), stream.peer_addr()));
					}
					continue;
				}
				let router=router.clone();
				let queues=queues.clone();
				flows.spawn(async move {
					if let Err(error)=router.forward(stream,mtu,queues).await {
						tracing::debug!(%error,"TUN flow closed");
					}
				});
			}
		}
	};
	// Потоки при закрытии уведомляют стек. Сам стек освобождает устройство
	// асинхронно, и следующий запуск должен дождаться этого освобождения.
	flows.shutdown().await;
	tokio::task::yield_now().await;
	drop(stack);
	closed.cancelled().await;
	result
}

#[cfg(test)]
mod tests {
	use super::*;

	const DOC: &str = "
upstreams:
 - {name: local, type: direct}
 - {name: web, type: http, address: '127.0.0.1:18080'}
listeners:
 - {name: apps, type: mixed, listen: '127.0.0.1:7890', via: [web,local]}
 - {name: relay, type: http, listen: '127.0.0.1:7891', via: [web]}
 - {name: local, type: socks5, listen: '127.0.0.1:7892', via: [local]}
 - {name: alt, type: socks5, listen: '127.0.0.1:7893', via: [web]}";

	#[tokio::test(start_paused = true)]
	async fn udp_admission_accounts_for_first_packets_and_frees_abandoned_slots() -> Result<()> {
		let mut queues = UdpQueues::new(1500);
		queues.limit = 3;
		let first = ("10.77.0.2:40000".parse()?, "192.0.2.1:123".parse()?);
		let other = ("10.77.0.2:40001".parse()?, first.1);
		assert!(queues.admit(first));
		assert!(queues.admit(other));
		assert!(queues.admit(first));
		assert!(!queues.admit(other));
		queues.backlog.lock().unwrap().forget(first);
		assert!(queues.admit(other));
		tokio::time::advance(Duration::from_secs(3)).await;
		assert!(queues.admit(first));
		assert_eq!(queues.backlog.lock().unwrap().total, 1);
		Ok(())
	}

	fn options() -> Options {
		Options {
			listener: "apps".into(),
			sources: vec!["10.77.0.2/32".parse().unwrap()],
			exclude: vec![],
			routes: [
				"Example.org.=relay",
				"media.example.org=local",
				"198.51.0.0/16=local",
				"198.51.100.0/24=alt",
				"2001:db8::/32=local",
			]
			.into_iter()
			.map(String::from)
			.collect(),
			mtu: 1500,
		}
	}

	fn parse(yaml: &str) -> Result<Config> {
		crate::config::parse(&noyalib::from_str(yaml)?)
	}

	#[test]
	fn longest_match_and_equivalent_chains() -> Result<()> {
		let router = Router::new(parse(DOC)?, &options())?;
		let local = router.domain("cdn.media.example.org");
		let relay = router.domain("api.example.org");
		assert_ne!(local, relay);
		assert_ne!(local, 0);
		assert_ne!(relay, 0);
		assert_eq!(router.domain("otherexample.org"), 0);
		let ip = "198.51.100.8".parse()?;
		assert_eq!(router.select(ip)?, relay);
		assert_eq!(router.select("198.51.101.8".parse()?)?, local);
		assert_eq!(router.select("2001:db8::8".parse()?)?, local);
		assert_eq!(router.select("192.0.2.1".parse()?)?, 0);
		assert_eq!(router.destination("media.example.org", ip), local);
		assert_eq!(router.destination("example.net", ip), relay);
		assert_eq!(router.paths.len(), 3);
		Ok(())
	}

	#[test]
	fn invalid_options_are_rejected() -> Result<()> {
		for bad in [
			"198.51.100.0/24=relay",
			"198.51.20.1/24=local",
			"example.org=local",
			"example.net=missing",
			"example.org",
			"=missing",
			"not a domain=local",
		] {
			let mut opts = options();
			opts.routes.push(bad.into());
			assert!(Router::new(parse(DOC)?, &opts).is_err(), "{bad}");
		}
		let mut opts = options();
		let cfg = parse(&format!("{DOC}\ndns: {{mode: system}}"))?;
		assert!(Router::new(cfg, &opts).is_err());
		opts.mtu = 1279;
		assert!(Router::new(parse(DOC)?, &opts).is_err());
		opts.mtu = 1500;
		opts.sources.clear();
		assert!(Router::new(parse(DOC)?, &opts).is_err());
		Ok(())
	}

	#[test]
	fn recursive_direct_route_cannot_remove_the_primary_proxy() -> Result<()> {
		let router = Router::new(parse(DOC)?, &options())?;
		let dst: SocketAddr = "127.0.0.1:8443".parse()?;
		let result = router.data_path(0, dst.ip(), dst);
		assert_eq!(
			result
				.upstream_stats()
				.map(|(name, _, _)| name)
				.collect::<Vec<_>>(),
			["http"]
		);
		let local = router.domain("media.example.org");
		assert_eq!(
			router
				.data_path(local, dst.ip(), dst)
				.upstream_stats()
				.count(),
			0
		);
		Ok(())
	}
}
