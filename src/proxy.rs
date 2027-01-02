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
pub(crate) mod sni;
pub(crate) mod udp;

pub use site::Site;

pub type Reply = Response<Body>;
pub fn error(code: StatusCode) -> Reply {
	let mut r = Response::new(Body::from(code.to_string()));
	*r.status_mut() = code;
	r
}

pub fn tls_check(cfg: &Tls) -> Result<Option<ServerConfig>> {
	match cfg {
		Tls::Manual { cert, key, .. } => {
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
	_renewal: Option<Arc<tokio_util::task::AbortOnDropHandle<()>>>,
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
				_renewal: None,
			})
		}
	}

	fn acme(config: AcmeConfig<Infallible>, directory: &std::path::Path) -> Result<Self> {
		let mut builder = std::fs::DirBuilder::new();
		#[cfg(unix)]
		std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
		builder.recursive(true).create(directory)?;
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
		let renewal = tokio::spawn(async move {
			while let Some(event) = state.next().await {
				if let Err(e) = event {
					tracing::warn!("ACME: {e:?}");
				}
			}
		});
		Ok(Self {
			normal: Some(Arc::new(normal)),
			challenge: Some(challenge),
			_renewal: Some(Arc::new(tokio_util::task::AbortOnDropHandle::new(renewal))),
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
		self.accept_for(io, None).await
	}

	pub(crate) async fn accept_for(
		self,
		io: impl crate::Io + 'static,
		domain: Option<&str>,
	) -> Result<Option<BoxIo>> {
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
		if let Some(name) = domain {
			let sni = start
				.client_hello()
				.server_name()
				.and_then(crate::config::fields::normalize_domain);
			ensure!(sni.as_deref() == Some(name), "unexpected TLS server name");
		}
		Ok(Some(Box::new(start.into_stream(cfg).await?)))
	}
}

pub enum App {
	Hub(Arc<crate::management::Hub>),
	Dashboard(Box<crate::dashboard::Dashboard>),
	Metrics(Option<Login>, Option<Arc<crate::cache::Cache>>),
	Mirror(Gateway),
	Http(Option<Login>, Option<Site>),
	Vless(crate::vless::Server),
	TelegramWeb(Box<crate::telegram_web::Server>),
	Socks(Option<Login>, bool),
	Mixed { socks: Arc<App>, http: Arc<App> },
	Tunnel(String, u16),
}
impl App {
	fn http_service(&self) -> Service {
		match self {
			Self::TelegramWeb(_) => Service::TelegramWeb,
			Self::Http(..) => Service::Http,
			Self::Mirror(_) => Service::Mirror,
			_ => unreachable!(),
		}
	}
}

pub async fn listener(addr: SocketAddr, tls: Tls, app: App, net: Arc<Network>) -> Result<()> {
	listener_with_accept(addr, Accept::new(&tls)?, app, net).await
}

pub(crate) async fn listener_with_accept(
	addr: SocketAddr,
	accept: Accept,
	app: App,
	net: Arc<Network>,
) -> Result<()> {
	let socket = TcpListener::bind(addr)
		.await
		.context(crate::runtime::Bind("TCP", addr))?;
	serve_listener(socket, accept, app, net).await
}

pub(crate) async fn serve_listener(
	socket: TcpListener,
	accept: Accept,
	app: App,
	net: Arc<Network>,
) -> Result<()> {
	let addr = socket.local_addr()?;
	// Неудачный bind второго экземпляра не должен подменять управление первым.
	if let App::TelegramWeb(web) = &app {
		web.register(&net);
	}
	let app = Arc::new(app);
	let permits = Arc::new(tokio::sync::Semaphore::new(4096));
	tracing::info!("listening on {addr}");
	net.shutdown.ready().await;
	loop {
		let (io, peer, slot) = tokio::select! {
			biased;
			_ = net.shutdown.stop.cancelled() => return Ok(()),
			result = async {
				let slot = permits.clone().acquire_owned().await?;
				let (io, peer) = net::accept_tcp(&socket).await?;
				Ok::<_, anyhow::Error>((io, peer.ip().to_canonical(), slot))
			} => result?,
		};
		let mut app = app.clone();
		let net = net.clone();
		let accept = accept.clone();
		net.shutdown.clone().spawn(async move {
			let service = match app.as_ref() {
				App::Metrics(..) | App::Dashboard(_) | App::Hub(_) => None,
				App::Http(..) => Some(Service::Http),
				App::Vless(_) => Some(Service::Vless),
				App::TelegramWeb(_) => {
					// Подтверждения и обновления окна не должны ждать следующей записи TLS.
					if let Err(error) = io.set_nodelay(true) {
						tracing::debug!("Telegram WEB TCP_NODELAY failed: {error}");
					}
					Some(Service::TelegramWeb)
				}
				App::Mirror(_) => Some(Service::Mirror),
				App::Tunnel(..) => Some(Service::Tunnel),
				App::Socks(..) => Some(Service::Socks),
				App::Mixed { socks, http } => {
					let mut first = [0];
					tokio::select! {
						_ = net.shutdown.stop.cancelled() => return,
						result = timeout(CONNECT_TIMEOUT, io.peek(&mut first)) => {
							if !matches!(result, Ok(Ok(1))) {
								return;
							}
						}
					}
					if first[0] == 5 {
						app = socks.clone();
						Some(Service::Socks)
					} else {
						app = http.clone();
						Some(Service::Http)
					}
				}
			}
			.filter(|_| net.metrics.enabled);
			let slot = Arc::new(slot);
			let endpoints = if matches!(app.as_ref(), App::Socks(_, true)) {
				udp::Endpoints::new(&io).ok()
			} else {
				None
			};
			let metrics = net.metrics.clone();
			// Принятое соединение учитываем до TLS, байты — только после рукопожатия.
			let connection = service.map(|kind| metrics.connection(kind));
			let failed = if let App::Vless(v) = app.as_ref()
				&& v.advanced()
			{
				crate::vless::session(io, v, accept, net, connection)
					.await
					.is_err()
			} else {
				match timeout(CONNECT_TIMEOUT, accept.accept(io)).await {
					Ok(Ok(Some(io))) => {
						let stream: BoxIo = match connection {
							Some(connection) => Box::new(connection.measure(io)),
							None => io,
						};
						serve(stream, app, net, slot, endpoints, peer, None)
							.await
							.is_err()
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

async fn serve(
	mut io: BoxIo,
	app: Arc<App>,
	net: Arc<Network>,
	slot: Arc<tokio::sync::OwnedSemaphorePermit>,
	endpoints: Option<udp::Endpoints>,
	peer: IpAddr,
	sni: Option<Arc<str>>,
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
			let web = matches!(app.as_ref(), App::TelegramWeb(_));
			let svc = service_fn(move |req: Request<Incoming>| {
				let slot = slot.clone();
				let app = app.clone();
				let net = net.clone();
				let sni = sni.clone();
				async move {
					let metrics = net.metrics.clone();
					// У CONNECT и абсолютного URL имя назначения задаёт клиент прокси.
					let result = if let Some(host) = sni.as_deref()
						&& !(matches!(app.as_ref(), App::Http(..))
							&& req.uri().authority().is_some())
						&& !sni::matches_authority(&req, host)
					{
						Ok(error(StatusCode::MISDIRECTED_REQUEST))
					} else {
						match app.as_ref() {
							App::Hub(hub) => return Ok(hub.serve(req).await),
							App::Dashboard(dashboard) => return Ok(dashboard.serve(&req).await),
							App::Metrics(auth, cache) => {
								return Ok::<_, Infallible>(crate::metrics::serve(
									&req,
									&net,
									cache.as_deref(),
									auth.as_ref(),
								));
							}
							App::TelegramWeb(web) => web.serve(req, net, peer).await,
							App::Http(auth, site) => {
								forward(req, auth.as_ref(), site.as_ref(), net, slot).await
							}
							App::Mirror(gateway) => gateway.serve(req, &net).await,
							_ => unreachable!(),
						}
					};
					let r = result.unwrap_or_else(|_| error(StatusCode::BAD_GATEWAY));
					if metrics.enabled {
						metrics.response(app.http_service(), r.status());
					}
					Ok::<_, Infallible>(r)
				}
			});
			if web {
				let mut server = hyper_util::server::conn::auto::Builder::new(
					hyper_util::rt::TokioExecutor::new(),
				);
				server
					.http1()
					.timer(TokioTimer::new())
					.header_read_timeout(CONNECT_TIMEOUT);
				// Даже при одновременных долгих /down остаётся место для /up и управления.
				server
					.http2()
					.timer(TokioTimer::new())
					.max_header_list_size(16384)
					.max_concurrent_streams((crate::telegram_web::MAX_STREAMS * 2 + 16) as u32);
				let connection = server.serve_connection(TokioIo::new(io), svc);
				tokio::pin!(connection);
				return tokio::select! {
					result=&mut connection=>result.map_err(anyhow::Error::from_boxed),
					_=stop.cancelled()=>{
						connection.as_mut().graceful_shutdown();
						connection.await.map_err(anyhow::Error::from_boxed)
					}
				};
			}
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
pub async fn mixed(l: Listener, n: Arc<Network>) -> Result<()> {
	let app = App::Mixed {
		socks: Arc::new(App::Socks(l.auth.clone(), l.udp)),
		http: Arc::new(App::Http(l.auth, None)),
	};
	listener(l.listen, Tls::Off, app, n).await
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
		net.shutdown.spawn(async move {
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

// TCP-проба создала бы клиентскую сессию, а в туннеле ещё и подключение к цели.
#[cfg(target_os = "linux")]
pub fn healthcheck(addrs: &[SocketAddr], udp: bool) -> Result<()> {
	use crate::language::t;
	use std::{collections::HashMap, fmt::Write, io::BufRead};
	let (tables, state) = if udp {
		(["/proc/self/net/udp", "/proc/self/net/udp6"], "07")
	} else {
		(["/proc/self/net/tcp", "/proc/self/net/tcp6"], "0A")
	};
	for (v4, table) in [true, false].into_iter().zip(tables) {
		let mut pending = HashMap::new();
		for addr in addrs.iter().filter(|a| a.is_ipv4() == v4) {
			let mut local = String::new();
			let mut write_word = |word| write!(local, "{:08X}", u32::from_ne_bytes(word));
			match addr.ip() {
				IpAddr::V4(ip) => write_word(ip.octets())?,
				IpAddr::V6(ip) => {
					for word in ip.octets().as_chunks::<4>().0 {
						write_word(*word)?;
					}
				}
			}
			write!(local, ":{:04X}", addr.port())?;
			pending.insert(local, addr);
		}
		if pending.is_empty() {
			continue;
		}
		let file = std::fs::File::open(table).with_context(|| format!("reading {table}"))?;
		for line in std::io::BufReader::new(file).lines() {
			let line = line?;
			let mut fields = line.split_ascii_whitespace();
			if let Some(local) = fields.nth(1)
				&& fields.nth(1) == Some(state)
				&& let Some(addr) = pending.remove(local)
			{
				println!(
					"{addr}: {}",
					t("принимает подключения", "listening", "正在监听")
				);
				if pending.is_empty() {
					break;
				}
			}
		}
		if let Some(addr) = pending.values().next() {
			bail!(
				"{addr}: {}",
				t("порт не прослушивается", "not listening", "未监听")
			);
		}
	}
	Ok(())
}

#[cfg(test)]
mod acme_test;
