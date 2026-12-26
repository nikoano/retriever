pub(crate) mod doctor;
pub(crate) mod doh;
use crate::smart_dns::rules::{Route, Rules};
pub use doh::Dns;
use doh::Mode;

use crate::{
	BoxIo,
	config::{Login, Proxy, Upstream, authority},
	ssh,
};
use anyhow::{Context, Result, ensure};
use axum::body::Body;
use base64::{Engine, engine::general_purpose::STANDARD};
use hyper::{Method, Request, Response, body::Incoming, header};
use hyper_util::rt::TokioIo;
use std::{
	net::{IpAddr, SocketAddr},
	sync::{Arc, LazyLock, Mutex},
	time::{Duration, Instant},
};
use tokio::{
	net::{TcpListener, TcpStream},
	time::{timeout, timeout_at},
};
use tokio_rustls::{
	TlsConnector,
	rustls::{ClientConfig, RootCertStore},
};
use url::Url;

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

pub async fn accept_tcp(listener: &TcpListener) -> std::io::Result<(TcpStream, SocketAddr)> {
	use std::io::ErrorKind;
	loop {
		match listener.accept().await {
			Ok(client) => return Ok(client),
			Err(e) => match e.kind() {
				ErrorKind::InvalidInput | ErrorKind::NotConnected | ErrorKind::Unsupported => {
					return Err(e);
				}
				ErrorKind::Interrupted
				| ErrorKind::ConnectionAborted
				| ErrorKind::ConnectionReset => continue,
				_ => {
					tracing::warn!(error = %e, "TCP accept failed, retrying");
					tokio::time::sleep(Duration::from_secs(1)).await;
				}
			},
		}
	}
}

#[derive(Clone, Default)]
pub struct Shutdown {
	launch: Arc<std::sync::OnceLock<Launch>>,
	pub stop: tokio_util::sync::CancellationToken,
	pub active: tokio_util::task::TaskTracker,
}

struct Launch {
	bound: tokio::sync::Semaphore,
	release: tokio_util::sync::CancellationToken,
}
impl Shutdown {
	// При смене конфигурации не принимаем клиентов, пока не заняты все порты.
	pub fn begin(&self) {
		self.launch.get_or_init(|| Launch {
			bound: tokio::sync::Semaphore::new(0),
			release: Default::default(),
		});
	}
	pub async fn ready(&self) {
		if let Some(start) = self.launch.get() {
			start.bound.add_permits(1);
			start.release.cancelled().await;
		}
	}
	pub async fn wait_ready(&self, n: usize) -> Result<()> {
		let start = self.launch.get().context("missing launch state")?;
		start.bound.acquire_many(u32::try_from(n)?).await?.forget();
		start.release.cancel();
		Ok(())
	}
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose<'a> {
	Telegram,
	Proxy,
	Fallback(SocketAddr),
	Mirror,
	Smart(&'a [IpAddr]),
}

// Для SNI передаём TLS клиента, для диагностики устанавливаем TLS сами.
// Обе ветки проверяют один и тот же набор разрешённых адресов.
enum Check<'a> {
	Relay(&'a Rules),
	Probe(Option<&'a Rules>),
}
impl Check<'_> {
	fn candidates(&self, host: &str, ips: &[IpAddr], selected: &mut Option<Route>) -> Vec<IpAddr> {
		let rules = match self {
			Self::Relay(rules) => {
				*selected = Some(Route::Proxy);
				rules
			}
			Self::Probe(Some(rules)) => {
				let route = rules.route_for(host, ips);
				// После отказа выхода нельзя подтверждать маршрут подключением по другому маршруту.
				if *selected.get_or_insert(route) != route {
					return Vec::new();
				}
				rules
			}
			Self::Probe(None) => return ips.to_vec(),
		};
		ips.iter()
			.copied()
			.filter(|ip| Some(rules.decide(host, Some(*ip))) == *selected)
			.collect()
	}
}

pub struct Network {
	smart: bool,
	diagnostic: Purpose<'static>,
	pub metrics: Arc<crate::metrics::Metrics>,
	exits: Vec<Exit>,
	pub shutdown: Shutdown,
}
struct Exit {
	mode: Mode,
	resolver: doh::Resolver,
	stats: crate::metrics::Upstream,
	kind: Kind,
	retry: Mutex<Option<Instant>>,
}
enum Kind {
	Direct,
	Ssh(ssh::Pool),
	Socks(Proxy),
	Http(Proxy, Option<TlsConnector>),
	Vless(crate::vless::Client),
}

pub fn basic(login: &Login) -> String {
	format!(
		"Basic {}",
		STANDARD.encode(format!("{}:{}", login.username, login.password))
	)
}
pub fn basic_pair(h: &str) -> Option<(String, String)> {
	let (scheme, b64) = h.split_once(' ')?;
	if !scheme.eq_ignore_ascii_case("Basic") {
		return None;
	}
	let text = String::from_utf8(STANDARD.decode(b64).ok()?).ok()?;
	let (u, p) = text.split_once(':')?;
	Some((u.to_owned(), p.to_owned()))
}
pub fn matches_secret(a: &str, b: &str) -> bool {
	use subtle::ConstantTimeEq;
	!a.is_empty() && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}
pub fn host_port(host: &str, port: u16) -> String {
	if host.contains(':') {
		format!("[{host}]:{port}")
	} else {
		format!("{host}:{port}")
	}
}
pub(crate) fn client_tls(ca: Option<&std::path::Path>) -> Result<TlsConnector> {
	use tokio_rustls::rustls::pki_types::{CertificateDer, pem::PemObject};
	let roots = if let Some(file) = ca {
		let mut roots = RootCertStore::empty();
		for cert in CertificateDer::pem_file_iter(file)? {
			roots.add(cert?)?;
		}
		ensure!(!roots.is_empty(), "empty caFile");
		roots
	} else {
		RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned())
	};
	Ok(TlsConnector::from(Arc::new(
		ClientConfig::builder_with_provider(crate::provider())
			.with_safe_default_protocol_versions()?
			.with_root_certificates(roots)
			.with_no_client_auth(),
	)))
}

pub async fn tls(io: BoxIo, host: &str) -> Result<BoxIo> {
	static CLIENT: LazyLock<TlsConnector> = LazyLock::new(|| client_tls(None).unwrap());
	Ok(Box::new(
		timeout(
			CONNECT_TIMEOUT,
			CLIENT.connect(host.to_owned().try_into()?, io),
		)
		.await??,
	))
}
pub async fn exchange(io: BoxIo, req: Request<Body>) -> Result<Response<Incoming>> {
	let (mut client, driver) = hyper::client::conn::http1::handshake(TokioIo::new(io)).await?;
	tokio::spawn(async move {
		let _ = driver.with_upgrades().await;
	});
	Ok(timeout(Duration::from_secs(90), client.send_request(req)).await??)
}
async fn via_http(
	socket: TcpStream,
	p: &Proxy,
	secure: Option<&TlsConnector>,
	host: &str,
	port: u16,
) -> Result<BoxIo> {
	let mut io: BoxIo = Box::new(socket);
	if let Some(tls) = secure {
		io = Box::new(
			tls.connect(authority(&p.address)?.0.try_into()?, io)
				.await?,
		);
	}
	let target = host_port(host, port);
	let mut req = Request::builder()
		.method(Method::CONNECT)
		.uri(&target)
		.header(header::HOST, &target);
	if let Some(auth) = &p.auth {
		req = req.header(header::PROXY_AUTHORIZATION, basic(auth));
	}
	let res = exchange(io, req.body(Body::empty())?).await?;
	ensure!(
		res.status().is_success(),
		"upstream CONNECT failed: {}",
		res.status()
	);
	Ok(Box::new(TokioIo::new(hyper::upgrade::on(res).await?)))
}
impl Exit {
	async fn proxy_socket(
		&self,
		address: &str,
		deadline: tokio::time::Instant,
	) -> Result<TcpStream> {
		// Только сбой соединения с самим прокси влияет на маршруты к другим целям.
		let socket = timeout_at(deadline, TcpStream::connect(address))
			.await
			.context("proxy connection timed out")
			.and_then(|r| r.map_err(Into::into));
		*self.retry.lock().unwrap() = socket
			.is_err()
			.then(|| Instant::now() + Duration::from_secs(5));
		socket
	}

	async fn dial(&self, host: &str, port: u16) -> Result<BoxIo> {
		let deadline = tokio::time::Instant::now() + CONNECT_TIMEOUT;
		let proxy = match &self.kind {
			Kind::Direct => {
				return Ok(Box::new(
					timeout(CONNECT_TIMEOUT, TcpStream::connect((host, port))).await??,
				));
			}
			Kind::Vless(v) => {
				let header = v.header(host, port)?;
				let socket = self.proxy_socket(&v.address, deadline).await?;
				return timeout_at(deadline, v.open(socket, &header))
					.await
					.context("VLESS handshake timed out")?;
			}
			Kind::Ssh(pool) => return pool.connect(host, port).await,
			Kind::Http(p, _) | Kind::Socks(p) => p,
		};
		let socket = self.proxy_socket(&proxy.address, deadline).await?;
		timeout_at(deadline, async {
			if let Kind::Http(_, secure) = &self.kind {
				return via_http(socket, proxy, secure.as_ref(), host, port).await;
			}
			use tokio_socks::tcp::Socks5Stream;
			let addr = host_port(host, port);
			let stream = if let Some(a) = &proxy.auth {
				Socks5Stream::connect_with_password_and_socket(
					socket,
					addr.as_str(),
					&a.username,
					&a.password,
				)
				.await?
			} else {
				Socks5Stream::connect_with_socket(socket, addr.as_str()).await?
			};
			Ok(Box::new(stream) as BoxIo)
		})
		.await
		.context("proxy handshake timed out")?
	}
}
impl Network {
	pub fn new(
		list: Vec<Upstream>,
		export_metrics: bool,
		mirror: bool,
		smart: bool,
		dns: &Dns,
	) -> Result<Arc<Self>> {
		let mut out = Vec::new();
		let endpoints = dns.endpoints()?;
		let shutdown = Shutdown::default();
		for upstream in list {
			let kind = match upstream {
				Upstream::Direct => Kind::Direct,
				Upstream::Ssh(s) => Kind::Ssh(ssh::Pool::new(*s, shutdown.clone())?),
				Upstream::Http(p) => Kind::Http(p, None),
				Upstream::Https(p) => {
					let tls = client_tls(p.ca_file.as_deref())?;
					Kind::Http(p, Some(tls))
				}
				Upstream::Vless(v) => Kind::Vless(v),
				Upstream::Socks5(p) => Kind::Socks(p),
			};
			out.push(Exit {
				mode: dns.mode,
				resolver: doh::Resolver::new(endpoints.clone()),
				stats: Default::default(),
				kind,
				retry: Mutex::new(None),
			});
		}
		Ok(Arc::new(Self {
			metrics: Arc::new(crate::metrics::Metrics::new(export_metrics)),
			exits: out,
			smart,
			diagnostic: if mirror {
				Purpose::Mirror
			} else if smart {
				Purpose::Smart(&[])
			} else {
				Purpose::Proxy
			},
			shutdown,
		}))
	}
	pub fn upstream_stats(
		&self,
	) -> impl Iterator<Item = (&'static str, &crate::metrics::Upstream, Option<&ssh::Pool>)> {
		self.exits.iter().map(|exit| match &exit.kind {
			Kind::Direct => ("direct", &exit.stats, None),
			Kind::Socks(_) => ("socks5", &exit.stats, None),
			Kind::Vless(v) => (v.transport(), &exit.stats, None),
			Kind::Http(_, secure) => (
				if secure.is_some() { "https" } else { "http" },
				&exit.stats,
				None,
			),
			Kind::Ssh(pool) => ("ssh", &exit.stats, Some(pool)),
		})
	}
	pub fn in_backoff(&self, index: usize) -> bool {
		index + 1 < self.exits.len()
			&& self.exits[index]
				.retry
				.lock()
				.unwrap()
				.is_some_and(|t| t > Instant::now())
	}
	pub fn udp_exits(
		&self,
	) -> impl Iterator<Item = (usize, Option<&Proxy>, &crate::metrics::Upstream)> {
		self.exits
			.iter()
			.enumerate()
			.filter_map(|(i, exit)| match &exit.kind {
				Kind::Direct => Some((i, None, &exit.stats)),
				Kind::Socks(p) => Some((i, Some(p), &exit.stats)),
				_ => None,
			})
	}
	pub fn resolve_udp(&self, index: usize) -> bool {
		let exit = &self.exits[index];
		exit.mode != Mode::Auto || matches!(exit.kind, Kind::Direct)
	}
	pub async fn udp_addresses(
		&self,
		index: usize,
		host: &str,
		port: u16,
	) -> Result<Vec<SocketAddr>> {
		Ok(self.exits[index]
			.resolve(host, port, Purpose::Proxy)
			.await?
			.into_iter()
			.map(|ip| SocketAddr::new(ip, port))
			.collect())
	}
	pub fn start(&self) {
		for exit in &self.exits {
			if let Kind::Ssh(pool) = &exit.kind {
				pool.start();
			}
		}
	}
	pub(crate) async fn fallback(
		&self,
		host: &str,
		port: u16,
		listen: SocketAddr,
	) -> Result<BoxIo> {
		let purpose = if port == listen.port() {
			Purpose::Fallback(listen)
		} else {
			Purpose::Proxy
		};
		self.connect_inner(host, port, purpose, false).await
	}

	pub async fn connect(&self, host: &str, port: u16) -> Result<BoxIo> {
		self.connect_inner(host, port, Purpose::Proxy, false).await
	}
	async fn connect_inner(
		&self,
		host: &str,
		port: u16,
		purpose: Purpose<'_>,
		secure: bool,
	) -> Result<BoxIo> {
		ensure!(port > 0 && !host.is_empty(), "invalid address");
		let mut last = None;
		for (i, exit) in self.exits.iter().enumerate() {
			if self.in_backoff(i) {
				continue;
			}
			let result = exit.connect(host, port, purpose, secure).await;
			// Запросы к Bot API, за списками и GeoIP не должны скрывать ошибки клиентов.
			if self.metrics.enabled
				&& matches!(
					purpose,
					Purpose::Proxy | Purpose::Fallback(_) | Purpose::Mirror
				) {
				exit.stats.record(result.is_ok());
			}
			match result {
				Ok(io) => return Ok(io),
				Err(e) => {
					tracing::debug!(index = i, "outbound connection failed");
					last = Some(e);
				}
			}
		}
		Err(last.unwrap_or_else(|| anyhow::anyhow!("no upstream")))
	}
	pub async fn telegram_socket(&self, url: &Url) -> Result<BoxIo> {
		let (host, port) = https_target(url)?;
		self.connect_inner(host, port, Purpose::Telegram, true)
			.await
	}
	pub async fn mirror_socket(&self, url: &Url) -> Result<BoxIo> {
		let (host, port) = https_target(url)?;
		self.connect_inner(host, port, Purpose::Mirror, true).await
	}
	pub async fn smart_https(&self, url: &Url) -> Result<BoxIo> {
		let (host, port) = https_target(url)?;
		self.connect_inner(host, port, Purpose::Smart(&[]), true)
			.await
	}
	pub async fn smart_socket(
		&self,
		host: &str,
		forbidden: &[IpAddr],
		rules: &Rules,
	) -> Result<BoxIo> {
		ensure!(host.parse::<IpAddr>().is_err(), "SNI must be a DNS name");
		ensure!(rules.domain(host) != Some(Route::Direct), "direct domain");
		if !rules.uses_ip() {
			ensure!(
				rules.decide(host, None) == Route::Proxy,
				"SNI outside proxy rules"
			);
		}
		self.public_connection(host, Purpose::Smart(forbidden), Check::Relay(rules))
			.await
			.map(|(_, _, _, io)| io)
	}

	// Для SNI проверяем правило для того самого IP, куда пойдёт соединение.
	// При смене выхода CDN может вернуть другой адрес.
	async fn public_connection(
		&self,
		host: &str,
		purpose: Purpose<'_>,
		check: Check<'_>,
	) -> Result<(Vec<IpAddr>, IpAddr, usize, BoxIo)> {
		let mut selected = None;
		let mut last = None;
		for (i, exit) in self.exits.iter().enumerate() {
			if self.in_backoff(i) {
				continue;
			}
			let result = async {
				let ips = timeout(CONNECT_TIMEOUT, exit.resolve(host, 443, purpose)).await??;
				let mut error = None;
				let mut allowed = check.candidates(host, &ips, &mut selected);
				prefer_both_families(&mut allowed);
				for ip in allowed.into_iter().take(3) {
					let opened = async {
						let io = exit.dial(&ip.to_string(), 443).await?;
						if matches!(check, Check::Relay(_)) {
							Ok(io)
						} else {
							tls(io, host).await
						}
					}
					.await;
					match opened {
						Ok(io) => return Ok((ips, ip, i, io)),
						Err(e) => error = Some(e),
					}
				}
				Err(error.unwrap_or_else(|| anyhow::anyhow!("no permitted proxy address")))
			}
			.await;
			if self.metrics.enabled && matches!(check, Check::Relay(_)) {
				exit.stats.record(result.is_ok());
			}
			match result {
				Ok(io) => return Ok(io),
				Err(e) => last = Some(e),
			}
		}
		Err(last.unwrap_or_else(|| anyhow::anyhow!("no upstream")))
	}
	fn probe_mode(&self) -> Purpose<'static> {
		if self.smart {
			Purpose::Smart(&[])
		} else {
			Purpose::Mirror
		}
	}

	pub async fn diagnose_ips(&self, host: &str) -> Result<Vec<IpAddr>> {
		for (i, exit) in self.exits.iter().enumerate() {
			if !self.in_backoff(i)
				&& let Ok(Ok(ips)) =
					timeout(CONNECT_TIMEOUT, exit.resolve(host, 443, self.probe_mode())).await
			{
				return Ok(ips);
			}
		}
		anyhow::bail!("no public address")
	}

	pub async fn diagnose(
		&self,
		host: &str,
		rules: Option<&Rules>,
		forbidden: &[IpAddr],
	) -> Result<(Vec<IpAddr>, IpAddr, usize, BoxIo)> {
		let purpose = if rules.is_some() {
			Purpose::Smart(forbidden)
		} else {
			self.probe_mode()
		};
		self.public_connection(host, purpose, Check::Probe(rules))
			.await
	}
	pub fn dns_status(&self) -> String {
		self.exits
			.iter()
			.enumerate()
			.map(|(i, e)| {
				let label = match e.mode {
					Mode::System => "system".to_string(),
					Mode::Auto if !self.smart && !e.use_doh(self.diagnostic) => {
						"auto (системный DNS или разрешение на выходе)".to_string()
					}
					_ => e.resolver.status(),
				};
				format!("{} · {label}", i + 1)
			})
			.collect::<Vec<_>>()
			.join("\n")
	}
	pub fn clear_dns_cache(&self) {
		for exit in &self.exits {
			exit.resolver.clear();
		}
	}
	pub fn reconnect_ssh(&self, index: usize) -> Result<()> {
		let Some(Kind::Ssh(pool)) = self.exits.get(index).map(|e| &e.kind) else {
			anyhow::bail!("unknown SSH upstream")
		};
		pool.reconnect();
		Ok(())
	}
	pub async fn forward_dns(&self, msg: &[u8]) -> Result<Vec<u8>> {
		let message = doh::parse_query(msg)?;
		let mut last = None;
		for (i, exit) in self.exits.iter().enumerate() {
			if exit.mode == Mode::System || self.in_backoff(i) {
				continue;
			}
			match timeout(CONNECT_TIMEOUT, exit.resolver.forward(exit, &message))
				.await
				.context("DNS forwarding timeout")
				.and_then(|r| r)
			{
				Ok(mut reply) => {
					reply[..2].copy_from_slice(&msg[..2]);
					return Ok(reply);
				}
				Err(err) => last = Some(err),
			}
		}
		Err(last.unwrap_or_else(|| anyhow::anyhow!("no DoH upstream")))
	}
}

fn https_target(url: &Url) -> Result<(&str, u16)> {
	ensure!(
		url.scheme() == "https"
			&& url.username().is_empty()
			&& url.password().is_none()
			&& url.port() != Some(0),
		"HTTPS without credentials required"
	);
	Ok((
		url.host_str()
			.context("missing host")?
			.trim_matches(['[', ']']),
		url.port().unwrap_or(443),
	))
}

impl Exit {
	fn use_doh(&self, purpose: Purpose<'_>) -> bool {
		match self.mode {
			Mode::System => false,
			Mode::Doh => true,
			Mode::Auto => match purpose {
				Purpose::Proxy | Purpose::Fallback(_) => false,
				Purpose::Mirror | Purpose::Telegram => !matches!(&self.kind, Kind::Direct),
				Purpose::Smart(_) => true,
			},
		}
	}

	async fn resolve(&self, host: &str, port: u16, purpose: Purpose<'_>) -> Result<Vec<IpAddr>> {
		let mut ips = if let Ok(ip) = host.parse::<IpAddr>() {
			vec![ip]
		} else if self.use_doh(purpose) {
			self.resolver
				.lookup(self, host)
				.await
				.context("DNS over HTTPS")?
		} else {
			let result = match tokio::net::lookup_host((host, port)).await {
				Ok(list) => list,
				Err(_) => {
					tokio::time::sleep(Duration::from_millis(250)).await;
					tokio::net::lookup_host((host, port))
						.await
						.context("system DNS")?
				}
			};
			result.map(|addr| addr.ip()).collect()
		};
		ensure!(!ips.is_empty(), "no destination addresses");
		if let Purpose::Fallback(listen) = purpose {
			check_forward_target(listen, &ips)?;
		} else if purpose != Purpose::Proxy {
			ensure!(
				ips.iter().all(|ip| public(*ip)),
				"non-public destination address"
			);
			if let Purpose::Smart(blocked) = purpose {
				ensure!(
					!ips.iter().any(|ip| blocked
						.iter()
						.any(|b| ip.to_canonical() == b.to_canonical())),
					"SmartDNS forwarding loop"
				);
			}
			prefer_both_families(&mut ips);
		}
		Ok(ips)
	}

	async fn connect(
		&self,
		host: &str,
		port: u16,
		purpose: Purpose<'_>,
		secure: bool,
	) -> Result<BoxIo> {
		let dial = |target: String| async move {
			let io = self.dial(&target, port).await?;
			if secure { tls(io, host).await } else { Ok(io) }
		};
		// В auto удалённый выход сам разрешает имя. При прямом подключении
		// на порт слушателя нужно проверить адрес и подключиться именно к нему.
		if self.mode == Mode::Auto
			&& (purpose == Purpose::Proxy
				|| (matches!(purpose, Purpose::Fallback(_)) && !matches!(self.kind, Kind::Direct)))
		{
			return dial(host.to_owned()).await;
		}
		// Зеркало и SNI подключаются к проверенному IP без повторного разрешения.
		let ips = timeout(CONNECT_TIMEOUT, self.resolve(host, port, purpose))
			.await
			.context("DNS timeout")??;
		let mut last = None;
		for ip in ips.into_iter().take(3) {
			match dial(ip.to_string()).await {
				Ok(io) => return Ok(io),
				Err(e) => last = Some(e),
			}
		}
		Err(last.unwrap_or_else(|| anyhow::anyhow!("no reachable address")))
	}
}
pub(crate) fn check_forward_target(listen: SocketAddr, ips: &[IpAddr]) -> Result<()> {
	let bound = listen.ip().to_canonical();
	let candidates = ips
		.iter()
		.map(IpAddr::to_canonical)
		.filter(|ip| bound.is_ipv6() || ip.is_ipv4());
	let same = if bound.is_unspecified() {
		// При bind на все адреса цель может указывать на другой интерфейс этого узла.
		candidates
			.clone()
			.any(|ip| ip.is_loopback() || ip.is_unspecified())
			|| nix::ifaddrs::getifaddrs()?
				.filter_map(|entry| entry.address)
				.any(|addr| {
					let local = if let Some(v4) = addr.as_sockaddr_in() {
						IpAddr::V4(v4.ip())
					} else if let Some(v6) = addr.as_sockaddr_in6() {
						IpAddr::V6(v6.ip()).to_canonical()
					} else {
						return false;
					};
					candidates.clone().any(|candidate| candidate == local)
				})
	} else {
		candidates
			.clone()
			.any(|ip| ip == bound || (ip.is_unspecified() && bound.is_loopback()))
	};
	ensure!(!same, "REALITY target points to own listener");
	Ok(())
}

fn prefer_both_families(ips: &mut [IpAddr]) {
	ips.sort_by_key(IpAddr::is_ipv6);
	if let Some(i) = ips.iter().position(IpAddr::is_ipv6)
		&& i > 1
	{
		ips[1..=i].rotate_right(1);
	}
}

pub(crate) fn public(ip: IpAddr) -> bool {
	match ip.to_canonical() {
		IpAddr::V4(v) => {
			let [a, b, c, _] = v.octets();
			!v.is_private()
				&& !v.is_loopback()
				&& !v.is_link_local()
				&& !v.is_documentation()
				&& a != 0
				&& a < 224
				&& !(a == 100 && (64..128).contains(&b))
				&& !(a == 198 && (18..20).contains(&b))
				&& !(a == 192 && ((b == 0 && c == 0) || (b == 88 && c == 99)))
		}
		IpAddr::V6(v) => {
			let [a, b, ..] = v.segments();
			(0x2000..0x4000).contains(&a)
				&& a != 0x2002
				&& !(a == 0x2001 && (b < 0x200 || b == 0xdb8))
				&& !(a == 0x3fff && b < 0x1000)
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[tokio::test]
	async fn mirror_and_doctor_use_the_same_resolver_through_the_proxy() -> Result<()> {
		use tokio::io::{AsyncBufReadExt, BufReader};
		let proxy = TcpListener::bind("127.0.0.1:0").await?;
		let config: Dns = noyalib::from_str("servers: [1.1.1.1]")?;
		let make = |m| {
			Network::new(
				vec![Upstream::Http(Proxy {
					ca_file: None,
					address: proxy.local_addr().unwrap().to_string(),
					auth: None,
				})],
				false,
				m,
				false,
				&config,
			)
		};
		let url = Url::parse("https://package.invalid/v2/")?;
		for (mirror, doctor, target) in [
			(true, false, "1.1.1.1"),
			(true, true, "1.1.1.1"),
			(false, true, "package.invalid"),
		] {
			let net = make(mirror)?;
			let probe = async {
				if doctor {
					assert!(net.doctor(&url).await.is_err());
				} else {
					assert!(net.mirror_socket(&url).await.is_err());
				}
			};
			let mock = async {
				let count = if mirror { 2 } else { 1 };
				let mut sockets = Vec::new();
				for _ in 0..count {
					let mut stream = BufReader::new(proxy.accept().await?.0);
					let mut line = String::new();
					stream.read_line(&mut line).await?;
					assert_eq!(line, format!("CONNECT {target}:443 HTTP/1.1\r\n"));
					sockets.push(stream);
				}
				Ok::<_, anyhow::Error>(())
			};
			let (_, result) =
				timeout(Duration::from_secs(3), async { tokio::join!(probe, mock) }).await?;
			result?;
		}
		let net = make(true)?;
		assert!(
			net.mirror_socket(&Url::parse("https://127.0.0.1/")?)
				.await
				.is_err()
		);
		assert!(
			timeout(Duration::from_millis(50), proxy.accept())
				.await
				.is_err()
		);
		Ok(())
	}

	#[tokio::test]
	async fn modes_and_private_network_constraints() -> Result<()> {
		for mode in ["auto", "doh", "system"] {
			let config: Dns = noyalib::from_str(&format!("mode: {mode}"))?;
			let network = Network::new(
				vec![
					Upstream::Direct,
					Upstream::Socks5(Proxy {
						ca_file: None,
						address: "127.0.0.1:1".into(),
						auth: None,
					}),
				],
				false,
				false,
				true,
				&config,
			)?;
			let why = Purpose::Smart(&[]);
			assert!(matches!(network.diagnostic, Purpose::Smart(_)));
			assert!(network.resolve_udp(0));
			assert_eq!(network.resolve_udp(1), mode != "auto");
			for (i, exit) in network.exits.iter().enumerate() {
				assert_eq!(exit.use_doh(why), mode != "system");
				assert_eq!(
					exit.use_doh(Purpose::Mirror),
					mode == "doh" || (mode == "auto" && i == 1)
				);
				assert_eq!(exit.use_doh(Purpose::Proxy), mode == "doh");
				for ip in ["127.0.0.1", "::1", "10.0.0.1", "::ffff:10.0.0.1"] {
					assert!(exit.resolve(ip, 443, why).await.is_err());
					assert!(exit.resolve(ip, 443, Purpose::Mirror).await.is_err());
					assert!(exit.resolve(ip, 443, Purpose::Proxy).await.is_ok());
				}
				let blocked: [IpAddr; 1] = ["8.8.8.8".parse()?];
				assert!(
					exit.resolve("::ffff:8.8.8.8", 443, Purpose::Smart(&blocked))
						.await
						.is_err()
				);
			}
		}
		Ok(())
	}

	#[tokio::test]
	async fn smart_dns_retries_only_allowed_servers_and_does_not_fall_back_locally() -> Result<()> {
		use hickory_proto::{
			op::{Message, Query},
			rr::{Name, RecordType},
		};
		use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
		let proxy = TcpListener::bind("127.0.0.1:0").await?;
		let config: Dns =
			noyalib::from_str("servers: [1.1.1.1, 8.8.8.8, 1.0.0.1]\nexclude: [1.1.1.1]")?;
		let net = Network::new(
			vec![Upstream::Http(Proxy {
				ca_file: None,
				address: proxy.local_addr()?.to_string(),
				auth: None,
			})],
			false,
			false,
			true,
			&config,
		)?;
		let mut query = Message::query();
		query.add_query(Query::query(Name::from_ascii("localhost.")?, RecordType::A));
		let raw = query.to_vec()?;
		let probe = async {
			assert!(net.forward_dns(&raw).await.is_err());
			assert!(net.forward_dns(&raw).await.is_err());
			assert!(
				net.exits[0]
					.resolve("localhost", 443, Purpose::Smart(&[]))
					.await
					.is_err()
			);
		};
		let mock = async {
			for ip in ["8.8.8.8", "1.0.0.1"] {
				let mut stream = BufReader::new(proxy.accept().await?.0);
				let mut line = String::new();
				stream.read_line(&mut line).await?;
				assert_eq!(line, format!("CONNECT {ip}:443 HTTP/1.1\r\n"));
				stream
					.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n")
					.await?;
			}
			Ok::<_, anyhow::Error>(())
		};
		let (_, result) =
			timeout(Duration::from_secs(3), async { tokio::join!(probe, mock) }).await?;
		result?;
		assert!(
			timeout(Duration::from_millis(50), proxy.accept())
				.await
				.is_err()
		);
		Ok(())
	}

	#[tokio::test]
	async fn diagnosis_uses_only_the_chosen_route_across_exits() -> Result<()> {
		let net = Network::new(vec![], false, false, true, &Default::default())?;
		let rules = Rules::load(noyalib::from_str("proxy: {cidrs: [1.1.1.0/24]}")?, net).await?;
		let direct = "8.8.8.8".parse::<IpAddr>()?;
		let proxy = "1.1.1.1".parse::<IpAddr>()?;
		let host = "site.example";
		let probe = Check::Probe(Some(&rules));
		let mut chosen = None;
		let mixed = [direct, proxy];
		let allowed = probe.candidates(host, &mixed, &mut chosen);
		assert_eq!(allowed, [proxy]);
		assert_eq!(
			allowed,
			Check::Relay(&rules).candidates(host, &mixed, &mut None)
		);
		assert!(probe.candidates(host, &[direct], &mut chosen).is_empty());
		assert_eq!(probe.candidates(host, &[direct], &mut None), [direct]);
		assert_eq!(
			Check::Probe(None).candidates(host, &mixed, &mut None),
			mixed
		);
		Ok(())
	}

	#[test]
	fn private_addresses() {
		for ip in [
			"127.0.0.1",
			"169.254.169.254",
			"10.0.0.1",
			"::1",
			"fc00::2",
			"::ffff:127.0.0.1",
			"100.64.1.1",
			"192.168.3.8",
			"0.0.0.0",
		] {
			assert!(!public(ip.parse().unwrap()));
		}
		for ip in ["1.1.1.1", "2001:4860:4860::8888"] {
			assert!(public(ip.parse().unwrap()));
		}
	}

	#[tokio::test]
	async fn vless_proxy_failure_uses_backoff_but_not_for_target_errors() -> Result<()> {
		let reserve = tokio::net::TcpSocket::new_v4()?;
		reserve.bind("127.0.0.1:0".parse()?)?;
		let target = TcpListener::bind("127.0.0.1:0").await?;
		let proxy = reserve.local_addr()?;
		let cfg: crate::vless::Client = noyalib::from_str(&format!(
			"address: '{proxy}'\nuuid: 49ccf012-982f-477f-87cd-4735e12364f2"
		))?;
		cfg.validate()?;
		let network = Network::new(
			vec![Upstream::Vless(cfg), Upstream::Direct],
			true,
			false,
			false,
			&Dns::default(),
		)?;
		let first = &network.exits[0];
		// Невалидная цель отсеивается до подключения к выходу.
		assert!(first.dial("bad/name", 80).await.is_err());
		assert!(!network.in_backoff(0));
		let begin = Instant::now();
		drop(
			network
				.connect("127.0.0.1", target.local_addr()?.port())
				.await?,
		);
		assert!(network.in_backoff(0));
		let retry = first.retry.lock().unwrap().unwrap();
		assert!(
			retry >= begin + Duration::from_secs(5)
				&& retry <= Instant::now() + Duration::from_secs(5)
		);
		drop(
			network
				.connect("127.0.0.1", target.local_addr()?.port())
				.await?,
		);
		assert_eq!(
			first
				.stats
				.errors
				.load(std::sync::atomic::Ordering::Relaxed),
			1
		);
		*first.retry.lock().unwrap() = Some(Instant::now());
		assert!(!network.in_backoff(0));
		let proxy = reserve.listen(1)?;
		let (_, result) = timeout(Duration::from_secs(2), async {
			tokio::join!(
				async { drop(proxy.accept().await.unwrap()) },
				first.dial("127.0.0.1", 80)
			)
		})
		.await?;
		assert!(result.is_err());
		assert!(first.retry.lock().unwrap().is_none());
		Ok(())
	}

	#[tokio::test]
	async fn fallback_checks_local_resolution_and_preserves_remote_dns() -> Result<()> {
		use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
		let socket = TcpListener::bind("127.0.0.1:0").await?;
		let port = socket.local_addr()?.port();
		let listen = SocketAddr::from(([0, 0, 0, 0], port));
		for mode in ["auto", "system"] {
			let config: Dns = noyalib::from_str(&format!("mode: {mode}"))?;
			let network = Network::new(vec![Upstream::Direct], false, false, false, &config)?;
			assert!(network.fallback("localhost", port, listen).await.is_err());
			assert!(
				network
					.fallback("::ffff:127.0.0.1", port, listen)
					.await
					.is_err()
			);
			assert!(
				timeout(Duration::from_millis(50), socket.accept())
					.await
					.is_err()
			);
			let different = SocketAddr::from(([0, 0, 0, 0], 1));
			drop(network.fallback("127.0.0.1", port, different).await?);
			drop(socket.accept().await?);
		}
		let remote = Network::new(
			vec![Upstream::Http(Proxy {
				ca_file: None,
				address: socket.local_addr()?.to_string(),
				auth: None,
			})],
			false,
			false,
			false,
			&Dns::default(),
		)?;
		let mock = async {
			let mut conn = BufReader::new(socket.accept().await?.0);
			let mut line = String::new();
			conn.read_line(&mut line).await?;
			assert_eq!(line, format!("CONNECT remote.invalid:{port} HTTP/1.1\r\n"));
			conn.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await?;
			Ok::<_, anyhow::Error>(())
		};
		let (result, opened) = timeout(Duration::from_secs(2), async {
			tokio::join!(mock, remote.fallback("remote.invalid", port, listen))
		})
		.await?;
		result?;
		drop(opened?);
		Ok(())
	}
}
