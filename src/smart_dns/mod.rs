mod access;
pub(crate) mod geo;
mod mobileconfig;
mod plain;
pub(crate) mod rules;
pub(crate) mod wire;

use crate::{
	BoxIo,
	config::{self, Mirror, Tls},
	mirror::Gateway,
	net::{self, Network},
	proxy::{self, Accept},
};
use access::Access;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
	io::Cursor,
	net::{IpAddr, Ipv6Addr, SocketAddr},
	sync::Arc,
	time::Duration,
};
use tokio::{
	io::{AsyncReadExt, copy_bidirectional, join},
	net::{TcpListener, TcpStream},
	sync::{OwnedSemaphorePermit, Semaphore},
	task::JoinSet,
	time::timeout,
};
use tokio_rustls::rustls::server::Acceptor;
use url::Url;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Deserialize, Hash)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Config {
	#[serde(default)]
	pub(crate) domain: String,
	pub public_ip: Option<IpAddr>,
	pub(crate) public_ipv6: Option<Ipv6Addr>,
	#[serde(default)]
	pub tls: Tls,
	dot: Option<Endpoint>,
	doh: Option<Endpoint>,
	plain: Option<plain::Config>,
	#[serde(default)]
	access: Access,
	#[serde(default)]
	sni: Sni,
	pub(crate) rules: Option<rules::Config>,
}

#[derive(Deserialize, Hash)]
#[serde(default, deny_unknown_fields)]
struct Endpoint {
	enabled: bool,
	listen: Option<SocketAddr>,
}

impl Default for Endpoint {
	fn default() -> Self {
		Self {
			enabled: true,
			listen: None,
		}
	}
}

#[derive(Deserialize, Hash)]
#[serde(default, deny_unknown_fields)]
struct Sni {
	listen: SocketAddr,
	access: Access,
}

impl Default for Sni {
	fn default() -> Self {
		Self {
			listen: ([0, 0, 0, 0], 443).into(),
			access: Access::default(),
		}
	}
}

fn mirror_name(mirror: &Mirror) -> Result<String> {
	let url = Url::parse(&mirror.public_url)?;
	ensure!(
		url.scheme() == "https" && !matches!(mirror.tls, Tls::Off),
		"a mirror sharing the SNI port requires TLS"
	);
	url.host_str()
		.and_then(rules::normalize)
		.context("a mirror sharing the SNI port requires a DNS name")
}

impl Config {
	pub fn prepare(&mut self) -> Result<()> {
		if !self.domain.is_empty() || self.dot_addr().is_some() || self.doh_addr().is_some() {
			self.domain =
				rules::normalize(&self.domain).context("invalid or missing smartDns.domain")?;
		}
		if let Tls::Auto { domain, .. } = &mut self.tls {
			if domain.is_empty() {
				domain.clone_from(&self.domain);
			}
			ensure!(
				domain == &self.domain,
				"ACME domain must match smartDns.domain"
			);
		}
		Ok(())
	}

	pub(crate) fn plain_addr(&self) -> Option<SocketAddr> {
		self.plain.as_ref().filter(|p| p.enabled).map(|p| p.listen)
	}

	fn encrypted_addr(
		&self,
		endpoint: Option<&Endpoint>,
		default: SocketAddr,
	) -> Option<SocketAddr> {
		if let Some(endpoint) = endpoint {
			return endpoint
				.enabled
				.then_some(endpoint.listen.unwrap_or(default));
		}
		// В конфигурации с одним plain нет неявных слушателей на 443 и 853.
		(self.plain_addr().is_none() || !matches!(self.tls, Tls::Off)).then_some(default)
	}

	fn dot_addr(&self) -> Option<SocketAddr> {
		self.encrypted_addr(
			self.dot.as_ref(),
			SocketAddr::new(self.sni.listen.ip(), 853),
		)
	}

	fn doh_addr(&self) -> Option<SocketAddr> {
		self.encrypted_addr(self.doh.as_ref(), self.sni.listen)
	}

	fn shared_addr(&self) -> Option<SocketAddr> {
		if self.rules.is_some() || matches!(self.tls, Tls::Auto { .. }) {
			Some(self.sni.listen)
		} else {
			self.doh_addr()
		}
	}

	pub fn listeners(&self) -> Vec<SocketAddr> {
		let shared = self.shared_addr();
		let mut result = Vec::new();
		result.extend(shared);
		result.extend(self.dot_addr());
		result.extend(self.doh_addr().filter(|addr| Some(*addr) != shared));
		result.extend(self.plain_addr());
		result
	}

	pub(crate) fn labels(&self) -> Vec<&'static str> {
		let mut labels = Vec::new();
		if self.dot_addr().is_some() {
			labels.push("dot");
		}
		if self.plain_addr().is_some() {
			labels.push("dns");
		}
		if self
			.doh_addr()
			.is_some_and(|a| Some(a) != self.shared_addr())
		{
			labels.push("doh");
		}
		if let Some(a) = self.shared_addr() {
			labels.push(if self.rules.is_some() {
				"sni"
			} else if Some(a) == self.doh_addr() {
				"doh"
			} else {
				"acme"
			});
		}
		labels
	}
	pub(crate) fn summary(&self) -> String {
		let mut lines = Vec::new();
		for (name, addr) in [
			("DNS UDP+TCP", self.plain_addr()),
			("DoT", self.dot_addr()),
			("DoH", self.doh_addr()),
			("SNI", self.rules.as_ref().map(|_| self.sni.listen)),
		] {
			if let Some(addr) = addr {
				lines.push(format!("{name} · {addr}"));
			}
		}
		if self.rules.is_none()
			&& matches!(self.tls, Tls::Auto { .. })
			&& self.doh_addr() != Some(self.sni.listen)
		{
			lines.push(format!("ACME · {}", self.sni.listen));
		}
		lines.join("\n")
	}

	pub fn shares(&self, mirror: &Mirror) -> bool {
		Some(mirror.listen) == self.shared_addr()
	}

	pub fn validate(&self, config: &config::Config) -> Result<()> {
		let encrypted = self.dot_addr().is_some() || self.doh_addr().is_some();
		ensure!(
			encrypted || self.plain_addr().is_some(),
			"enable DoT, DoH or plain DNS in smartDns"
		);
		ensure!(
			!encrypted || !matches!(self.tls, Tls::Off),
			"DoT and DoH require TLS"
		);
		ensure!(
			encrypted || matches!(self.tls, Tls::Off),
			"smartDns.tls requires DoT or DoH"
		);
		if let Some(p) = self.plain.as_ref().filter(|p| p.enabled) {
			p.validate(&self.access)?;
		}
		ensure!(
			self.rules.is_none() || self.public_ip.is_some(),
			"smartDns.rules requires smartDns.publicIp"
		);
		ensure!(
			self.public_ipv6.is_none() || self.public_ip.is_some_and(|ip| ip.is_ipv4()),
			"publicIpv6 requires an IPv4 publicIp"
		);
		for ip in self
			.public_ip
			.into_iter()
			.chain(self.public_ipv6.map(IpAddr::V6))
		{
			ensure!(
				!ip.is_unspecified()
					&& !ip.is_multicast()
					&& ip == ip.to_canonical()
					&& ip != IpAddr::V4(std::net::Ipv4Addr::BROADCAST),
				"invalid SmartDNS return address"
			);
		}
		let addrs = self.listeners();
		for (i, addr) in addrs.iter().enumerate() {
			ensure!(
				!addrs[..i].contains(addr),
				"duplicate SmartDNS listener {addr}"
			);
		}
		if let Some(m) = &config.mirror
			&& self.shares(m)
		{
			ensure!(
				mirror_name(m)? != self.domain && !m.hostnames().any(|h| h == self.domain),
				"mirror and SmartDNS require separate hostnames on a shared port"
			);
		}
		if let Some(rules) = &self.rules {
			rules.validate()?;
			if rules.proxy_default() && !self.sni.access.restricted() {
				tracing::warn!(
					"SNI proxy is the default route without a restricted smartDns.sni.access.allow list"
				);
			}
		}
		Ok(())
	}
}

#[derive(Clone)]
struct Service {
	forward_slots: Arc<Semaphore>,
	net: Arc<Network>,
	pub rules: Option<Arc<rules::Rules>>,
	domain: String,
	pub public_ip: Option<IpAddr>,
	public_ipv6: Option<Ipv6Addr>,
	system: bool,
	plain: Option<SocketAddr>,
}

#[derive(Clone)]
struct SharedMirror {
	net: Arc<Network>,
	names: Vec<String>,
	accept: Accept,
	app: Arc<proxy::App>,
}

#[derive(Clone)]
struct Endpoints {
	service: Arc<Service>,
	dns_access: Access,
	plain_access: Access,
	sni_access: Access,
	acme: bool,
	dot: Accept,
	doh: Accept,
	mirror: Option<SharedMirror>,
}

#[derive(Clone, Copy)]
enum Kind {
	Plain,
	Dot,
	Doh,
	Sni { doh: bool },
}

pub async fn start(
	cfg: Config,
	mirror: Option<(Gateway, Accept, Arc<Network>)>,
	net: Arc<Network>,
	system: bool,
	name: &str,
	jobs: &mut JoinSet<Result<()>>,
) -> Result<Option<Arc<rules::Rules>>> {
	let dot = cfg.dot_addr();
	let doh = cfg.doh_addr();
	let plain = cfg.plain_addr();
	let shared = cfg.shared_addr();
	let mirror = match mirror {
		Some((gateway, accept, route)) => Some(SharedMirror {
			net: route,
			names: std::iter::once(mirror_name(&gateway.cfg)?)
				.chain(gateway.cfg.hostnames().map(str::to_owned))
				.collect(),
			accept,
			app: Arc::new(proxy::App::Mirror(gateway)),
		}),
		None => None,
	};
	let accept = Accept::new(&cfg.tls)?;
	let rules = match cfg.rules {
		Some(cfg) => Some(rules::Rules::load(cfg, net.clone()).await?),
		None => None,
	};
	let service = Arc::new(Service {
		forward_slots: Arc::new(Semaphore::new(128)),
		rules: rules.clone(),
		net,
		domain: cfg.domain,
		public_ip: cfg.public_ip,
		public_ipv6: cfg.public_ipv6,
		system,
		plain,
	});
	let endpoints = Endpoints {
		service,
		dns_access: cfg.access,
		sni_access: cfg.sni.access,
		plain_access: cfg.plain.unwrap_or_default().access,
		acme: matches!(cfg.tls, Tls::Auto { .. }),
		dot: accept.clone().with_alpn(&[b"dot"]),
		doh: accept.with_alpn(&[b"h2", b"http/1.1"]),
		mirror,
	};
	let at = |addr, kind: &str| {
		let mut e = endpoints.clone();
		let service = Arc::make_mut(&mut e.service);
		service.net = service.net.observed(&format!("{name}:{kind}"), kind, addr);
		Arc::new(e)
	};
	if let Some(addr) = plain {
		let e = at(addr, "dns");
		jobs.spawn(plain::udp(addr, e.clone()));
		jobs.spawn(listener(addr, Kind::Plain, e));
	}
	if let Some(addr) = dot {
		jobs.spawn(listener(addr, Kind::Dot, at(addr, "dot")));
	}
	if let Some(addr) = doh.filter(|addr| Some(*addr) != shared) {
		jobs.spawn(listener(addr, Kind::Doh, at(addr, "doh")));
	}
	if let Some(addr) = shared {
		let kind = if rules.is_none() && endpoints.mirror.is_none() && !endpoints.acme {
			Kind::Doh
		} else {
			Kind::Sni {
				doh: doh == Some(addr),
			}
		};
		let label = if rules.is_some() {
			"sni"
		} else if doh == Some(addr) {
			"doh"
		} else {
			"acme"
		};
		jobs.spawn(listener(addr, kind, at(addr, label)));
	}
	Ok(rules)
}

async fn listener(addr: SocketAddr, kind: Kind, endpoints: Arc<Endpoints>) -> Result<()> {
	let socket = TcpListener::bind(addr)
		.await
		.with_context(|| format!("bind SmartDNS {addr}"))?;
	let permits = Arc::new(Semaphore::new(1024));
	let shutdown = &endpoints.service.net.shutdown;
	shutdown.ready().await;
	tracing::info!("SmartDNS listening on {addr}");
	loop {
		let (socket, permit) = tokio::select! {
			biased;
			_ = shutdown.stop.cancelled()=>return Ok(()),
			result = async {
				let permit = permits.clone().acquire_owned().await?;
				let (socket,_)=net::accept_tcp(&socket).await?;
				Ok::<_,anyhow::Error>((socket,Arc::new(permit)))
			} => result?,
		};
		let endpoints = endpoints.clone();
		shutdown.spawn(async move {
			if endpoints.serve(socket, kind, permit).await.is_err() {
				tracing::debug!("SmartDNS connection closed");
			}
		});
	}
}

// Rustls разбирает ClientHello, включая фрагментированные записи. Сайту отправляем
// все прочитанные байты, в том числе данные, полученные вместе с ClientHello.
async fn peek_sni(mut socket: TcpStream) -> Result<(String, BoxIo)> {
	let mut parser = Acceptor::default();
	let mut prefix = Vec::new();
	let mut buf = [0; 4096];
	loop {
		let n = socket.read(&mut buf).await?;
		ensure!(
			n > 0 && prefix.len() + n <= 65536,
			"missing or oversized TLS ClientHello"
		);
		prefix.extend_from_slice(&buf[..n]);
		let mut input = &buf[..n];
		while !input.is_empty() {
			ensure!(parser.read_tls(&mut input)? > 0, "invalid TLS record");
			if let Some(hello) = parser.accept().map_err(|(err, _)| err)? {
				let host = hello
					.client_hello()
					.server_name()
					.and_then(rules::normalize)
					.context("invalid or absent SNI")?;
				let (rx, tx) = socket.into_split();
				return Ok((host, Box::new(join(Cursor::new(prefix).chain(rx), tx))));
			}
		}
	}
}

impl Endpoints {
	fn allow_plain(&self, ip: IpAddr) -> bool {
		self.dns_access.permits(ip) && self.plain_access.permits(ip)
	}

	async fn serve(
		&self,
		socket: TcpStream,
		kind: Kind,
		permit: Arc<OwnedSemaphorePermit>,
	) -> Result<()> {
		let service = &self.service;
		let peer = socket.peer_addr()?.ip();
		match kind {
			Kind::Plain => {
				ensure!(self.allow_plain(peer), "plain DNS access denied");
				wire::tcp(Box::new(socket), service.clone()).await?;
			}
			Kind::Dot => {
				ensure!(self.dns_access.permits(peer), "DoT access denied");
				if let Some(io) =
					timeout(HANDSHAKE_TIMEOUT, self.dot.clone().accept(socket)).await??
				{
					wire::dot(io, service.clone()).await?;
				}
			}
			Kind::Doh => {
				ensure!(self.dns_access.permits(peer), "DoH access denied");
				if let Some(io) =
					timeout(HANDSHAKE_TIMEOUT, self.doh.clone().accept(socket)).await??
				{
					wire::doh(io, service.clone()).await?;
				}
			}
			Kind::Sni { doh } => {
				let local = socket.local_addr()?.ip().to_canonical();
				let (host, mut io) = timeout(HANDSHAKE_TIMEOUT, peek_sni(socket)).await??;
				if host == service.domain {
					// ACME TLS-ALPN-01 должен проходить и при ограниченном доступе к DoH.
					let allowed = doh && self.dns_access.permits(peer);
					ensure!(allowed || self.acme, "DoH access denied");
					if let Some(stream) =
						timeout(HANDSHAKE_TIMEOUT, self.doh.clone().accept(io)).await??
						&& allowed
					{
						wire::doh(stream, service.clone()).await?;
					}
				} else if let Some(m) = &self.mirror
					&& m.names.contains(&host)
				{
					proxy::shared_mirror(
						io,
						m.accept.clone(),
						HANDSHAKE_TIMEOUT,
						m.app.clone(),
						m.net.clone(),
						permit,
					)
					.await?;
				} else {
					let rules = service.rules.as_deref().context("SNI proxy is disabled")?;
					ensure!(self.sni_access.permits(peer), "SNI access denied");
					let mut forbidden = vec![local];
					forbidden.extend(service.public_ip);
					forbidden.extend(service.public_ipv6.map(IpAddr::V6));
					let mut upstream = service.net.smart_socket(&host, &forbidden, rules).await?;
					if service.net.metrics.enabled {
						io = Box::new(
							service
								.net
								.metrics
								.measure(io, crate::metrics::Service::Sni),
						);
					}
					copy_bidirectional(&mut io, &mut upstream)
						.await
						.inspect_err(|_| {
							if service.net.metrics.enabled {
								service.net.metrics.fail(crate::metrics::Service::Sni);
							}
						})?;
				}
			}
		}
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use tokio::io::AsyncWriteExt;
	use tokio_rustls::rustls::{ClientConfig, ClientConnection, RootCertStore};

	#[tokio::test]
	async fn fragmented_client_hello_replays_the_complete_stream() -> Result<()> {
		let mut config = ClientConfig::builder_with_provider(crate::provider())
			.with_safe_default_protocol_versions()?
			.with_root_certificates(RootCertStore::empty())
			.with_no_client_auth();
		config.max_fragment_size = Some(96);
		let mut client = ClientConnection::new(Arc::new(config), "www.example.org".try_into()?)?;
		let mut bytes = Vec::new();
		while client.wants_write() {
			client.write_tls(&mut bytes)?;
		}
		ensure!(
			usize::from(u16::from_be_bytes([bytes[3], bytes[4]])) + 5 < bytes.len(),
			"ClientHello not fragmented"
		);
		bytes.extend_from_slice(b"trailing data");
		let listener = TcpListener::bind("127.0.0.1:0").await?;
		let mut sender = TcpStream::connect(listener.local_addr()?).await?;
		let (socket, _) = listener.accept().await?;
		let send = async {
			for chunk in bytes.chunks(31) {
				sender.write_all(chunk).await?;
				tokio::task::yield_now().await;
			}
			sender.shutdown().await
		};
		let receive = async {
			let (name, mut socket) = peek_sni(socket).await?;
			assert_eq!(name, "www.example.org");
			let mut replay = Vec::new();
			socket.read_to_end(&mut replay).await?;
			assert_eq!(replay, bytes);
			Ok::<_, anyhow::Error>(())
		};
		let (a, b) = timeout(Duration::from_secs(3), async {
			tokio::join!(send, receive)
		})
		.await?;
		a?;
		b
	}
}
