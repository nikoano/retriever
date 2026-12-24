mod artifacts;
mod registry;
mod relay;
mod sources;
pub(crate) use sources::Repository;

use crate::{
	cache::{self, Cache},
	config::Mirror,
	metrics::Metrics,
	net::{self, Network},
	oci,
	packages::{self, METADATA_LIMIT},
	proxy::{Reply, error},
};
use anyhow::{Context, Result, bail, ensure};
use axum::body::{Body, to_bytes};
use futures_util::StreamExt;
use hyper::{
	Method, Request, Response, StatusCode,
	body::Incoming,
	header::{self, HeaderMap, HeaderValue},
};
use std::{sync::Arc, time::Duration};
use tokio::time::timeout;
use url::{Position, Url};

const BODY_IDLE: Duration = Duration::from_secs(90);
const METADATA_WAIT: Duration = Duration::from_secs(10);
const CONDITIONS: [header::HeaderName; 6] = [
	header::RANGE,
	header::IF_RANGE,
	header::IF_MATCH,
	header::IF_NONE_MATCH,
	header::IF_MODIFIED_SINCE,
	header::IF_UNMODIFIED_SINCE,
];

fn with_idle_timeout(body: Body, idle: Duration) -> Body {
	let mut source = body.into_data_stream();
	Body::from_stream(async_stream::stream! {
		// Время ожидания следующего опроса со стороны клиента не входит в таймаут.
		loop {
			match timeout(idle, source.next()).await {
				Ok(Some(item)) => yield item,
				Ok(None) => break,
				Err(elapsed) => {
					yield Err(axum::Error::new(elapsed));
					break;
				}
			}
		}
	})
}

fn upstream_headers(headers: &HeaderMap, rewrite: bool) -> HeaderMap {
	let mut out = HeaderMap::new();
	for name in [header::ACCEPT, header::CACHE_CONTROL]
		.iter()
		.chain(CONDITIONS.iter().filter(|_| !rewrite))
	{
		for value in headers.get_all(name) {
			out.append(name.clone(), value.clone());
		}
	}
	out
}

fn rewritten_precondition(headers: &HeaderMap) -> Option<StatusCode> {
	// У переписанного представления нет собственного ETag. Совпасть может только звёздочка.
	if headers.get(header::IF_MATCH).is_some_and(|v| v != "*") {
		return Some(StatusCode::PRECONDITION_FAILED);
	}
	if headers.get(header::IF_NONE_MATCH).is_some_and(|v| v == "*") {
		return Some(StatusCode::NOT_MODIFIED);
	}
	None
}

fn bypass_cache(headers: &HeaderMap) -> bool {
	headers.contains_key(header::CACHE_CONTROL)
		|| CONDITIONS.iter().any(|name| headers.contains_key(name))
		|| headers.get_all(header::ACCEPT).iter().nth(1).is_some()
		|| headers
			.get(header::ACCEPT)
			.is_some_and(|v| v.to_str().is_err())
}

#[derive(Clone)]
pub struct Gateway {
	pub(crate) cfg: Arc<Mirror>,
	endpoints: Arc<[sources::Endpoint]>,
	port: Option<u16>,
	cache: Option<Arc<Cache>>,
	metadata: Arc<tokio::sync::Semaphore>,
}
// Буфер принадлежит HTTP-ответу до отправки последнего байта медленному клиенту.
struct MetadataBody {
	data: Vec<u8>,
	_slot: tokio::sync::OwnedSemaphorePermit,
}
impl AsRef<[u8]> for MetadataBody {
	fn as_ref(&self) -> &[u8] {
		&self.data
	}
}

enum Source {
	Oci(oci::Route),
	Package(packages::Route),
}
impl Source {
	fn url(&self) -> &Url {
		match self {
			Self::Oci(r) => &r.url,
			Self::Package(r) => &r.url,
		}
	}
	fn cacheable(&self) -> bool {
		match self {
			Self::Oci(r) => r.digest.is_some(),
			Self::Package(r) => r.cacheable,
		}
	}
	fn key(&self, headers: &HeaderMap) -> String {
		// Digest проверяется при записи. Область доступа к объекту по-прежнему задаёт URL.
		let accept = headers
			.get(header::ACCEPT)
			.and_then(|v| v.to_str().ok())
			.unwrap_or_default();
		match self {
			Self::Oci(r) if r.digest.is_some() => cache::key(r.url.as_str(), "*/*"),
			// У fixed и встроенного источника могут совпадать URL, но отличаться правила кеша и редиректов.
			Self::Package(r) if r.source.starts_with("fixed-") => {
				cache::key(&format!("{}:{}", r.source, r.url), accept)
			}
			_ => cache::key(self.url().as_str(), accept),
		}
	}
	fn can_store(&self, cache: &Cache, headers: &HeaderMap) -> bool {
		!matches!(self, Self::Package(r) if r.source.starts_with("fixed-"))
			|| cache.fixed_lifetime(headers)
	}
	async fn hit(&self, cache: &Arc<Cache>, key: &str, headers: &HeaderMap) -> Option<Reply> {
		let reply = cache.hit(key).await?;
		if !self.can_store(cache, reply.headers()) {
			return None;
		}
		// У манифеста по digest те же байты, но клиент может не поддерживать его формат.
		if let Self::Oci(route) = self
			&& route.url.path().rsplit('/').nth(1) == Some("manifests")
			&& let Some(value) = headers.get(header::ACCEPT)
			&& let Some(mime) = reply.headers().get(header::CONTENT_TYPE)
		{
			let mime = mime.to_str().ok()?.split(';').next()?.trim();
			let accept = value.to_str().ok()?;
			if accept.contains(';')
				|| !accept
					.split(',')
					.any(|v| v.trim() == "*/*" || v.trim().eq_ignore_ascii_case(mime))
			{
				return None;
			}
		}
		Some(reply)
	}
	fn redirect_allowed(&self, u: &Url) -> bool {
		match self {
			Self::Oci(r) => r.redirect_allowed(u),
			Self::Package(r) => r.redirect_allowed(u),
		}
	}
}

trait Transport {
	async fn exchange(&self, url: &Url, req: Request<Body>) -> Result<Response<Incoming>>;
}

impl Transport for Network {
	async fn exchange(&self, url: &Url, req: Request<Body>) -> Result<Response<Incoming>> {
		net::exchange(self.mirror_socket(url).await?, req).await
	}
}

fn upstream_request(
	url: &Url,
	method: Method,
	headers: &HeaderMap,
	body: Body,
) -> Result<Request<Body>> {
	let mut req = Request::builder()
		.method(method)
		.uri(&url[Position::BeforePath..Position::AfterQuery])
		.header(
			header::HOST,
			&url[Position::BeforeHost..Position::AfterPort],
		)
		.header(
			header::USER_AGENT,
			concat!("Retriever/", env!("CARGO_PKG_VERSION")),
		)
		.header(header::ACCEPT_ENCODING, "identity");
	for (name, value) in headers {
		req = req.header(name, value);
	}
	Ok(req.body(body)?)
}

async fn send(
	transport: &impl Transport,
	url: &Url,
	method: Method,
	headers: &HeaderMap,
	token: Option<&HeaderValue>,
) -> Result<Response<Incoming>> {
	let mut req = upstream_request(url, method, headers, Body::empty())?;
	if let Some(token) = token {
		req.headers_mut()
			.insert(header::AUTHORIZATION, token.clone());
	}
	transport.exchange(url, req).await
}

async fn registry_token(res: Response<Incoming>) -> Result<HeaderValue> {
	ensure!(
		res.status() == StatusCode::OK,
		"registry authorization failed"
	);
	let bytes = timeout(
		Duration::from_secs(30),
		to_bytes(Body::new(res.into_body()), 1024 * 1024),
	)
	.await??;
	let value: serde_json::Value = serde_json::from_slice(&bytes)?;
	let token = value["token"]
		.as_str()
		.or_else(|| value["access_token"].as_str())
		.context("missing token")?;
	let mut auth: HeaderValue = format!("Bearer {token}").parse()?;
	auth.set_sensitive(true);
	Ok(auth)
}

async fn fetch(
	transport: &impl Transport,
	source: &Source,
	method: &Method,
	h: &HeaderMap,
) -> Result<(Response<Incoming>, Url)> {
	let mut url = source.url().clone();
	let mut token = None;
	for _ in 0..8 {
		let mut res = send(transport, &url, method.clone(), h, token.as_ref()).await?;
		if res.status() == 401
			&& let Source::Oci(r) = source
			&& url == r.url
			&& token.is_none()
		{
			let token_url = r.token_url(res.headers())?;
			let auth = send(transport, &token_url, Method::GET, &HeaderMap::new(), None).await?;
			token = Some(registry_token(auth).await?);
			continue;
		}
		if matches!(res.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
			let dest = url.join(
				res.headers()
					.get(header::LOCATION)
					.context("missing Location")?
					.to_str()?,
			)?;
			ensure!(source.redirect_allowed(&dest), "redirection not allowed");
			if url.origin() != dest.origin() {
				token = None;
			}
			url = dest;
			continue;
		}
		if res.status() == 401 {
			*res.status_mut() = StatusCode::FORBIDDEN;
		}
		return Ok((res, url));
	}
	bail!("redirect limit exceeded")
}
impl Gateway {
	pub fn new(cfg: Mirror, cache: Option<Arc<Cache>>) -> Result<Self> {
		let endpoints = cfg.endpoints()?.into();
		Ok(Self {
			cfg: Arc::new(cfg),
			endpoints,
			port: None,
			cache,
			metadata: Arc::new(tokio::sync::Semaphore::new(2)),
		})
	}
	pub(crate) fn at_port(&self, port: u16) -> Self {
		Self {
			port: Some(port),
			..self.clone()
		}
	}
	fn login(&self, headers: &HeaderMap) -> Result<Option<String>> {
		if !self.cfg.auth.enabled {
			return Ok(None);
		}
		let raw = headers
			.get(header::AUTHORIZATION)
			.context("credentials required")?
			.to_str()?;
		let (username, password) = net::basic_pair(raw).unwrap_or_else(|| {
			(
				"reader".to_owned(),
				raw.strip_prefix("Bearer ").unwrap_or(raw).to_owned(),
			)
		});
		ensure!(
			net::matches_secret(&password, &self.cfg.auth.password),
			"unauthorized"
		);
		if matches!(username.as_str(), "reader" | "admin") {
			return Ok(None);
		}
		ensure!(self.cfg.sources.is_username(&username), "unknown login");
		Ok(Some(username))
	}
	pub async fn serve(&self, req: Request<Incoming>, net: &Network) -> Result<Reply> {
		let (result, dedicated) = match self.endpoint(&req) {
			Ok(None) => (self.handle(&req, &net.metrics, net).await, false),
			Ok(Some(endpoint)) => (self.relay(req, net, endpoint).await, true),
			Err(_) => (Ok(error(StatusCode::MISDIRECTED_REQUEST)), true),
		};
		let mut reply = result.unwrap_or_else(|_| error(StatusCode::BAD_GATEWAY));
		if dedicated || self.cfg.auth.enabled {
			// Внешний кеш не должен выдавать ответ без проверки пароля и логина источника.
			let headers = reply.headers_mut();
			headers.insert(
				header::CACHE_CONTROL,
				header::HeaderValue::from_static("private, no-store"),
			);
			headers.append(
				header::VARY,
				header::HeaderValue::from_static("Authorization"),
			);
		}
		Ok(reply)
	}
	async fn handle(
		&self,
		req: &Request<impl Sync>,
		metrics: &Metrics,
		transport: &impl Transport,
	) -> Result<Reply> {
		let method = req.method();
		if !matches!(*method, Method::GET | Method::HEAD) {
			return Ok(error(StatusCode::METHOD_NOT_ALLOWED));
		}
		if req.uri().authority().is_some() {
			return Ok(error(StatusCode::BAD_REQUEST));
		}
		let Ok(login) = self.login(req.headers()) else {
			let mut r = error(StatusCode::UNAUTHORIZED);
			if req.uri().path().starts_with("/v2/") {
				r.headers_mut().insert(
					"docker-distribution-api-version",
					header::HeaderValue::from_static("registry/2.0"),
				);
			}
			r.headers_mut().insert(
				header::WWW_AUTHENTICATE,
				header::HeaderValue::from_static("Basic realm=\"Retriever\""),
			);
			return Ok(r);
		};
		let uri = req.uri();
		let source = if uri.path() == "/v2" || uri.path().starts_with("/v2/") {
			if login.is_some() {
				return Ok(error(StatusCode::FORBIDDEN));
			}
			match oci::parse(uri) {
				Ok(Some(route)) => Source::Oci(route),
				Ok(None) => {
					return Ok(Response::builder()
						.header("docker-distribution-api-version", "registry/2.0")
						.header("content-type", "application/json")
						.body(Body::from("{}"))?);
				}
				Err(_) => return Ok(error(StatusCode::BAD_REQUEST)),
			}
		} else {
			match self.cfg.sources.route(
				uri.path_and_query().context("missing path")?.as_str(),
				login.as_deref(),
				self.cfg.auth.enabled,
			) {
				Ok(r) if r.local_response() => return Ok(Response::new(Body::empty())),
				Ok(r) => Source::Package(r),
				Err(_) => return Ok(error(StatusCode::BAD_REQUEST)),
			}
		};
		let h = req.headers();
		let cache = self
			.cache
			.as_ref()
			.filter(|_| *method == Method::GET && source.cacheable() && !bypass_cache(h));
		let key = source.key(h);
		if let Some(c) = cache
			&& let Some(hit) = source.hit(c, &key, h).await
		{
			metrics.cache(true);
			return Ok(hit);
		}
		let guard = if let Some(c) = cache {
			let guard = c.reserve(&key).await;
			if let Some(hit) = source.hit(c, &key, h).await {
				metrics.cache(true);
				return Ok(hit);
			}
			metrics.cache(false);
			guard
		} else {
			None
		};
		let rewrite = matches!(&source, Source::Package(route) if route.may_rewrite());
		let outgoing = upstream_headers(h, rewrite);
		let slot = if rewrite && method == Method::GET {
			let Ok(Ok(permit)) =
				timeout(METADATA_WAIT, self.metadata.clone().acquire_owned()).await
			else {
				return Ok(error(StatusCode::SERVICE_UNAVAILABLE));
			};
			Some(permit)
		} else {
			None
		};
		let (res, final_url) = fetch(transport, &source, method, &outgoing)
			.await
			.inspect_err(
				|e| tracing::warn!(host = source.url().host_str(), reason = %e, "mirror fetch failed"),
			)?;
		let status = res.status();
		let cache = cache.filter(|c| {
			!res.headers().contains_key(header::SET_COOKIE) && source.can_store(c, res.headers())
		});
		let mut builder = Response::builder().status(status);
		if status == StatusCode::OK
			&& let Source::Oci(route) = &source
			&& let Some(link) = oci::next_link(&route.url, uri, res.headers())
		{
			builder = builder.header(header::LINK, link);
		}
		for field in [
			"content-type",
			"content-length",
			"content-encoding",
			"content-disposition",
			"content-range",
			"last-modified",
			"etag",
			"accept-ranges",
			"vary",
			"cache-control",
			"expires",
			"date",
			"age",
			"digest",
			"docker-content-digest",
			"docker-distribution-api-version",
			"retry-after",
			"x-pypi-last-serial",
			"repr-digest",
			"content-digest",
		] {
			for val in res.headers().get_all(field) {
				builder = builder.header(field, val)
			}
		}
		let content_type = res
			.headers()
			.get(header::CONTENT_TYPE)
			.and_then(|s| s.to_str().ok())
			.unwrap_or("")
			.to_string();
		if status.is_success()
			&& matches!(&source, Source::Package(route) if route.needs_rewrite(&content_type))
		{
			if status == 206 {
				return Ok(error(StatusCode::RANGE_NOT_SATISFIABLE));
			}
			let headers = builder.headers_mut().context("invalid upstream headers")?;
			for k in [
				"etag",
				"content-length",
				"content-encoding",
				"last-modified",
				"digest",
				"accept-ranges",
				"content-digest",
				"repr-digest",
			] {
				headers.remove(k);
			}
			if let Some(status) = rewritten_precondition(h) {
				return Ok(builder.status(status).body(Body::empty())?);
			}
			if method == Method::HEAD {
				return Ok(builder.body(Body::empty())?);
			}
			let slot = slot.context("missing metadata permit")?;
			let bytes = timeout(
				Duration::from_secs(90),
				to_bytes(Body::new(res.into_body()), METADATA_LIMIT),
			)
			.await??;
			let Source::Package(mut route) = source else {
				unreachable!()
			};
			route.url = final_url;
			let base = self.cfg.public_url.clone();
			let data = tokio::task::spawn_blocking(move || {
				let data = route.rewrite(&bytes, &content_type, &base)?;
				Ok::<_, anyhow::Error>(MetadataBody { data, _slot: slot })
			})
			.await??;
			let rewritten = bytes::Bytes::from_owner(data);
			ensure!(rewritten.len() <= METADATA_LIMIT, "metadata too large");
			return Ok(builder.body(Body::from(rewritten))?);
		}
		let body = if method == Method::HEAD {
			Body::empty()
		} else {
			with_idle_timeout(Body::new(res.into_body()), BODY_IDLE)
		};
		let reply = builder.body(body)?;
		if let Some(c) = cache {
			let digest = match source {
				Source::Oci(r) => r.digest,
				_ => None,
			};
			let cache = c.clone();
			Ok(tokio::task::spawn_blocking(move || cache.wrap(key, reply, digest, guard)).await?)
		} else {
			Ok(reply)
		}
	}
}

#[cfg(test)]
mod tests;
