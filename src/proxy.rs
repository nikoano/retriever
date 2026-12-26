use crate::metrics::Service;
use crate::{
	BoxIo,
	config::{Listener, Login, Tls, Tunnel, authority},
	mirror::Gateway,
	net::{self, CONNECT_TIMEOUT, Network},
};
use anyhow::{Context, Result, bail, ensure};
use axum::body::Body;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_util::StreamExt;
use hyper::{Method, Request, Response, StatusCode, body::Incoming, header, service::service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};
use sha2::{Digest, Sha256};
use std::{
	convert::Infallible,
	io,
	net::{IpAddr, SocketAddr},
	path::PathBuf,
	sync::Arc,
};
use tokio::{
	io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional},
	net::{TcpListener, TcpStream},
	time::timeout,
};
use tokio_rustls::{
	LazyConfigAcceptor,
	rustls::{
		ServerConfig,
		pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
	},
};
use tokio_rustls_acme::{AcmeAcceptor, AcmeConfig, CertCache, caches::DirCache};

mod site;
mod udp;

pub use site::Site;

pub type Reply = Response<Body>;
pub fn error(code: StatusCode) -> Reply {
	let mut r = Response::new(Body::from(code.to_string()));
	*r.status_mut() = code;
	r
}

pub fn tls_check(cfg: &Tls) -> Result<Option<ServerConfig>> {
	match cfg {
		Tls::Manual { cert, key } => {
			let chain = CertificateDer::pem_file_iter(cert)?.collect::<Result<Vec<_>, _>>()?;
			let key = PrivateKeyDer::pem_file_iter(key)?
				.next()
				.transpose()?
				.context("missing TLS key")?;
			Ok(Some(
				ServerConfig::builder_with_provider(crate::provider())
					.with_safe_default_protocol_versions()?
					.with_no_client_auth()
					.with_single_cert(chain, key)?,
			))
		}
		Tls::Auto { domain, .. } => {
			ensure!(
				domain.contains('.') && matches!(url::Host::parse(domain)?, url::Host::Domain(_)),
				"invalid ACME domain"
			);
			Ok(None)
		}
		Tls::Off => Ok(None),
	}
}

pub(crate) struct CertificateCache(pub(crate) PathBuf);

#[async_trait::async_trait]
impl CertCache for CertificateCache {
	type EC = io::Error;

	async fn load_cert(&self, domains: &[String], url: &str) -> io::Result<Option<Vec<u8>>> {
		let current = DirCache::new(&self.0).load_cert(domains, url).await?;
		let (None, [domain]) = (&current, domains) else {
			return Ok(current);
		};

		// rustls-acme 0.16 записывал число доменов и длины полей в формате LEB128.
		let mut hash = Sha256::new();
		hash.update([1]);
		for field in [domain.as_str(), url, "ecdsa-p384"] {
			let mut len = field.len();
			while len >= 128 {
				hash.update([len as u8 | 0x80]);
				len >>= 7;
			}
			hash.update([len as u8]);
			hash.update(field);
		}
		let name = format!("cached_cert_{}", URL_SAFE_NO_PAD.encode(hash.finalize()));
		match tokio::fs::read(self.0.join(name)).await {
			Ok(pem) => Ok(Some(pem)),
			Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
			Err(e) => Err(e),
		}
	}

	async fn store_cert(&self, domains: &[String], url: &str, pem: &[u8]) -> io::Result<()> {
		DirCache::new(&self.0).store_cert(domains, url, pem).await
	}
}

#[derive(Clone, Default)]
pub(crate) struct Accept {
	normal: Option<Arc<ServerConfig>>,
	challenge: Option<AcmeAcceptor>,
}
impl Accept {
	pub(crate) fn new(cfg: &Tls) -> Result<Self> {
		if let Tls::Auto {
			domain,
			directory,
			staging,
		} = cfg
		{
			let config =
				AcmeConfig::new([domain.to_ascii_lowercase()]).directory_lets_encrypt(!staging);
			Self::acme(config, directory)
		} else {
			Ok(Self {
				normal: tls_check(cfg)?.map(Arc::new),
				challenge: None,
			})
		}
	}

	fn acme(config: AcmeConfig<Infallible>, directory: &std::path::Path) -> Result<Self> {
		use std::os::unix::fs::DirBuilderExt;
		std::fs::DirBuilder::new()
			.recursive(true)
			.mode(0o700)
			.create(directory)?;
		let mut state = config
			.cache_compose(
				CertificateCache(directory.to_owned()),
				DirCache::new(directory.to_owned()),
			)
			.state();
		let normal = ServerConfig::builder_with_provider(state.crypto_provider())
			.with_safe_default_protocol_versions()?
			.with_no_client_auth()
			.with_cert_resolver(state.resolver());
		let challenge = state.acceptor();
		tokio::spawn(async move {
			while let Some(event) = state.next().await {
				if let Err(e) = event {
					tracing::warn!("ACME: {e:?}");
				}
			}
		});
		Ok(Self {
			normal: Some(Arc::new(normal)),
			challenge: Some(challenge),
		})
	}

	pub(crate) fn with_alpn(mut self, protocols: &[&[u8]]) -> Self {
		if let Some(config) = &mut self.normal {
			Arc::make_mut(config).alpn_protocols = protocols.iter().map(|p| p.to_vec()).collect();
		}
		self
	}

	pub(crate) async fn vision(
		self,
		socket: TcpStream,
	) -> Result<Option<beam_core::tls::TlsStream>> {
		let cfg = self.normal.context("TLS required for Vision")?;
		let (socket, conn) = if let Some(challenge) = self.challenge {
			let Some(start) = challenge.accept(socket).await? else {
				return Ok(None);
			};
			(
				start.io,
				start
					.accepted
					.into_connection(cfg)
					.map_err(|(err, _)| err)?,
			)
		} else {
			(socket, tokio_rustls::rustls::ServerConnection::new(cfg)?)
		};
		Ok(Some(
			beam_core::tls::TlsStream::accept(socket, conn, Vec::new()).await?,
		))
	}

	pub(crate) async fn accept(self, io: impl crate::Io + 'static) -> Result<Option<BoxIo>> {
		let Some(cfg) = self.normal else {
			return Ok(Some(Box::new(io)));
		};
		let start = if let Some(challenge) = self.challenge {
			let Some(start) = challenge.accept(io).await? else {
				return Ok(None);
			};
			start
		} else {
			LazyConfigAcceptor::new(Default::default(), io).await?
		};
		Ok(Some(Box::new(start.into_stream(cfg).await?)))
	}
}

pub enum App {
	Metrics(Option<Login>, Option<Arc<crate::cache::Cache>>),
	Mirror(Gateway),
	Http(Option<Login>, Option<Site>),
	Vless(crate::vless::Server),
	Socks(Option<Login>, bool),
	Tunnel(String, u16),
}
pub async fn listener(addr: SocketAddr, tls: Tls, app: App, net: Arc<Network>) -> Result<()> {
	let socket = TcpListener::bind(addr)
		.await
		.with_context(|| format!("bind {addr}"))?;
	let accept = Accept::new(&tls)?;
	let service = match &app {
		App::Metrics(..) => None,
		App::Http(..) => Some(Service::Http),
		App::Vless(_) => Some(Service::Vless),
		App::Mirror(_) => Some(Service::Mirror),
		App::Tunnel(..) => Some(Service::Tunnel),
		App::Socks(..) => Some(Service::Socks),
	}
	.filter(|_| net.metrics.enabled);
	let app = Arc::new(app);
	let permits = Arc::new(tokio::sync::Semaphore::new(4096));
	tracing::info!("listening on {addr}");
	net.shutdown.ready().await;
	loop {
		let (io, slot) = tokio::select! {
			biased;
			_ = net.shutdown.stop.cancelled() => return Ok(()),
			result = async {
				let slot = permits.clone().acquire_owned().await?;
				let (io, _) = net::accept_tcp(&socket).await?;
				Ok::<_, anyhow::Error>((io, slot))
			} => result?,
		};
		let app = app.clone();
		let net = net.clone();
		let accept = accept.clone();
		net.shutdown.active.clone().spawn(async move {
			let slot = Arc::new(slot);
			let endpoints = if matches!(app.as_ref(), App::Socks(_, true)) {
				udp::Endpoints::new(&io).ok()
			} else {
				None
			};
			let metrics = net.metrics.clone();
			let failed = if let App::Vless(v) = app.as_ref()
				&& v.advanced()
			{
				crate::vless::session(io, v, accept, net).await.is_err()
			} else {
				match timeout(CONNECT_TIMEOUT, accept.accept(io)).await {
					Ok(Ok(Some(io))) => {
						let stream: BoxIo = match service {
							Some(kind) => Box::new(metrics.measure(io, kind)),
							None => io,
						};
						serve(stream, app, net, slot, endpoints).await.is_err()
					}
					Ok(Ok(None)) => false,
					_ => true,
				}
			};
			if failed {
				if let Some(kind) = service {
					metrics.fail(kind);
				}
				tracing::debug!("client connection closed");
			}
		});
	}
}
pub(crate) async fn shared_mirror(
	io: BoxIo,
	app: Arc<App>,
	net: Arc<Network>,
	slot: Arc<tokio::sync::OwnedSemaphorePermit>,
) -> Result<()> {
	let metrics = net.metrics.clone();
	let stream: BoxIo = if metrics.enabled {
		Box::new(metrics.measure(io, Service::Mirror))
	} else {
		io
	};
	let result = serve(stream, app, net, slot, None).await;
	if result.is_err() && metrics.enabled {
		metrics.fail(Service::Mirror);
	}
	result
}

async fn serve(
	mut io: BoxIo,
	app: Arc<App>,
	net: Arc<Network>,
	slot: Arc<tokio::sync::OwnedSemaphorePermit>,
	endpoints: Option<udp::Endpoints>,
) -> Result<()> {
	match app.as_ref() {
		App::Vless(cfg) => return crate::vless::serve(io, cfg, net).await,
		App::Socks(auth, udp) => {
			let command =
				timeout(CONNECT_TIMEOUT, socks_request(&mut io, auth.as_ref(), *udp)).await??;
			let (host, port) = match command {
				SocksCommand::Connect(host, port) => (host, port),
				SocksCommand::Associate(hint) => {
					return udp::associate(io, endpoints.context("missing UDP peer")?, hint, &net)
						.await;
				}
			};
			let result = net.connect(&host, port).await;
			io.write_all(&[
				5,
				if result.is_ok() { 0 } else { 1 },
				0,
				1,
				0,
				0,
				0,
				0,
				0,
				0,
			])
			.await?;
			copy_bidirectional(&mut io, &mut result?).await?;
		}
		App::Tunnel(host, port) => {
			copy_bidirectional(&mut io, &mut net.connect(host, *port).await?).await?;
		}
		_ => {
			let stop = net.shutdown.stop.clone();
			let svc = service_fn(move |req: Request<Incoming>| {
				let slot = slot.clone();
				let app = app.clone();
				let net = net.clone();
				async move {
					let metrics = net.metrics.clone();
					let (service, result) = match app.as_ref() {
						App::Metrics(auth, cache) => {
							return Ok::<_, Infallible>(crate::metrics::serve(
								&req,
								&net,
								cache.as_deref(),
								auth.as_ref(),
							));
						}
						App::Http(auth, site) => (
							Service::Http,
							forward(req, auth.as_ref(), site.as_ref(), net, slot).await,
						),
						App::Mirror(gateway) => (Service::Mirror, gateway.serve(req, &net).await),
						_ => unreachable!(),
					};
					let r = result.unwrap_or_else(|_| error(StatusCode::BAD_GATEWAY));
					if metrics.enabled {
						metrics.response(service, r.status());
					}
					Ok::<_, Infallible>(r)
				}
			});
			let connection = hyper::server::conn::http1::Builder::new()
				.timer(TokioTimer::new())
				.header_read_timeout(CONNECT_TIMEOUT)
				.serve_connection(TokioIo::new(io), svc)
				.with_upgrades();
			tokio::pin!(connection);
			tokio::select! {
				result = &mut connection => result?,
				_ = stop.cancelled() => {
					connection.as_mut().graceful_shutdown();
					connection.await?;
				}
			}
		}
	}
	Ok(())
}

pub async fn socks(l: Listener, n: Arc<Network>) -> Result<()> {
	listener(l.listen, l.tls, App::Socks(l.auth, l.udp), n).await
}
pub async fn tunnel(t: Tunnel, n: Arc<Network>) -> Result<()> {
	let (h, p) = authority(&t.target)?;
	listener(t.listen, Tls::Off, App::Tunnel(h, p), n).await
}
async fn field(io: &mut BoxIo) -> Result<Vec<u8>> {
	let mut buf = vec![0; io.read_u8().await? as usize];
	io.read_exact(&mut buf).await?;
	Ok(buf)
}
enum SocksCommand {
	Connect(String, u16),
	Associate(SocketAddr),
}
async fn socks_request(io: &mut BoxIo, auth: Option<&Login>, udp: bool) -> Result<SocksCommand> {
	ensure!(io.read_u8().await? == 5, "only SOCKS5");
	let methods = field(io).await?;
	let method = if auth.is_some() { 2 } else { 0 };
	if !methods.contains(&method) {
		io.write_all(&[5, 255]).await?;
		bail!("no acceptable methods")
	}
	io.write_all(&[5, method]).await?;
	if let Some(a) = auth {
		ensure!(
			io.read_u8().await? == 1,
			"unsupported authentication version"
		);
		let u = field(io).await?;
		let p = field(io).await?;
		let valid = u == a.username.as_bytes()
			&& net::matches_secret(std::str::from_utf8(&p)?, &a.password);
		io.write_all(&[1, (!valid) as u8]).await?;
		ensure!(valid, "bad credentials");
	}
	let mut header = [0; 4];
	io.read_exact(&mut header).await?;
	let associate = udp && header[..3] == [5, 3, 0];
	if header[..3] != [5, 1, 0] && !associate {
		io.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
		bail!("unsupported SOCKS5 command")
	}
	let host = match header[3] {
		1 => IpAddr::from(io.read_u32().await?.to_be_bytes()).to_string(),
		4 => IpAddr::from(io.read_u128().await?.to_be_bytes()).to_string(),
		3 if !associate => String::from_utf8(field(io).await?)?,
		_ => {
			io.write_all(&[5, 8, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
			bail!("unsupported address type");
		}
	};
	let port = io.read_u16().await?;
	if associate {
		Ok(SocksCommand::Associate(SocketAddr::new(
			host.parse()?,
			port,
		)))
	} else {
		Ok(SocksCommand::Connect(host, port))
	}
}
fn strip(h: &mut header::HeaderMap) {
	let names: Vec<_> = h
		.get_all(header::CONNECTION)
		.iter()
		.flat_map(|v| v.as_bytes().split(|b| *b == b','))
		.filter_map(|name| header::HeaderName::from_bytes(name.trim_ascii()).ok())
		.collect();
	for name in names {
		h.remove(name);
	}
	for key in [
		"connection",
		"keep-alive",
		"proxy-connection",
		"proxy-authorization",
		"proxy-authenticate",
		"te",
		"trailer",
		"transfer-encoding",
		"upgrade",
	] {
		h.remove(key);
	}
}
async fn forward(
	mut req: Request<Incoming>,
	auth: Option<&Login>,
	site: Option<&Site>,
	net: Arc<Network>,
	slot: Arc<tokio::sync::OwnedSemaphorePermit>,
) -> Result<Reply> {
	if let Some(site) = site
		&& req.uri().scheme().is_none()
		&& req.uri().authority().is_none()
		&& req.uri().path().starts_with('/')
	{
		return site.serve(req.method(), req.uri().path()).await;
	}
	if let Some(a) = auth {
		let pair = req
			.headers()
			.get(header::PROXY_AUTHORIZATION)
			.and_then(|v| v.to_str().ok())
			.and_then(net::basic_pair);
		if !pair.is_some_and(|(u, p)| u == a.username && net::matches_secret(&p, &a.password)) {
			let mut r = error(StatusCode::PROXY_AUTHENTICATION_REQUIRED);
			r.headers_mut().insert(
				header::PROXY_AUTHENTICATE,
				header::HeaderValue::from_static(if site.is_some() {
					"Basic realm=\"proxy\""
				} else {
					"Basic realm=\"Retriever\""
				}),
			);
			return Ok(r);
		}
	}
	let Some(a) = req.uri().authority().cloned() else {
		return Ok(error(StatusCode::BAD_REQUEST));
	};
	if req.method() == Method::CONNECT {
		let (host, port) = authority(a.as_str())?;
		let mut tunnel = net.connect(&host, port).await?;
		net.shutdown.active.spawn(async move {
			let _slot = slot;
			if let Ok(upgraded) = hyper::upgrade::on(req).await {
				let _ = copy_bidirectional(&mut TokioIo::new(upgraded), &mut tunnel).await;
			}
		});
		return Ok(Response::new(Body::empty()));
	}
	if req.uri().scheme_str() != Some("http") || a.as_str().contains('@') {
		return Ok(error(StatusCode::BAD_REQUEST));
	}
	let io = net
		.connect(
			a.host().trim_matches(['[', ']']),
			a.port_u16().unwrap_or(80),
		)
		.await?;
	*req.uri_mut() = req
		.uri()
		.path_and_query()
		.context("missing path")?
		.as_str()
		.parse()?;
	strip(req.headers_mut());
	req.headers_mut().insert(header::HOST, a.as_str().parse()?);
	let mut res = net::exchange(io, req.map(Body::new)).await?;
	strip(res.headers_mut());
	Ok(res.map(Body::new))
}

// Активная TCP-проба туннеля открыла бы канал до целевого сервиса.
pub fn tunnel_health(addr: SocketAddr) -> Result<()> {
	use std::io::BufRead;
	let (table, host) = match addr.ip() {
		IpAddr::V4(ip) => (
			"/proc/self/net/tcp",
			format!("{:08X}", u32::from_ne_bytes(ip.octets())),
		),
		IpAddr::V6(ip) => {
			let mut host = String::new();
			for word in ip.octets().as_chunks::<4>().0 {
				use std::fmt::Write;
				write!(host, "{:08X}", u32::from_ne_bytes(*word))?;
			}
			("/proc/self/net/tcp6", host)
		}
	};
	let local = format!("{host}:{:04X}", addr.port());
	let file = std::fs::File::open(table).with_context(|| format!("reading {table}"))?;
	for line in std::io::BufReader::new(file).lines() {
		let line = line?;
		let mut fields = line.split_ascii_whitespace();
		if fields.nth(1) == Some(local.as_str()) && fields.nth(1) == Some("0A") {
			println!("{addr}: listening");
			return Ok(());
		}
	}
	bail!("{addr}: tunnel not listening")
}

pub async fn healthcheck(addr: SocketAddr) -> Result<()> {
	let mut local = addr;
	if addr.ip().is_unspecified() {
		local.set_ip(if addr.is_ipv4() {
			IpAddr::from([127, 0, 0, 1])
		} else {
			IpAddr::V6(std::net::Ipv6Addr::LOCALHOST)
		});
	}
	timeout(std::time::Duration::from_secs(3), TcpStream::connect(local)).await??;
	println!("{addr}: listening");
	Ok(())
}

#[cfg(test)]
mod acme_test;
