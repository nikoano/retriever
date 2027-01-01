mod access;
pub(crate) mod geo;
mod mobileconfig;
mod plain;
pub(crate) mod rules;
pub(crate) mod wire;

use crate::{
	BoxIo,
	config::Tls,
	net::{self, Network},
	proxy::{Accept, sni::Port},
};
use access::Access;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
	collections::BTreeMap,
	net::{IpAddr, Ipv6Addr, SocketAddr},
	sync::Arc,
	time::Duration,
};
use tokio::{
	io::copy_bidirectional,
	net::{TcpListener, TcpStream},
	sync::Semaphore,
	task::JoinSet,
	time::timeout,
};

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

	pub(crate) fn doh_addr(&self) -> Option<SocketAddr> {
		self.encrypted_addr(self.doh.as_ref(), self.sni.listen)
	}

	pub(crate) fn shared_addr(&self) -> Option<SocketAddr> {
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

	pub fn validate(&self) -> Result<()> {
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
struct Endpoints {
	service: Arc<Service>,
	dns_access: Access,
	plain_access: Access,
	sni_access: Access,
	acme: bool,
	dot: Accept,
	doh: Accept,
}

#[derive(Clone, Copy)]
enum Kind {
	Plain,
	Dot,
}

pub async fn start(
	cfg: Config,
	ports: &mut BTreeMap<SocketAddr, Port>,
	net: Arc<Network>,
	system: bool,
	name: &str,
	jobs: &mut JoinSet<Result<()>>,
) -> Result<Option<Arc<rules::Rules>>> {
	let dot = cfg.dot_addr();
	let doh = cfg.doh_addr();
	let plain = cfg.plain_addr();
	let shared = cfg.shared_addr();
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
	for addr in shared
		.into_iter()
		.chain(doh.filter(|addr| Some(*addr) != shared))
	{
		let primary = Some(addr) == shared;
		let forward = primary && rules.is_some();
		let serve_doh = doh == Some(addr);
		let label = if forward {
			"sni"
		} else if serve_doh {
			"doh"
		} else {
			"acme"
		};
		let endpoints = at(addr, label);
		ports.entry(addr).or_default().dns = Some(SniEndpoint {
			endpoints,
			serve_doh,
			forward,
		});
	}
	Ok(rules)
}

async fn listener(addr: SocketAddr, kind: Kind, endpoints: Arc<Endpoints>) -> Result<()> {
	let socket = TcpListener::bind(addr)
		.await
		.context(crate::runtime::Bind("SmartDNS", addr))?;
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
				Ok::<_,anyhow::Error>((socket,permit))
			} => result?,
		};
		let endpoints = endpoints.clone();
		shutdown.spawn(async move {
			let _permit = permit;
			if endpoints.serve(socket, kind).await.is_err() {
				tracing::debug!("SmartDNS connection closed");
			}
		});
	}
}

impl Endpoints {
	fn allow_plain(&self, ip: IpAddr) -> bool {
		self.dns_access.permits(ip) && self.plain_access.permits(ip)
	}

	async fn serve(&self, socket: TcpStream, kind: Kind) -> Result<()> {
		let service = &self.service;
		let peer = socket.peer_addr()?.ip();
		match kind {
			Kind::Plain => {
				ensure!(self.allow_plain(peer), "plain DNS access denied");
				wire::tcp(Box::new(socket), service.clone()).await?;
			}
			Kind::Dot => {
				ensure!(self.dns_access.permits(peer), "DoT access denied");
				if let Some(io) = timeout(
					HANDSHAKE_TIMEOUT,
					self.dot.clone().accept_for(socket, Some(&service.domain)),
				)
				.await??
				{
					wire::dot(io, service.clone()).await?;
				}
			}
		}
		Ok(())
	}
}

pub(crate) struct SniEndpoint {
	endpoints: Arc<Endpoints>,
	serve_doh: bool,
	forward: bool,
}

impl SniEndpoint {
	pub(crate) async fn serve(
		&self,
		host: &str,
		mut io: BoxIo,
		peer: IpAddr,
		local: IpAddr,
	) -> Result<()> {
		let endpoints = &self.endpoints;
		let service = &endpoints.service;
		if host == service.domain {
			// ACME TLS-ALPN-01 должен проходить и при ограниченном доступе к DoH.
			let allowed = self.serve_doh && endpoints.dns_access.permits(peer);
			ensure!(allowed || endpoints.acme, "DoH access denied");
			if let Some(stream) =
				timeout(HANDSHAKE_TIMEOUT, endpoints.doh.clone().accept(io)).await??
				&& allowed
			{
				wire::doh(stream, service.clone()).await?;
			}
			return Ok(());
		}
		ensure!(
			self.forward && endpoints.sni_access.permits(peer),
			"SNI access denied"
		);
		let rules = service.rules.as_deref().context("SNI proxy is disabled")?;
		let mut forbidden = vec![local];
		forbidden.extend(service.public_ip);
		forbidden.extend(service.public_ipv6.map(IpAddr::V6));
		let mut upstream = service.net.smart_socket(host, &forbidden, rules).await?;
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
		Ok(())
	}
}
