use crate::{
	BoxIo,
	config::{Login, Proxy, Upstream, authority},
	ssh,
};
use anyhow::{Context, Result, bail, ensure};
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
	pub stop: tokio_util::sync::CancellationToken,
	pub active: tokio_util::task::TaskTracker,
}

pub struct Network {
	pub metrics: Arc<crate::metrics::Metrics>,
	exits: Vec<Exit>,
	pub shutdown: Shutdown,
}
struct Exit {
	stats: crate::metrics::Upstream,
	kind: Kind,
	retry: Mutex<Option<Instant>>,
}
enum Kind {
	Direct,
	Ssh(ssh::Pool),
	Socks(Proxy),
	Http(Proxy, bool),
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
pub async fn tls(io: BoxIo, host: &str) -> Result<BoxIo> {
	static CLIENT: LazyLock<TlsConnector> = LazyLock::new(|| {
		let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
		TlsConnector::from(Arc::new(
			ClientConfig::builder_with_provider(crate::provider())
				.with_safe_default_protocol_versions()
				.unwrap()
				.with_root_certificates(roots)
				.with_no_client_auth(),
		))
	});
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
	secure: bool,
	host: &str,
	port: u16,
) -> Result<BoxIo> {
	let mut io: BoxIo = Box::new(socket);
	if secure {
		io = tls(io, &authority(&p.address)?.0).await?;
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
	async fn dial(&self, host: &str, port: u16) -> Result<BoxIo> {
		let proxy = match &self.kind {
			Kind::Direct => {
				return Ok(Box::new(
					timeout(CONNECT_TIMEOUT, TcpStream::connect((host, port))).await??,
				));
			}
			Kind::Ssh(pool) => return pool.connect(host, port).await,
			Kind::Http(p, _) | Kind::Socks(p) => p,
		};
		let deadline = tokio::time::Instant::now() + CONNECT_TIMEOUT;
		// Только сбой соединения с самим прокси влияет на маршруты к другим целям.
		let socket = timeout_at(deadline, TcpStream::connect(&proxy.address))
			.await
			.context("proxy connection timed out")
			.and_then(|r| r.map_err(Into::into));
		*self.retry.lock().unwrap() = socket
			.is_err()
			.then(|| Instant::now() + Duration::from_secs(5));
		let socket = socket?;
		timeout_at(deadline, async {
			if let Kind::Http(_, secure) = &self.kind {
				return via_http(socket, proxy, *secure, host, port).await;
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
	pub fn new(list: Vec<Upstream>, export_metrics: bool) -> Result<Arc<Self>> {
		let mut out = Vec::new();
		let shutdown = Shutdown::default();
		for upstream in list {
			let kind = match upstream {
				Upstream::Direct => Kind::Direct,
				Upstream::Ssh(s) => Kind::Ssh(ssh::Pool::new(*s, shutdown.clone())?),
				Upstream::Http(p) => Kind::Http(p, false),
				Upstream::Https(p) => Kind::Http(p, true),
				Upstream::Socks5(p) => Kind::Socks(p),
			};
			out.push(Exit {
				stats: Default::default(),
				kind,
				retry: Mutex::new(None),
			});
		}
		Ok(Arc::new(Self {
			metrics: Arc::new(crate::metrics::Metrics::new(export_metrics)),
			exits: out,
			shutdown,
		}))
	}
	pub fn upstream_stats(
		&self,
	) -> impl Iterator<Item = (&'static str, &crate::metrics::Upstream, Option<&ssh::Pool>)> {
		self.exits.iter().map(|exit| match &exit.kind {
			Kind::Direct => ("direct", &exit.stats, None),
			Kind::Socks(_) => ("socks5", &exit.stats, None),
			Kind::Http(_, secure) => (if *secure { "https" } else { "http" }, &exit.stats, None),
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
	pub fn udp_exits(&self) -> impl Iterator<Item = (Option<&Proxy>, &crate::metrics::Upstream)> {
		self.exits.iter().filter_map(|exit| match &exit.kind {
			Kind::Direct => Some((None, &exit.stats)),
			Kind::Socks(p) => Some((Some(p), &exit.stats)),
			_ => None,
		})
	}
	pub fn start(&self) {
		for exit in &self.exits {
			if let Kind::Ssh(pool) = &exit.kind {
				pool.start();
			}
		}
	}
	pub async fn connect(&self, host: &str, port: u16) -> Result<BoxIo> {
		self.connect_inner(host, port, None).await
	}
	async fn connect_inner(
		&self,
		host: &str,
		port: u16,
		server_name: Option<&str>,
	) -> Result<BoxIo> {
		ensure!(port > 0 && !host.is_empty(), "invalid address");
		let mut last = None;
		for (i, exit) in self.exits.iter().enumerate() {
			if self.in_backoff(i) {
				continue;
			}
			let result = exit.dial(host, port).await;
			let result = match (result, server_name) {
				(Ok(io), Some(name)) => tls(io, name).await,
				(result, _) => result,
			};
			if self.metrics.enabled {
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
	pub async fn mirror_socket(&self, url: &Url) -> Result<BoxIo> {
		ensure!(
			url.scheme() == "https" && url.username().is_empty() && url.password().is_none(),
			"HTTPS without credentials required"
		);
		let host = url
			.host_str()
			.context("missing host")?
			.trim_matches(['[', ']']);
		let port = url.port_or_known_default().context("missing port")?;
		// Закрепляем проверенный IP для соединения, сохраняя исходное имя для TLS и Host.
		let ips = timeout(CONNECT_TIMEOUT, async {
			match tokio::net::lookup_host((host, port)).await {
				Ok(list) => Ok(list),
				Err(first) => {
					tracing::debug!(host, "DNS lookup failed, retrying");
					tokio::time::sleep(Duration::from_millis(250)).await;
					tokio::net::lookup_host((host, port))
						.await
						.map_err(|_| first)
				}
			}
		})
		.await??
		.collect::<Vec<_>>();
		ensure!(
			!ips.is_empty() && ips.iter().all(|ip| public(ip.ip())),
			"non-public mirror address"
		);
		let mut ips = ips;
		ips.sort_by_key(SocketAddr::is_ipv6);
		for addr in ips.into_iter().take(3) {
			if let Ok(io) = self
				.connect_inner(&addr.ip().to_string(), port, Some(host))
				.await
			{
				return Ok(io);
			}
		}
		bail!("no reachable address")
	}
}
fn public(ip: IpAddr) -> bool {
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

impl Network {
	pub async fn doctor(&self, url: &Url) -> Result<()> {
		let host = url
			.host_str()
			.context("missing host")?
			.trim_matches(['[', ']']);
		let port = url.port_or_known_default().context("missing port")?;
		ensure!(
			url.scheme() == "https" && !self.exits.is_empty(),
			"doctor requires an HTTPS URL and upstreams"
		);
		let mut failed = false;
		for (i, e) in self.exits.iter().enumerate() {
			let check = async {
				let stream = e.dial(host, port).await?;
				let conn = tls(stream, host).await?;
				let req = Request::head(&url[url::Position::BeforePath..url::Position::AfterQuery])
					.header(
						"Host",
						&url[url::Position::BeforeHost..url::Position::AfterPort],
					)
					.body(Body::empty())?;
				Ok::<_, anyhow::Error>(exchange(conn, req).await?.status())
			};
			match timeout(Duration::from_secs(30), check).await {
				Ok(Ok(s)) => {
					println!("upstream {} -> {host}: TLS OK, HTTP {s}", i + 1);
					failed |= s.is_server_error();
				}
				Ok(Err(e)) => {
					eprintln!("upstream {} -> {host}: {e}", i + 1);
					failed = true
				}
				Err(_) => {
					eprintln!("upstream {} -> {host}: timeout", i + 1);
					failed = true
				}
			}
		}
		ensure!(!failed, "one or more checks failed");
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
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
}
