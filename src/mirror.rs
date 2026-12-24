use crate::{
	cache::{self, Cache},
	config::Mirror,
	net::{self, Network},
	oci,
	packages::{self, METADATA_LIMIT},
	proxy::{Reply, error},
};
use anyhow::{Context, Result, bail, ensure};
use axum::body::{Body, to_bytes};
use hyper::{
	Method, Request, Response, StatusCode,
	body::Incoming,
	header::{self, HeaderMap},
};
use std::{sync::Arc, time::Duration};
use tokio::time::timeout;
use url::{Position, Url};

pub struct Gateway {
	cfg: Mirror,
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
	fn redirect_allowed(&self, u: &Url) -> bool {
		match self {
			Self::Oci(r) => r.redirect_allowed(u),
			Self::Package(r) => r.redirect_allowed(u),
		}
	}
}

async fn send(
	net: &Network,
	url: &Url,
	method: Method,
	headers: &HeaderMap,
	token: Option<&str>,
) -> Result<Response<Incoming>> {
	let io = net.mirror_socket(url).await?;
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
	for k in [
		header::ACCEPT,
		header::RANGE,
		header::IF_RANGE,
		header::IF_NONE_MATCH,
		header::IF_MODIFIED_SINCE,
		header::CACHE_CONTROL,
	] {
		if let Some(v) = headers.get(&k) {
			req = req.header(k, v)
		}
	}
	if let Some(t) = token {
		req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
	}
	net::exchange(io, req.body(Body::empty())?).await
}

async fn fetch(
	net: &Network,
	source: &Source,
	method: &Method,
	h: &HeaderMap,
) -> Result<Response<Incoming>> {
	let mut url = source.url().clone();
	let mut token = None;
	for _ in 0..8 {
		let mut res = send(net, &url, method.clone(), h, token.as_deref()).await?;
		if res.status() == 401
			&& let Source::Oci(r) = source
			&& url == r.url
			&& token.is_none()
		{
			let token_url = r.token_url(res.headers())?;
			let auth = send(net, &token_url, Method::GET, &HeaderMap::new(), None).await?;
			ensure!(auth.status() == 200, "registry authorization failed");
			let bytes = timeout(
				Duration::from_secs(30),
				to_bytes(Body::new(auth.into_body()), 1024 * 1024),
			)
			.await??;
			let value: serde_json::Value = serde_json::from_slice(&bytes)?;
			token = Some(
				value["token"]
					.as_str()
					.or_else(|| value["access_token"].as_str())
					.context("missing token")?
					.to_owned(),
			);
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
		return Ok(res);
	}
	bail!("redirect limit exceeded")
}
impl Gateway {
	pub fn new(cfg: Mirror, cache: Option<Arc<Cache>>) -> Self {
		Self {
			cfg,
			cache,
			metadata: Arc::new(tokio::sync::Semaphore::new(2)),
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
		let cache = self.cache.as_ref().filter(|_| {
			*method == Method::GET
				&& source.cacheable()
				&& ![
					header::RANGE,
					header::IF_NONE_MATCH,
					header::IF_MODIFIED_SINCE,
					header::CACHE_CONTROL,
				]
				.iter()
				.any(|k| h.contains_key(k))
		});
		let key = cache::key(
			source.url().as_str(),
			h.get(header::ACCEPT)
				.and_then(|v| v.to_str().ok())
				.unwrap_or_default(),
		);
		if let Some(c) = cache
			&& let Some(hit) = c.hit(&key).await
		{
			return Ok(hit);
		}
		let guard = if let Some(c) = cache {
			let guard = c.reserve(&key).await;
			if let Some(hit) = c.hit(&key).await {
				return Ok(hit);
			}
			guard
		} else {
			None
		};
		let mut outgoing = h.clone();
		if let Source::Package(route) = &source
			&& route.needs_rewrite("application/json")
		{
			for k in [
				header::IF_RANGE,
				header::RANGE,
				header::IF_NONE_MATCH,
				header::IF_MODIFIED_SINCE,
			] {
				outgoing.remove(k);
			}
		}
		let res = fetch(net, &source, method, &outgoing).await.inspect_err(
			|e| tracing::warn!(host = source.url().host_str(), reason = %e, "mirror fetch failed"),
		)?;
		let status = res.status();
		let cache = cache.filter(|_| !res.headers().contains_key(header::SET_COOKIE));
		let mut builder = Response::builder().status(status);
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
			&& matches!(&source,Source::Package(route) if route.needs_rewrite(&content_type))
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
			if method == Method::HEAD {
				return Ok(builder.body(Body::empty())?);
			}
			let slot = self.metadata.clone().acquire_owned().await?;
			let bytes = timeout(
				Duration::from_secs(90),
				to_bytes(Body::new(res.into_body()), METADATA_LIMIT),
			)
			.await??;
			let Source::Package(route) = source else {
				unreachable!()
			};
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
		let reply = builder.body(Body::new(res.into_body()))?;
		if let Some(c) = cache {
			let digest = match source {
				Source::Oci(r) => r.digest,
				_ => None,
			};
			Ok(c.wrap(key, reply, digest, guard))
		} else {
			Ok(reply)
		}
	}
}
