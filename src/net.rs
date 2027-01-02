use crate::language::t;
pub(crate) mod doctor;
pub(crate) mod doh;
use crate::smart_dns::rules::{Route, Rules};
pub use doh::Dns;
use doh::Mode;

use crate::{
	BoxIo,
	config::{HttpsRelay, Login, Proxy, Upstream, authority},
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
	pub force: tokio_util::sync::CancellationToken,
	launch: Arc<std::sync::OnceLock<Launch>>,
	pub stop: tokio_util::sync::CancellationToken,
	pub active: tokio_util::task::TaskTracker,
}

struct Launch {
	bound: tokio::sync::Semaphore,
	release: tokio_util::sync::CancellationToken,
}
impl Shutdown {
	pub fn cancel(&self, force: bool) {
		self.stop.cancel();
		if force {
			self.force.cancel();
		}
	}
	pub async fn drain(&self) {
		self.active.close();
		self.active.wait().await;
	}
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
		Ok(())
	}
	pub fn release(&self) {
		if let Some(start) = self.launch.get() {
			start.release.cancel();
		}
	}
	pub fn spawn(&self, task: impl Future<Output = ()> + Send + 'static) {
		let token = self.force.clone();
		self.active.spawn(async move {
			tokio::select! {
				biased;
				_ = token.cancelled()=>(),
				_ = task=>()
			}
		});
	}
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose<'a> {
	Telegram,
	Proxy,
	Fallback(SocketAddr),
	Mirror,
	Repository(&'a [ipnet::IpNet]),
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

pub(crate) type UdpExit<'a> = (usize, Option<&'a Proxy>, &'a crate::metrics::Upstream);

pub struct Network {
	pub(crate) routes: Vec<crate::config::Route>,

	smart: bool,
	diagnostic: Purpose<'static>,
	pub metrics: Arc<crate::metrics::Metrics>,
	exits: Vec<Arc<Exit>>,
	pub shutdown: Shutdown,
}
struct Exit {
	pinned: Option<SocketAddr>,
	name: String,
	hash: crate::config::Fingerprint,
	lifetime: Shutdown,
	mode: Mode,
	resolver: doh::Resolver,
	stats: crate::metrics::Upstream,
	kind: Kind,
	retry: Mutex<Option<Instant>>,
}
#[derive(Clone)]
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

fn default_tls() -> &'static TlsConnector {
	static CLIENT: LazyLock<TlsConnector> = LazyLock::new(|| client_tls(None).unwrap());
	&CLIENT
}
pub async fn tls(io: BoxIo, host: &str) -> Result<BoxIo> {
	tls_with(io, host, default_tls()).await
}
async fn tls_with(io: BoxIo, host: &str, connector: &TlsConnector) -> Result<BoxIo> {
	Ok(Box::new(
		timeout(
			CONNECT_TIMEOUT,
			connector.connect(host.to_owned().try_into()?, io),
		)
		.await??,
	))
}
pub async fn exchange(io: BoxIo, req: Request<Body>) -> Result<Response<Incoming>> {
	let (mut client, driver) = hyper::client::conn::http1::handshake(TokioIo::new(io)).await?;
	tokio::spawn(async move {
		let _ = driver.with_upgrades().await;
	});
	let idle = Duration::from_secs(90);
	if !matches!(*req.method(), Method::PUT | Method::PATCH | Method::POST) {
		return Ok(timeout(idle, client.send_request(req)).await??);
	}
	// Большой слой может передаваться дольше таймаута ожидания ответа.
	use futures_util::StreamExt;
	let mut req = req;
	if let Some(len) = hyper::body::Body::size_hint(req.body()).exact()
		&& !req.headers().contains_key(header::TRANSFER_ENCODING)
	{
		req.headers_mut()
			.insert(header::CONTENT_LENGTH, header::HeaderValue::from(len));
	}
	let progress = Arc::new(tokio::sync::Notify::new());
	let signal = progress.clone();
	let req = req.map(move |body| {
		Body::from_stream(
			body.into_data_stream()
				.inspect(move |_| signal.notify_one()),
		)
	});
	let pending = client.send_request(req);
	tokio::pin!(pending);
	loop {
		tokio::select! {
			res=timeout(idle,&mut pending)=>return Ok(res??),
			_=progress.notified()=>{},
		}
	}
}
async fn via_http(io: BoxIo, auth: Option<&Login>, host: &str, port: u16) -> Result<BoxIo> {
	let target = host_port(host, port);
	let mut req = Request::builder()
		.method(Method::CONNECT)
		.uri(&target)
		.header(header::HOST, &target);
	if let Some(auth) = auth {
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

impl HttpsRelay {
	pub(crate) async fn connect(
		&self,
		pinned: Option<SocketAddr>,
		host: &str,
		port: u16,
	) -> Result<BoxIo> {
		let (name, relay_port) = authority(&self.address)?;
		let tls = self
			.connector
			.get()
			.context("missing httpsRelay TLS configuration")?;
		let socket = match pinned.or_else(|| self.ip.map(|ip| SocketAddr::new(ip, relay_port))) {
			Some(addr) => TcpStream::connect(addr).await,
			None => TcpStream::connect((name.as_str(), relay_port)).await,
		}
		.context("connecting to httpsRelay")?;
		socket.set_nodelay(true)?;
		let io = tls_with(Box::new(socket), &name, tls)
			.await
			.context("httpsRelay TLS")?;
		via_http(io, self.auth.as_ref(), host, port)
			.await
			.context("httpsRelay CONNECT")
	}
}

pub(crate) enum ProxySocket {
	Tcp(TcpStream),
	Tunnel(BoxIo),
}

impl ProxySocket {
	pub(crate) fn tcp(self) -> Result<TcpStream> {
		match self {
			Self::Tcp(socket) => Ok(socket),
			Self::Tunnel(_) => anyhow::bail!("transport requires a TCP socket without httpsRelay"),
		}
	}

	pub(crate) fn io(self) -> BoxIo {
		match self {
			Self::Tcp(socket) => Box::new(socket),
			Self::Tunnel(io) => io,
		}
	}
}

impl Exit {
	async fn proxy_socket(
		&self,
		address: &str,
		relay: Option<&HttpsRelay>,
		turn: Option<&crate::turn::Relay>,
		deadline: tokio::time::Instant,
	) -> Result<ProxySocket> {
		// Только сбой соединения с самим прокси влияет на маршруты к другим целям.
		let generation = self.resolver.generation();
		let socket = timeout_at(deadline, async {
			if let Some(turn) = turn {
				return Ok(ProxySocket::Tunnel(turn.stream(self.pinned).await?));
			}
			if let Some(relay) = relay {
				let (host, port) = authority(address)?;
				let io = relay.connect(self.pinned, &host, port).await?;
				return Ok(ProxySocket::Tunnel(io));
			}
			let socket = match self.pinned {
				Some(addr) => TcpStream::connect(addr).await,
				None => TcpStream::connect(address).await,
			}?;
			Ok(ProxySocket::Tcp(socket))
		})
		.await
		.context("proxy connection timed out")
		.and_then(|r| r);
		self.connection_result(generation, socket)
	}

	fn connection_result<T>(&self, generation: u64, socket: Result<T>) -> Result<T> {
		let mut retry = self.retry.lock().unwrap();
		if generation == self.resolver.generation() {
			*retry = socket
				.is_err()
				.then(|| Instant::now() + Duration::from_secs(5));
		}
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
				let socket = self
					.proxy_socket(
						&v.address,
						v.https_relay.as_deref(),
						v.turn_relay.as_deref(),
						deadline,
					)
					.await?;
				return timeout_at(deadline, v.open(socket, &header))
					.await
					.context("VLESS handshake timed out")?;
			}
			Kind::Ssh(pool) => return pool.connect(host, port).await,
			Kind::Http(p, _) | Kind::Socks(p) => p,
		};
		let mut socket = self
			.proxy_socket(
				&proxy.address,
				proxy.https_relay.as_deref(),
				proxy.turn_relay.as_deref(),
				deadline,
			)
			.await?
			.io();
		timeout_at(deadline, async {
			if let Kind::Http(_, secure) = &self.kind {
				if let Some(tls) = secure {
					socket = tls_with(socket, &authority(&proxy.address)?.0, tls).await?;
				}
				return via_http(socket, proxy.auth.as_ref(), host, port).await;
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
		Self::build(list, export_metrics, mirror, smart, dns, false)
	}

	fn build(
		list: Vec<Upstream>,
		export_metrics: bool,
		mirror: bool,
		smart: bool,
		dns: &Dns,
		managed: bool,
	) -> Result<Arc<Self>> {
		let mut out = Vec::new();
		let endpoints = dns.endpoints()?;
		let shutdown = Shutdown::default();
		for upstream in list {
			let lifetime = if managed {
				Shutdown::default()
			} else {
				shutdown.clone()
			};
			let kind = match upstream {
				Upstream::Direct => Kind::Direct,
				Upstream::Ssh(s) => Kind::Ssh(ssh::Pool::new(*s, lifetime.clone())?),
				Upstream::Http(p) => Kind::Http(p, None),
				Upstream::Https(p) => {
					let tls = client_tls(p.ca_file.as_deref())?;
					Kind::Http(p, Some(tls))
				}
				Upstream::Vless(v) => Kind::Vless(v),
				Upstream::Socks5(p) => Kind::Socks(p),
			};
			out.push(Arc::new(Exit {
				pinned: None,
				lifetime,
				hash: [0; 32],
				name: (out.len() + 1).to_string(),
				mode: dns.mode,
				resolver: doh::Resolver::new(endpoints.clone()),
				stats: Default::default(),
				kind,
				retry: Mutex::new(None),
			}));
		}
		Ok(Arc::new(Self {
			metrics: Arc::new(crate::metrics::Metrics::new(export_metrics)),
			exits: out,
			routes: vec![],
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
	pub fn configured(cfg: &mut crate::config::Config, managed: bool) -> Result<Arc<Self>> {
		let track = cfg.desktop_metrics
			|| cfg.management.agent.is_some()
			|| cfg.metrics.is_some()
			|| cfg.dashboard.is_some()
			|| cfg.telegram.is_some();
		let mut net = Self::build(
			std::mem::take(&mut cfg.upstreams),
			track,
			cfg.mirror.is_some(),
			cfg.smart_dns.is_some(),
			&cfg.dns,
			managed,
		)?;
		let this = Arc::get_mut(&mut net).unwrap();
		this.routes = cfg.routes().cloned().collect();
		for (i, exit) in this.exits.iter_mut().enumerate() {
			let e = Arc::get_mut(exit).unwrap();
			e.name = cfg.names[i].clone();
			e.hash = cfg.identities[i];
		}
		Ok(net)
	}

	// VPN меняет системный DNS. Сокеты подключаются к согласованным с фильтром IP,
	// а TLS, REALITY и проверка SSH-ключа по-прежнему используют исходное имя.
	pub(crate) fn pin(net: &mut Arc<Self>, pins: &[(usize, SocketAddr)]) -> Result<()> {
		let net = Arc::get_mut(net).context("VPN network already in use")?;
		for &(i, addr) in pins {
			let exit = Arc::get_mut(&mut net.exits[i]).context("VPN upstream already in use")?;
			match &mut exit.kind {
				Kind::Ssh(pool) => pool.pin(addr)?,
				Kind::Socks(_) | Kind::Http(..) | Kind::Vless(_) => exit.pinned = Some(addr),
				Kind::Direct => anyhow::bail!("direct is unavailable in VPN"),
			}
		}
		Ok(())
	}

	pub fn diagnostic_route(self: &Arc<Self>) -> Arc<Self> {
		let Some(route) = self
			.routes
			.iter()
			.find(|r| r.role == crate::config::Role::Smart)
			.or_else(|| {
				self.routes
					.iter()
					.find(|r| r.role == crate::config::Role::Mirror)
			})
		else {
			return self.clone();
		};
		self.subset(&route.via, self.shutdown.clone(), self.metrics.clone())
	}

	pub fn upstream_name(&self, i: usize) -> &str {
		&self.exits[i].name
	}

	pub fn subset(
		&self,
		via: &[usize],
		shutdown: Shutdown,
		metrics: Arc<crate::metrics::Metrics>,
	) -> Arc<Self> {
		Arc::new(Self {
			smart: self.smart,
			diagnostic: self.diagnostic,
			metrics,
			exits: via.iter().map(|&i| self.exits[i].clone()).collect(),
			routes: Vec::new(),
			shutdown,
		})
	}

	pub fn observed(&self, name: &str, kind: &str, addr: SocketAddr) -> Arc<Self> {
		let via = (0..self.exits.len()).collect::<Vec<_>>();
		let names = self.exits.iter().map(|e| e.name.clone()).collect();
		self.subset(
			&via,
			self.shutdown.clone(),
			self.metrics.register(name, kind, addr, names),
		)
	}
	pub fn routed(
		&self,
		route: &crate::config::Route,
		kind: &str,
		addr: SocketAddr,
		shutdown: Shutdown,
	) -> Arc<Self> {
		let names = route
			.via
			.iter()
			.map(|&i| self.upstream_name(i).to_owned())
			.collect();
		let metrics = self.metrics.register(&route.name, kind, addr, names);
		self.subset(&route.via, shutdown, metrics)
	}

	pub fn reuse(net: &mut Arc<Self>, prior: &Self) {
		let this = Arc::get_mut(net).unwrap();
		this.metrics = prior.metrics.clone();
		for exit in &mut this.exits {
			if let Some(old) = prior
				.exits
				.iter()
				.find(|e| e.hash == exit.hash && e.name == exit.name)
			{
				*exit = old.clone();
			}
		}
	}

	pub fn retire(&self, keep: Option<&Self>, force: bool) {
		self.shutdown.cancel(force);
		for exit in &self.exits {
			if keep.is_none_or(|net| !net.exits.iter().any(|e| Arc::ptr_eq(e, exit))) {
				exit.lifetime.cancel(force);
			}
		}
	}
	// Обратные SSH-каналы принадлежат выходам и могут работать без локальных входов.
	pub async fn drain(&self) {
		self.shutdown.drain().await;
		for exit in &self.exits {
			exit.lifetime.drain().await;
		}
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
		index + 1 < self.exits.len() && self.backoff_active(index)
	}
	pub fn backoff_active(&self, index: usize) -> bool {
		self.exits[index]
			.retry
			.lock()
			.unwrap()
			.is_some_and(|t| t > Instant::now())
	}
	pub fn udp_exits(&self) -> impl Iterator<Item = UdpExit<'_>> {
		self.exits
			.iter()
			.enumerate()
			.filter_map(|(i, exit)| match &exit.kind {
				Kind::Direct => Some((i, None, &exit.stats)),
				Kind::Socks(p) if p.https_relay.is_none() => Some((i, Some(p), &exit.stats)),
				_ => None,
			})
	}
	pub(crate) async fn turn_association(
		&self,
		index: usize,
		proxy: &Proxy,
		deadline: tokio::time::Instant,
	) -> Result<crate::turn::udp::Association> {
		let exit = &self.exits[index];
		let relay = proxy.turn_relay.as_deref().context("missing turnRelay")?;
		let generation = exit.resolver.generation();
		let connected = timeout_at(deadline, relay.socks_connection(exit.pinned))
			.await
			.context("TURN UDP connection timed out")
			.and_then(|r| r);
		let conn = exit.connection_result(generation, connected)?;
		timeout_at(
			deadline,
			crate::turn::udp::associate(conn, proxy.auth.as_ref()),
		)
		.await
		.context("TURN UDP association timed out")?
	}
	pub(crate) async fn udp_control(
		&self,
		index: usize,
		proxy: &Proxy,
		deadline: tokio::time::Instant,
	) -> Result<TcpStream> {
		ensure!(
			proxy.https_relay.is_none() && proxy.turn_relay.is_none(),
			"direct UDP control requires a plain SOCKS5 upstream"
		);
		self.exits[index]
			.proxy_socket(&proxy.address, None, None, deadline)
			.await?
			.tcp()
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
		self.connect_inner(host, port, purpose, None).await
	}

	pub async fn connect(&self, host: &str, port: u16) -> Result<BoxIo> {
		self.connect_inner(host, port, Purpose::Proxy, None).await
	}
	async fn connect_inner(
		&self,
		host: &str,
		port: u16,
		purpose: Purpose<'_>,
		secure: Option<&TlsConnector>,
	) -> Result<BoxIo> {
		ensure!(port > 0 && !host.is_empty(), "invalid address");
		let mut last = None;
		for (i, exit) in self.exits.iter().enumerate() {
			if self.in_backoff(i) {
				continue;
			}
			let mut result = exit.connect(host, port, purpose, secure).await;
			// Запросы к Bot API, за списками и GeoIP не должны скрывать ошибки клиентов.
			if self.metrics.enabled
				&& matches!(
					purpose,
					Purpose::Proxy
						| Purpose::Fallback(_)
						| Purpose::Mirror
						| Purpose::Repository(_)
				) {
				exit.stats.record(result.is_ok());
				result = result.map(|io| exit.stats.measure(io));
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
	pub(crate) async fn agent_socket(
		&self,
		url: &Url,
		connector: &TlsConnector,
		wake_ssh: bool,
	) -> Result<Option<BoxIo>> {
		let (host, port) = https_target(url)?;
		let mut last = None;
		for (i, exit) in self.exits.iter().enumerate() {
			if self.in_backoff(i) {
				continue;
			}
			// Статус прокси и DoH после обмена с Hub не меняют маршрут запросов приложений.
			// Временный выход разделяет с пользовательским только сам пул SSH.
			let kind = match &exit.kind {
				Kind::Ssh(pool) if !wake_ssh => {
					let Some(pool) = pool.passive() else {
						return Ok(None);
					};
					Kind::Ssh(pool)
				}
				kind => kind.clone(),
			};
			let route = Exit {
				pinned: exit.pinned,
				name: exit.name.clone(),
				hash: exit.hash,
				lifetime: exit.lifetime.clone(),
				mode: exit.mode,
				resolver: exit.resolver.isolated(),
				stats: Default::default(),
				kind,
				retry: Mutex::default(),
			};
			// Адрес задаётся в конфигурации, в том числе loopback на стороне SSH.
			match route
				.connect(host, port, Purpose::Proxy, Some(connector))
				.await
			{
				Ok(io) => return Ok(Some(io)),
				Err(err) => last = Some(err),
			}
		}
		Err(last.unwrap_or_else(|| anyhow::anyhow!("no Hub route")))
	}

	pub async fn telegram_socket(&self, url: &Url) -> Result<BoxIo> {
		let (host, port) = https_target(url)?;
		self.connect_inner(host, port, Purpose::Telegram, Some(default_tls()))
			.await
	}
	pub async fn mirror_socket(&self, url: &Url) -> Result<BoxIo> {
		let (host, port) = https_target(url)?;
		self.connect_inner(host, port, Purpose::Mirror, Some(default_tls()))
			.await
	}
	pub(crate) async fn repository_socket(
		&self,
		url: &Url,
		ips: &[ipnet::IpNet],
		connector: &TlsConnector,
	) -> Result<BoxIo> {
		let (host, port) = https_target(url)?;
		let purpose = if ips.is_empty() {
			Purpose::Mirror
		} else {
			Purpose::Repository(ips)
		};
		self.connect_inner(host, port, purpose, Some(connector))
			.await
	}
	pub async fn smart_https(&self, url: &Url) -> Result<BoxIo> {
		let (host, port) = https_target(url)?;
		self.connect_inner(host, port, Purpose::Smart(&[]), Some(default_tls()))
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
			let mut result = async {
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
				result = result.map(|(ips, ip, i, io)| (ips, ip, i, exit.stats.measure(io)));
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
					Mode::Auto if !self.smart && !e.use_doh(self.diagnostic) => t(
						"auto (системный DNS или разрешение на выходе)",
						"auto (system DNS or upstream resolution)",
						"auto（系统 DNS 或出站解析）",
					)
					.to_string(),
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
	pub(crate) fn recover(&self) {
		for exit in &self.exits {
			exit.resolver.recover();
			*exit.retry.lock().unwrap() = None;
			let relay = match &exit.kind {
				Kind::Ssh(pool) => {
					pool.recover();
					None
				}
				Kind::Http(p, _) | Kind::Socks(p) => p.turn_relay.as_deref(),
				Kind::Vless(v) => v.turn_relay.as_deref(),
				Kind::Direct => None,
			};
			if let Some(relay) = relay {
				relay.recover();
			}
		}
	}
	pub fn reconnect_ssh(&self, index: usize) -> Result<()> {
		let Some(Kind::Ssh(pool)) = self.exits.get(index).map(|e| &e.kind) else {
			anyhow::bail!("unknown SSH upstream")
		};
		pool.reconnect();
		Ok(())
	}
	pub async fn forward_dns(&self, message: &hickory_proto::op::Message) -> Result<Vec<u8>> {
		doh::validate_query(message)?;
		let mut last = None;
		for (i, exit) in self.exits.iter().enumerate() {
			if exit.mode == Mode::System || self.in_backoff(i) {
				continue;
			}
			match timeout(CONNECT_TIMEOUT, exit.resolver.forward(exit, message))
				.await
				.context("DNS forwarding timeout")
				.and_then(|r| r)
			{
				Ok(reply) => return Ok(reply),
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
				Purpose::Repository(_) => false,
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
		} else if let Purpose::Repository(allowed) = purpose {
			// Явный список сужает набор разрешённых адресов именно этого источника.
			ensure!(
				ips.iter().all(|ip| {
					let ip = ip.to_canonical();
					!ip.is_unspecified()
						&& !ip.is_multicast()
						&& allowed.iter().any(|net| net.contains(&ip))
				}),
				"destination outside allowedIps"
			);
			prefer_both_families(&mut ips);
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
		secure: Option<&TlsConnector>,
	) -> Result<BoxIo> {
		let dial = |target: String| async move {
			let io = self.dial(&target, port).await?;
			if let Some(connector) = secure {
				tls_with(io, host, connector).await
			} else {
				Ok(io)
			}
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
#[cfg(unix)]
fn local_addresses(active_only: bool) -> Result<impl Iterator<Item = IpAddr>> {
	use nix::net::if_::InterfaceFlags;
	Ok(nix::ifaddrs::getifaddrs()?.filter_map(move |entry| {
		if active_only
			&& !entry
				.flags
				.contains(InterfaceFlags::IFF_UP | InterfaceFlags::IFF_RUNNING)
		{
			return None;
		}
		let addr = entry.address?;
		if let Some(v4) = addr.as_sockaddr_in() {
			Some(IpAddr::V4(v4.ip()))
		} else {
			addr.as_sockaddr_in6()
				.map(|v6| IpAddr::V6(v6.ip()).to_canonical())
		}
	}))
}

#[cfg(windows)]
fn local_addresses(active_only: bool) -> Result<impl Iterator<Item = IpAddr>> {
	let interfaces = ipconfig::get_adapters()?;
	let mut addresses = Vec::new();
	for interface in interfaces {
		if active_only && interface.oper_status() != ipconfig::OperStatus::IfOperStatusUp {
			continue;
		}
		addresses.extend(interface.ip_addresses().iter().map(IpAddr::to_canonical));
	}
	Ok(addresses.into_iter())
}

pub fn network_signature() -> Result<Vec<IpAddr>> {
	let mut addresses: Vec<_> = local_addresses(true)?
		.filter(|ip| !ip.is_loopback() && !ip.is_unspecified())
		.filter(|ip| match ip {
			IpAddr::V4(v4) => !v4.is_link_local(),
			IpAddr::V6(v6) => !v6.is_unicast_link_local(),
		})
		.collect();
	addresses.sort_unstable();
	addresses.dedup();
	Ok(addresses)
}

pub(crate) fn check_forward_target(listen: SocketAddr, ips: &[IpAddr]) -> Result<()> {
	ensure!(
		!points_to_listener(listen, ips)?,
		"REALITY target points to own listener"
	);
	Ok(())
}

pub(crate) fn points_to_listener(listen: SocketAddr, ips: &[IpAddr]) -> Result<bool> {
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
			|| local_addresses(false)?
				.any(|local| candidates.clone().any(|candidate| candidate == local))
	} else {
		candidates
			.clone()
			.any(|ip| ip == bound || (ip.is_unspecified() && bound.is_loopback()))
	};
	Ok(same)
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
	#[test]
	fn recovery_resets_proxy_backoff_for_every_exit() -> Result<()> {
		let network = Network::new(
			vec![Upstream::Direct, Upstream::Direct],
			false,
			false,
			false,
			&Dns::default(),
		)?;
		for exit in &network.exits {
			*exit.retry.lock().unwrap() = Some(Instant::now() + Duration::from_secs(5));
		}
		assert!(network.in_backoff(0));
		network.recover();
		assert!(!network.backoff_active(0) && !network.backoff_active(1));
		Ok(())
	}

	#[tokio::test]
	async fn mirror_and_doctor_use_the_same_resolver_through_the_proxy() -> Result<()> {
		use tokio::io::{AsyncBufReadExt, BufReader};
		let proxy = TcpListener::bind("127.0.0.1:0").await?;
		let config: Dns = noyalib::from_str("servers: [1.1.1.1]")?;
		let make = |m| {
			Network::new(
				vec![Upstream::Http(Proxy {
					https_relay: None,
					turn_relay: None,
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
						https_relay: None,
						turn_relay: None,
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
				https_relay: None,
				turn_relay: None,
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
		query.metadata.id = 0;
		let probe = async {
			assert!(net.forward_dns(&query).await.is_err());
			assert!(net.forward_dns(&query).await.is_err());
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
				https_relay: None,
				turn_relay: None,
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

#[cfg(test)]
pub(crate) mod relay_tests {
	use super::*;
	use std::path::{Path, PathBuf};
	use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
	use tokio_rustls::{
		TlsAcceptor,
		rustls::{ServerConfig, pki_types::PrivatePkcs8KeyDer},
	};

	pub(crate) struct Relay {
		pub socket: TcpListener,
		pub yaml: String,
		ca: PathBuf,
		tls: TlsAcceptor,
	}

	async fn connect_request(io: &mut BoxIo, target: &str, user: &str, status: u16) -> Result<()> {
		let mut reader = BufReader::new(&mut *io);
		let mut line = String::new();
		reader.read_line(&mut line).await?;
		assert_eq!(line, format!("CONNECT {target} HTTP/1.1\r\n"));
		let mut headers = Vec::new();
		loop {
			line.clear();
			ensure!(reader.read_line(&mut line).await? > 0);
			if line == "\r\n" {
				break;
			}
			headers.push(line.trim().to_owned());
		}
		headers.sort();
		let token = STANDARD.encode(format!("{user}:test"));
		assert_eq!(
			headers,
			[
				format!("host: {target}"),
				format!("proxy-authorization: Basic {token}")
			]
		);
		io.write_all(format!("HTTP/1.1 {status} Status\r\n\r\n").as_bytes())
			.await?;
		io.flush().await?;
		Ok(())
	}

	impl Relay {
		pub async fn new(root: &Path) -> Result<Self> {
			let socket = TcpListener::bind("127.0.0.1:0").await?;
			let cert = rcgen::generate_simple_self_signed(vec![
				"edge.invalid".into(),
				"proxy.invalid".into(),
			])?;
			let ca = root.join("relay.pem");
			std::fs::write(&ca, cert.cert.pem())?;
			let tls = TlsAcceptor::from(Arc::new(
				ServerConfig::builder_with_provider(crate::provider())
					.with_safe_default_protocol_versions()?
					.with_no_client_auth()
					.with_single_cert(
						vec![cert.cert.der().clone()],
						PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()).into(),
					)?,
			));
			let yaml = format!(
				"{{address: 'edge.invalid:{}', ip: 127.0.0.1, caFile: '{}', auth: {{username: edge, password: test}}}}",
				socket.local_addr()?.port(),
				ca.display()
			);
			Ok(Self {
				socket,
				yaml,
				ca,
				tls,
			})
		}

		pub async fn accept(&self, destination: &str, status: u16) -> Result<BoxIo> {
			let io = self.tls.accept(self.socket.accept().await?.0).await?;
			assert_eq!(io.get_ref().1.server_name(), Some("edge.invalid"));
			let mut io: BoxIo = Box::new(io);
			connect_request(&mut io, destination, "edge", status).await?;
			Ok(io)
		}
	}

	fn network(proxy: &str, relay: &str) -> Result<Arc<Network>> {
		let doc = noyalib::from_str(&format!(
			"socks: {{listen: '127.0.0.1:1080'}}\nupstreams: [{{type: {proxy}, httpsRelay: {relay}}}]"
		))?;
		crate::prepare(&mut crate::config::parse(&doc)?)
	}

	#[tokio::test]
	async fn https_relay_keeps_proxy_names_and_credentials_separate() -> Result<()> {
		check_relay_proxies(false).await
	}

	#[tokio::test]
	async fn turn_relay_keeps_proxy_names_and_credentials_separate() -> Result<()> {
		check_relay_proxies(true).await
	}

	async fn check_relay_proxies(use_turn: bool) -> Result<()> {
		let dir = tempfile::tempdir()?;
		let relay = Relay::new(dir.path()).await?;
		let turn = if use_turn {
			Some(crate::turn::tests::Fixture::new("tcp", relay.socket.local_addr()?).await?)
		} else {
			None
		};
		for protocol in ["http", "https", "socks5", "vless"] {
			let origin = "proxy.invalid:1080";
			let mut proxy = format!("{protocol}, address: '{origin}'");
			if matches!(protocol, "http" | "https") {
				proxy.push_str(", auth: {username: proxy, password: test}");
			}
			if matches!(protocol, "https" | "vless") {
				proxy.push_str(&format!(", caFile: '{}'", relay.ca.display()));
			}
			if protocol == "vless" {
				proxy.push_str(", uuid: 11111111-1111-1111-1111-111111111111");
			}
			let net = if let Some(turn) = &turn {
				let doc = noyalib::from_str(&format!(
					"socks: {{listen: '127.0.0.1:1080'}}\nupstreams: [{{type: {proxy}, turnRelay: {}}}]",
					turn.relay
				))?;
				crate::prepare(&mut crate::config::parse(&doc)?)?
			} else {
				network(&proxy, &relay.yaml)?
			};
			assert_eq!(
				net.udp_exits().next().is_some(),
				use_turn && protocol == "socks5"
			);
			let client = async {
				let mut io = net.connect("target.invalid", 443).await?;
				io.write_u8(42).await?;
				io.flush().await?;
				assert_eq!(io.read_u8().await?, 17);
				Ok::<_, anyhow::Error>(())
			};
			let server = async {
				let mut io: BoxIo = if use_turn {
					Box::new(relay.socket.accept().await?.0)
				} else {
					relay.accept(origin, 200).await?
				};
				if matches!(protocol, "https" | "vless") {
					let tls = relay.tls.accept(io).await?;
					assert_eq!(tls.get_ref().1.server_name(), Some("proxy.invalid"));
					io = Box::new(tls);
				}
				match protocol {
					"http" | "https" => {
						connect_request(&mut io, "target.invalid:443", "proxy", 200).await?
					}
					"socks5" => {
						let mut hello = [0; 3];
						io.read_exact(&mut hello).await?;
						assert_eq!(hello, [5, 1, 0]);
						io.write_all(&[5, 0]).await?;
						io.flush().await?;
						let mut request = [0; 21];
						io.read_exact(&mut request).await?;
						assert_eq!(&request, b"\x05\x01\x00\x03\x0etarget.invalid\x01\xbb");
						io.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0]).await?;
					}
					_ => {
						let mut request = [0; 37];
						io.read_exact(&mut request).await?;
						assert_eq!(request[0], 0);
						assert_eq!(&request[1..17], &[0x11; 16]);
						assert_eq!(&request[17..], b"\x00\x01\x01\xbb\x02\x0etarget.invalid");
						io.write_all(&[0, 0]).await?;
					}
				}
				io.flush().await?;
				assert_eq!(io.read_u8().await?, 42);
				io.write_u8(17).await?;
				io.flush().await?;
				Ok::<_, anyhow::Error>(())
			};
			timeout(Duration::from_secs(5), async {
				tokio::try_join!(client, server)
			})
			.await??;
		}
		if let Some(turn) = turn {
			turn.stop().await?;
		}
		Ok(())
	}

	#[tokio::test]
	async fn https_relay_fails_over_only_to_an_explicit_backup() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let relay = Relay::new(dir.path()).await?;
		let target = TcpListener::bind("127.0.0.1:0").await?;
		let doc = noyalib::from_str(&format!(
			"listeners:
 - {{type: mixed, listen: '127.0.0.1:1080', name: apps, udp: true, via: [proxy, backup]}}
upstreams:
 - {{type: socks5, name: proxy, address: 'origin.invalid:1080', httpsRelay: {}}}
 - {{type: direct, name: backup}}",
			relay.yaml
		))?;
		let net = crate::prepare(&mut crate::config::parse(&doc)?)?;
		assert_eq!(net.udp_exits().map(|(i, _, _)| i).collect::<Vec<_>>(), [1]);
		timeout(Duration::from_secs(5), async {
			let (client, relay) = tokio::join!(
				net.connect("127.0.0.1", target.local_addr()?.port()),
				relay.accept("origin.invalid:1080", 503)
			);
			drop(relay?);
			let mut client = client?;
			let (mut peer, _) = target.accept().await?;
			client.write_u8(42).await?;
			assert_eq!(peer.read_u8().await?, 42);
			assert!(net.in_backoff(0));
			net.recover();
			assert!(!net.in_backoff(0));
			Ok::<_, anyhow::Error>(())
		})
		.await?
	}

	#[tokio::test]
	async fn https_relay_failures_never_retry_the_origin_directly() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let relay = Relay::new(dir.path()).await?;
		let origin = TcpListener::bind("127.0.0.1:0").await?;
		let addr = origin.local_addr()?.to_string();
		let proxy = format!("http, address: '{addr}'");
		let check = async {
			for yaml in [
				relay.yaml.replace("edge.invalid", "wrong.invalid"),
				relay
					.yaml
					.replace(&format!(", caFile: '{}'", relay.ca.display()), ""),
			] {
				let net = network(&proxy, &yaml)?;
				let server = async {
					assert!(
						relay
							.tls
							.accept(relay.socket.accept().await?.0)
							.await
							.is_err()
					);
					Ok::<_, anyhow::Error>(())
				};
				let (result, server) = tokio::join!(net.connect("target.invalid", 443), server);
				server?;
				assert!(result.is_err() && net.backoff_active(0));
			}
			let net = network(&proxy, &relay.yaml)?;
			assert!(
				net.mirror_socket(&Url::parse("https://127.0.0.1/")?)
					.await
					.is_err()
			);
			let url = Url::parse("https://target.invalid/")?;
			let (probe, reply) = tokio::join!(net.probes(&url), relay.accept(&addr, 407));
			drop(reply?);
			let probes = probe?;
			let error = probes[0].response.as_ref().unwrap_err();
			assert!(format!("{error:#}").contains("407"));
			assert!(net.backoff_active(0));
			net.recover();
			let (result, reply) =
				tokio::join!(net.connect("target.invalid", 443), relay.accept(&addr, 502));
			drop(reply?);
			assert!(result.is_err() && net.backoff_active(0));
			Ok::<_, anyhow::Error>(())
		};
		tokio::select! {
			biased;
			_ = origin.accept() => panic!("direct connection to origin"),
			result = timeout(Duration::from_secs(5), check) => result?,
		}
	}
}

#[cfg(test)]
mod agent_tests {
	use super::*;

	#[tokio::test]
	async fn agent_cannot_bypass_tls_or_change_the_application_route() -> Result<()> {
		let listener = TcpListener::bind("127.0.0.1:0").await?;
		let address = listener.local_addr()?.to_string();
		drop(listener);
		let network = Network::new(
			vec![
				Upstream::Http(Proxy {
					address,
					https_relay: None,
					turn_relay: None,
					ca_file: None,
					auth: None,
				}),
				Upstream::Direct,
			],
			true,
			false,
			false,
			&Default::default(),
		)?;
		for target in [
			"http://hub.example.org/",
			"https://guest:fixture@hub.example.org/",
			"https://127.0.0.1:0/",
		] {
			assert!(
				network
					.agent_socket(&Url::parse(target)?, default_tls(), true)
					.await
					.is_err()
			);
		}
		let hub = TcpListener::bind("127.0.0.1:0").await?;
		let url = Url::parse(&format!("https://{}", hub.local_addr()?))?;
		let probe = network.agent_socket(&url, default_tls(), true);
		let drop_handshake = async { drop(hub.accept().await.unwrap()) };
		let (result, _) = timeout(Duration::from_secs(2), async {
			tokio::join!(probe, drop_handshake)
		})
		.await?;
		assert!(result.is_err());
		assert!(!network.in_backoff(0));
		let data = crate::metrics::snapshot(&network, None);
		for up in &data.upstreams {
			assert_eq!((up.traffic.total, up.traffic.errors), (0, 0));
			assert_eq!(up.status, "idle");
		}
		Ok(())
	}
}
