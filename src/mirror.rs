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
use futures_util::StreamExt;
use hyper::{
	Method, Request, Response, StatusCode,
	body::Incoming,
	header::{self, HeaderMap},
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
	for (name, value) in headers {
		req = req.header(name, value);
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
		let mut reply = self
			.handle(req, net)
			.await
			.unwrap_or_else(|_| error(StatusCode::BAD_GATEWAY));
		if self.cfg.auth.enabled {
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
	async fn handle(&self, req: Request<Incoming>, net: &Network) -> Result<Reply> {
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
			net.metrics.cache(true);
			return Ok(hit);
		}
		let guard = if let Some(c) = cache {
			let guard = c.reserve(&key).await;
			if let Some(hit) = source.hit(c, &key, h).await {
				net.metrics.cache(true);
				return Ok(hit);
			}
			net.metrics.cache(false);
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
		let res = fetch(net, &source, method, &outgoing).await.inspect_err(
			|e| tracing::warn!(host = source.url().host_str(), reason = %e, "mirror fetch failed"),
		)?;
		let status = res.status();
		let cache = cache.filter(|c| {
			!res.headers().contains_key(header::SET_COOKIE) && source.can_store(c, res.headers())
		});
		let mut builder = Response::builder().status(status);
		if status == StatusCode::OK
			&& let Source::Oci(route) = &source
			&& let Some(link) = route.next_link(uri, res.headers())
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
mod tests {
	use super::*;

	async fn request(
		gateway: Arc<Gateway>,
		uri: &str,
		auth: Option<&str>,
	) -> Result<Response<Incoming>> {
		let (client, server) = tokio::io::duplex(8192);
		let net = Network::new(vec![], false, true, false, &Default::default())?;
		tokio::spawn(async move {
			let handler = hyper::service::service_fn(move |req| {
				let g = gateway.clone();
				let n = net.clone();
				async move { g.serve(req, &n).await }
			});
			let _ = hyper::server::conn::http1::Builder::new()
				.serve_connection(hyper_util::rt::TokioIo::new(server), handler)
				.await;
		});
		let mut builder = Request::get(uri).header(header::HOST, "mirror.example.com");
		if let Some(value) = auth {
			builder = builder.header(header::AUTHORIZATION, value);
		}
		net::exchange(Box::new(client), builder.body(Body::empty())?).await
	}
	#[tokio::test]
	async fn oci_digest_shares_one_entry_only_within_the_same_resource() -> Result<()> {
		let digest = "2689367b205c16ce32ed4200942b8b8b1e262dfc70d9bc9fbc77c49699a4f1df";
		let dir = tempfile::tempdir()?;
		let c = Cache::open(serde_json::from_value(serde_json::json!({
			"enabled":true, "maxSize":"1MiB", "directory":dir.path()
		}))?)?;
		let route = |repo, kind| -> Result<_> {
			let path = format!("/v2/{repo}/{kind}/sha256:{digest}");
			Ok(Source::Oci(oci::parse(&path.parse()?)?.unwrap()))
		};
		let mut headers = HeaderMap::new();
		headers.insert(header::ACCEPT, "*/*".parse()?);
		let mut exact = HeaderMap::new();
		exact.insert(header::ACCEPT, "application/octet-stream".parse()?);
		let blob = route("ghcr.io/a/b", "blobs")?;
		let key = blob.key(&headers);
		assert_eq!(key, blob.key(&exact));
		for other in [
			route("ghcr.io/b/c", "blobs")?,
			route("quay.io/a/b", "blobs")?,
			route("ghcr.io/a/b", "manifests")?,
		] {
			assert_ne!(key, other.key(&headers));
		}
		let reply = Response::builder()
			.header("Content-Length", 2)
			.body(Body::from("ok"))?;
		to_bytes(
			c.wrap(key, reply, Some(digest.into()), None).into_body(),
			32,
		)
		.await?;
		let hit = blob.hit(&c, &blob.key(&exact), &exact).await.unwrap();
		assert_eq!(to_bytes(hit.into_body(), 32).await?, "ok");
		assert_eq!(c.stats().0, 1);
		let manifest = route("ghcr.io/a/b", "manifests")?;
		let key = manifest.key(&headers);
		let reply = Response::builder()
			.header("Content-Length", 2)
			.header("Content-Type", "application/vnd.oci.image.manifest.v1+json")
			.body(Body::from("ok"))?;
		to_bytes(
			c.wrap(key.clone(), reply, Some(digest.into()), None)
				.into_body(),
			32,
		)
		.await?;
		assert!(manifest.hit(&c, &key, &exact).await.is_none());
		assert!(manifest.hit(&c, &key, &headers).await.is_some());
		exact.insert(
			header::ACCEPT,
			"application/json, application/vnd.oci.image.manifest.v1+json".parse()?,
		);
		assert!(manifest.hit(&c, &key, &exact).await.is_some());
		Ok(())
	}

	#[tokio::test]
	async fn fixed_files_require_a_finite_lifetime() -> Result<()> {
		let sources: packages::Sources =
			noyalib::from_str("fixed: {node: 'https://nodejs.org/dist/'}")?;
		let source = Source::Package(sources.route("/fixed/node/file", None, true)?);
		assert!(source.cacheable());
		let origin =
			Source::Package(sources.route("/gradle-distributions/gradle-1.zip", None, true)?);
		let aliases: packages::Sources =
			noyalib::from_str("fixed: {dist: 'https://services.gradle.org/distributions/'}")?;
		let alias = Source::Package(aliases.route("/fixed/dist/gradle-1.zip", None, true)?);
		assert_eq!(origin.url(), alias.url());
		assert_ne!(origin.key(&HeaderMap::new()), alias.key(&HeaderMap::new()));
		let dir = tempfile::tempdir()?;
		let mut options =
			serde_json::json!({"enabled":true, "maxSize":"1MiB", "directory":dir.path()});
		let mut headers = HeaderMap::new();
		let c = Cache::open(serde_json::from_value(options.clone())?)?;
		assert!(!source.can_store(&c, &headers));
		headers.insert(header::CACHE_CONTROL, "public, max-age=60".parse()?);
		assert!(source.can_store(&c, &headers));
		headers.clear();
		headers.insert(header::EXPIRES, "Sun, 01 Jan 2040 00:00:00 GMT".parse()?);
		assert!(source.can_store(&c, &headers));
		headers.clear();
		drop(c);
		options["ttl"] = "10m".into();
		let c = Cache::open(serde_json::from_value(options)?)?;
		assert!(source.can_store(&c, &headers));
		Ok(())
	}

	#[tokio::test]
	async fn authenticated_responses_stay_private_on_hits_and_errors() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let options = serde_json::from_value(serde_json::json!({
			"enabled": true, "maxSize": "1MiB", "directory": dir.path(),
		}))?;
		let c = Cache::open(options)?;
		let mirror: Mirror = noyalib::from_str(
			"listen: 127.0.0.1:8080\npublicUrl: https://mirror.example.com\nauth: {password: test}\n",
		)?;
		let path = "/npm/fake/-/fake.tgz";
		let key = cache::key(mirror.sources.route(path, None, true)?.url.as_str(), "");
		let reply = Response::builder()
			.header(header::CONTENT_LENGTH, 3)
			.header(header::CACHE_CONTROL, "public, max-age=3600")
			.header(header::VARY, "Accept")
			.body(Body::from("abc"))?;
		to_bytes(c.wrap(key.clone(), reply, None, None).into_body(), 32).await?;
		let g = Arc::new(Gateway::new(mirror, Some(c.clone())));
		for (uri, auth, status) in [
			(path, None, 401),
			("/v2/", Some("Bearer test"), 200),
			(path, Some("Bearer test"), 200),
		] {
			let response = request(g.clone(), uri, auth).await?;
			assert_eq!(response.status(), status);
			assert_eq!(
				response
					.headers()
					.get(header::CACHE_CONTROL)
					.and_then(|v| v.to_str().ok()),
				Some("private, no-store")
			);
			assert!(
				response
					.headers()
					.get_all(header::VARY)
					.iter()
					.any(|v| v == "Authorization")
			);
			if uri == path && status == 200 {
				assert!(
					response
						.headers()
						.get_all(header::VARY)
						.iter()
						.any(|v| v == "Accept")
				);
				assert_eq!(to_bytes(Body::new(response.into_body()), 32).await?, "abc");
			}
		}
		assert_eq!(
			c.hit(&key).await.unwrap().headers()[header::CACHE_CONTROL],
			"public, max-age=3600"
		);
		Ok(())
	}
	#[test]
	fn conditions_only_apply_to_original_bytes() {
		let mut request = HeaderMap::new();
		request.append(
			header::AUTHORIZATION,
			header::HeaderValue::from_static("Bearer secret"),
		);
		request.append(
			header::ACCEPT,
			header::HeaderValue::from_static("application/json"),
		);
		request.append(
			header::ACCEPT,
			header::HeaderValue::from_static("text/html"),
		);
		let forwarded = upstream_headers(&request, false);
		assert!(!forwarded.contains_key(header::AUTHORIZATION));
		assert_eq!(forwarded.get_all(header::ACCEPT).iter().count(), 2);
		assert!(bypass_cache(&request));
		request.insert(
			header::IF_MATCH,
			header::HeaderValue::from_static("\"origin\""),
		);
		assert_eq!(
			rewritten_precondition(&request),
			Some(StatusCode::PRECONDITION_FAILED)
		);
		request.insert(header::IF_MATCH, header::HeaderValue::from_static("*"));
		assert_eq!(rewritten_precondition(&request), None);
		request.insert(header::IF_NONE_MATCH, header::HeaderValue::from_static("*"));
		assert_eq!(
			rewritten_precondition(&request),
			Some(StatusCode::NOT_MODIFIED)
		);
		for name in CONDITIONS {
			let mut h = HeaderMap::new();
			h.insert(name.clone(), header::HeaderValue::from_static("test"));
			assert!(bypass_cache(&h));
			assert_eq!(upstream_headers(&h, false)[&name], "test");
			assert!(!upstream_headers(&h, true).contains_key(&name));
		}
	}

	#[tokio::test]
	async fn idle_timeout_waits_for_demand() -> Result<()> {
		let stream = futures_util::stream::iter([Ok::<_, std::io::Error>("a"), Ok("b")])
			.chain(futures_util::stream::pending());
		let mut stream = with_idle_timeout(Body::from_stream(stream), Duration::from_millis(10))
			.into_data_stream();
		assert_eq!(stream.next().await.unwrap()?, "a");
		tokio::time::sleep(Duration::from_millis(25)).await;
		assert_eq!(stream.next().await.unwrap()?, "b");
		assert!(
			timeout(Duration::from_secs(1), stream.next())
				.await?
				.unwrap()
				.is_err()
		);
		assert!(stream.next().await.is_none());
		Ok(())
	}
	#[tokio::test]
	async fn metadata_permit_required_before_connecting() -> Result<()> {
		let mirror: Mirror = noyalib::from_str(
			"listen: 127.0.0.1:8080\npublicUrl: https://mirror.example.com\nauth: {enabled: false}\n",
		)?;
		let g = Arc::new(Gateway::new(mirror, None));
		g.metadata.close();
		let response = request(g, "/npm/lodash", None).await?;
		assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
		assert!(!response.headers().contains_key(header::CACHE_CONTROL));
		Ok(())
	}
}
