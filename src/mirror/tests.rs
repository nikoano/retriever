use super::*;

async fn request(
	gateway: Arc<Gateway>,
	uri: &str,
	auth: Option<&str>,
) -> Result<Response<Incoming>> {
	let net = Network::new(vec![], false, true, false, &Default::default())?;
	let mut builder = Request::get(uri).header(header::HOST, "mirror.example.com");
	if let Some(value) = auth {
		builder = builder.header(header::AUTHORIZATION, value);
	}
	exchange_with_gateway(gateway, net, builder.body(Body::empty())?).await
}

async fn exchange_with_gateway(
	gateway: Arc<Gateway>,
	net: Arc<Network>,
	req: Request<Body>,
) -> Result<Response<Incoming>> {
	let (client, server) = tokio::io::duplex(8192);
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
	net::exchange(Box::new(client), req).await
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
	let mut options = serde_json::json!({"enabled":true, "maxSize":"1MiB", "directory":dir.path()});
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
	let (gateway, c) = cached_mirror(&dir)?;
	let g = Arc::new(gateway);
	let path = "/npm/fake/-/fake.tgz";
	let key = cache::key(g.cfg.sources.route(path, None, true)?.url.as_str(), "");
	let reply = Response::builder()
		.header(header::CONTENT_LENGTH, 3)
		.header(header::CACHE_CONTROL, "public, max-age=3600")
		.header(header::VARY, "Accept")
		.body(Body::from("abc"))?;
	to_bytes(c.wrap(key.clone(), reply, None, None).into_body(), 32).await?;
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
	let mut stream =
		with_idle_timeout(Body::from_stream(stream), Duration::from_millis(10)).into_data_stream();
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
	let g = Arc::new(Gateway::new(mirror, None)?);
	g.metadata.close();
	let response = request(g, "/npm/lodash", None).await?;
	assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
	assert!(!response.headers().contains_key(header::CACHE_CONTROL));

	let g = Arc::new(dedicated(
		"{npm: {demo: {url: 'https://127.0.0.1:1/', host: npm.example.com}}}",
	)?);
	g.metadata.close();
	let net = Network::new(vec![], false, true, false, &Default::default())?;
	let req = Request::get("/lodash")
		.header(header::HOST, "npm.example.com")
		.header(header::AUTHORIZATION, "Bearer local")
		.body(Body::empty())?;
	let response = exchange_with_gateway(g, net, req).await?;
	assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
	Ok(())
}

struct Registry<F>(F);

impl<F: Fn(&Url, &HeaderMap) -> &'static str> Transport for Registry<F> {
	async fn exchange(&self, url: &Url, req: Request<Body>) -> Result<Response<Incoming>> {
		use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

		assert_eq!(req.method(), &Method::GET);
		assert_eq!(
			req.uri().to_string(),
			&url[Position::BeforePath..Position::AfterQuery]
		);
		assert_eq!(
			req.headers()[header::HOST],
			&url[Position::BeforeHost..Position::AfterPort]
		);
		assert_eq!(req.headers()[header::ACCEPT_ENCODING], "identity");
		let reply = (self.0)(url, req.headers());

		// Обрыв тела при неверном Content-Length должен обработать настоящий HTTP-клиент.
		let (client, mut server) = tokio::io::duplex(8192);
		let serve = async move {
			let mut reader = BufReader::new(&mut server);
			let mut line = String::new();
			loop {
				line.clear();
				ensure!(
					reader.read_line(&mut line).await? > 0,
					"missing HTTP headers"
				);
				if line == "\r\n" {
					break;
				}
			}
			server.write_all(reply.as_bytes()).await?;
			Ok::<_, anyhow::Error>(())
		};
		let (response, ()) = tokio::try_join!(net::exchange(Box::new(client), req), serve)?;
		Ok(response)
	}
}

const BLOB: &str =
	"/v2/test/blobs/sha256:2689367b205c16ce32ed4200942b8b8b1e262dfc70d9bc9fbc77c49699a4f1df";
const BLOB_OK: &str = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";

fn cached_mirror(dir: &tempfile::TempDir) -> Result<(Gateway, Arc<Cache>)> {
	let c = Cache::open(serde_json::from_value(serde_json::json!({
		"enabled":true, "maxSize":"1MiB", "directory":dir.path()
	}))?)?;
	let cfg = noyalib::from_str(
		"listen: 127.0.0.1:8080\npublicUrl: https://mirror.example.com\nauth: {password: test}\n",
	)?;
	Ok((Gateway::new(cfg, Some(c.clone()))?, c))
}

#[test]
fn shared_oci_names_keep_distinct_digest_and_write_policies() -> Result<()> {
	for (name, valid) in [
		("team__1/sub--repo", true),
		("team/UPPER", false),
		("team/..", false),
		("trailing.", false),
	] {
		let uri = format!("/v2/{name}/manifests/latest").parse()?;
		assert_eq!(oci::parse(&uri).is_ok(), valid);
		assert_eq!(registry::allowed(&Method::GET, &uri, false), valid);
		assert_eq!(registry::allowed(&Method::PUT, &uri, true), valid);
		assert!(!registry::allowed(&Method::PUT, &uri, false));
	}
	let uri = format!("/v2/team/image/blobs/sha512:{}", "e".repeat(128)).parse()?;
	assert!(registry::allowed(&Method::GET, &uri, false));
	assert!(oci::parse(&uri).is_err());
	Ok(())
}

#[tokio::test]
async fn upstream_request_keeps_authority_port_and_upload_state() -> Result<()> {
	let url = Url::parse("https://registry.example:5000/v2/test/blobs/uploads/id?_state=x%3D")?;
	let mut headers = HeaderMap::new();
	let mut auth = HeaderValue::from_static("Bearer fixture");
	auth.set_sensitive(true);
	headers.insert(header::AUTHORIZATION, auth);
	headers.append(header::ACCEPT, "application/json".parse()?);
	headers.append(header::ACCEPT, "application/octet-stream".parse()?);
	let req = upstream_request(&url, Method::PATCH, &headers, Body::from("chunk"))?;
	assert_eq!(req.method(), Method::PATCH);
	assert_eq!(req.uri(), "/v2/test/blobs/uploads/id?_state=x%3D");
	assert_eq!(req.headers()[header::HOST], "registry.example:5000");
	assert_eq!(req.headers().get_all(header::ACCEPT).iter().count(), 2);
	assert!(req.headers()[header::AUTHORIZATION].is_sensitive());
	assert_eq!(to_bytes(req.into_body(), 32).await?, "chunk");
	Ok(())
}

#[tokio::test]
async fn oci_challenge_redirect_and_cache_hit() -> Result<()> {
	for token in [
		"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"token\":\"pull\"}",
		"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"access_token\":\"pull\"}",
	] {
		let dir = tempfile::tempdir()?;
		let (gateway, cache) = cached_mirror(&dir)?;
		let origin = BLOB.replacen("/v2/", "https://registry-1.docker.io/v2/library/", 1);
		let calls = std::cell::Cell::new(0);
		let registry = Registry(|url: &Url, headers: &HeaderMap| {
			let step = calls.get();
			calls.set(step + 1);
			if step == 2 {
				assert_eq!(headers[header::AUTHORIZATION], "Bearer pull");
				assert!(headers[header::AUTHORIZATION].is_sensitive());
			} else {
				assert!(!headers.contains_key(header::AUTHORIZATION));
			}
			match step {
				0 => {
					assert_eq!(url.as_str(), origin);
					"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Bearer realm=\"https://auth.docker.io/token\",service=\"registry.docker.io\",scope=\"other:push\"\r\nContent-Length: 0\r\n\r\n"
				}
				1 => {
					assert_eq!(
						url.as_str(),
						"https://auth.docker.io/token?service=registry.docker.io&scope=repository%3Alibrary%2Ftest%3Apull"
					);
					token
				}
				2 => {
					assert_eq!(url.as_str(), origin);
					"HTTP/1.1 307 Temporary Redirect\r\nLocation: https://production.cloudflare.docker.com/file?signature=ok\r\nContent-Length: 0\r\n\r\n"
				}
				3 => {
					assert_eq!(
						url.as_str(),
						"https://production.cloudflare.docker.com/file?signature=ok"
					);
					BLOB_OK
				}
				_ => panic!("unexpected fetch for cached blob"),
			}
		});
		let req = Request::get(BLOB)
			.header(header::AUTHORIZATION, "Bearer test")
			.body(())?;
		let metrics = Metrics::default();
		for _ in 0..2 {
			let reply = gateway.handle(&req, &metrics, &registry).await?;
			assert_eq!(reply.status(), StatusCode::OK);
			assert_eq!(to_bytes(reply.into_body(), 32).await?, "ok");
			assert_eq!(calls.get(), 4);
			assert_eq!(cache.stats().0, 1);
		}
	}
	Ok(())
}

#[tokio::test]
async fn oci_range_and_truncated_body_do_not_publish_a_blob() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let (gateway, cache) = cached_mirror(&dir)?;
	let metrics = Metrics::default();
	let mut req = Request::get(BLOB)
		.header(header::AUTHORIZATION, "Bearer test")
		.header(header::RANGE, "bytes=1-")
		.body(())?;
	let partial = Registry(|_: &Url, headers: &HeaderMap| {
		assert_eq!(headers[header::RANGE], "bytes=1-");
		"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 1-1/2\r\nContent-Length: 1\r\n\r\nk"
	});
	let reply = gateway.handle(&req, &metrics, &partial).await?;
	assert_eq!(reply.status(), StatusCode::PARTIAL_CONTENT);
	assert_eq!(reply.headers()[header::CONTENT_RANGE], "bytes 1-1/2");
	assert_eq!(to_bytes(reply.into_body(), 32).await?, "k");
	assert_eq!(cache.stats(), (0, 0, 0));

	req.headers_mut().remove(header::RANGE);
	let broken = Registry(|_: &Url, _: &HeaderMap| "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\no");
	let reply = gateway.handle(&req, &metrics, &broken).await?;
	assert_eq!(cache.stats().2, 1);
	assert!(to_bytes(reply.into_body(), 32).await.is_err());
	assert_eq!(cache.stats(), (0, 0, 0));

	let retry = Registry(|_: &Url, _: &HeaderMap| BLOB_OK);
	let reply = gateway.handle(&req, &metrics, &retry).await?;
	assert_eq!(to_bytes(reply.into_body(), 32).await?, "ok");
	assert_eq!(cache.stats().0, 1);
	Ok(())
}

#[tokio::test]
async fn oci_rejects_unexpected_token_and_redirect_origins() -> Result<()> {
	let source = Source::Oci(oci::parse(&BLOB.parse()?)?.unwrap());
	for response in [
		"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Bearer realm=\"https://other.example/token\"\r\nContent-Length: 0\r\n\r\n",
		"HTTP/1.1 302 Found\r\nLocation: https://other.example/file\r\nContent-Length: 0\r\n\r\n",
	] {
		let registry = Registry(|url: &Url, _: &HeaderMap| {
			assert_eq!(url, source.url());
			response
		});
		assert!(
			fetch(&registry, &source, &Method::GET, &HeaderMap::new())
				.await
				.is_err()
		);
	}
	Ok(())
}

#[tokio::test]
async fn helm_relative_links_use_the_redirected_index_url() -> Result<()> {
	let cfg = noyalib::from_str(
		"listen: 127.0.0.1:8080\npublicUrl: https://mirror.example.com\nauth: {enabled: false}\nsources: {helm: {demo: 'https://charts.test/repo/'}}",
	)?;
	let gateway = Gateway::new(cfg, None)?;
	let registry = Registry(|url: &Url, _: &HeaderMap| match url.path() {
		"/repo/index.yaml" => {
			"HTTP/1.1 302 Found\r\nLocation: releases/index.yaml\r\nContent-Length: 0\r\n\r\n"
		}
		"/repo/releases/index.yaml" => {
			"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nentries: {demo: [{urls: [chart.tgz]}]}"
		}
		_ => panic!("unexpected fetch {url}"),
	});
	let req = Request::get("/helm/demo/index.yaml").body(())?;
	let reply = gateway.handle(&req, &Metrics::default(), &registry).await?;
	let data = to_bytes(reply.into_body(), 1024).await?;
	let index: serde_json::Value = noyalib::from_slice(&data)?;
	let link = Url::parse(index["entries"]["demo"][0]["urls"][0].as_str().unwrap())?;
	assert_eq!(link.origin().ascii_serialization(), gateway.cfg.public_url);
	let route = gateway.cfg.sources.route(link.path(), None, false)?;
	assert_eq!(
		route.url.as_str(),
		"https://charts.test/repo/releases/chart.tgz"
	);
	Ok(())
}

#[tokio::test]
async fn npm_rewrites_only_complete_metadata_and_drops_origin_validators() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let (gateway, cache) = cached_mirror(&dir)?;
	let metrics = Metrics::default();
	let req = Request::get("/npm/foo")
		.header(header::AUTHORIZATION, "Bearer test")
		.header(header::RANGE, "bytes=0-5")
		.header(header::IF_NONE_MATCH, "\"upstream\"")
		.body(())?;
	let registry = Registry(|url: &Url, headers: &HeaderMap| {
		assert_eq!(url.as_str(), "https://registry.npmjs.org/foo");
		assert!(!headers.contains_key(header::RANGE));
		assert!(!headers.contains_key(header::IF_NONE_MATCH));
		assert!(!headers.contains_key(header::AUTHORIZATION));
		concat!(
			"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: \"upstream\"\r\n",
			"Accept-Ranges: bytes\r\nConnection: close\r\n\r\n",
			r#"{"dist":{"tarball":"https://registry.npmjs.org/foo/-/foo-1.tgz"}}"#
		)
	});
	let reply = gateway.handle(&req, &metrics, &registry).await?;
	assert_eq!(reply.status(), StatusCode::OK);
	assert!(!reply.headers().contains_key(header::ETAG));
	assert!(!reply.headers().contains_key(header::ACCEPT_RANGES));
	let bytes = to_bytes(reply.into_body(), 1024).await?;
	let doc: serde_json::Value = serde_json::from_slice(&bytes)?;
	assert_eq!(
		doc["dist"]["tarball"],
		"https://mirror.example.com/npm/foo/-/foo-1.tgz"
	);

	let partial = Registry(
		|_: &Url, _: &HeaderMap| "HTTP/1.1 206 Partial Content\r\nContent-Type: application/json\r\nContent-Length: 1\r\n\r\n{",
	);
	let reply = gateway.handle(&req, &metrics, &partial).await?;
	assert_eq!(reply.status(), StatusCode::RANGE_NOT_SATISFIABLE);
	assert_eq!(cache.stats(), (0, 0, 0));
	Ok(())
}

fn dedicated(sources: &str) -> Result<Gateway> {
	let sources = sources.replace(['\n', '\t'], " ");
	let cfg = crate::config::parse(&crate::engine::document(&format!(
		r#"
upstreams: [{{type: direct}}]
mirror:
  listen: 127.0.0.1:8443
  publicUrl: https://mirror.example.com
  tls: {{mode: manual, cert: test.pem, key: test.key}}
  auth: {{password: local}}
  sources: {sources}
"#
	))?)?;
	Gateway::new(cfg.mirror.unwrap(), None)
}

#[test]
fn dedicated_origins_are_unambiguous_and_legacy_sources_keep_their_paths() -> Result<()> {
	let g = dedicated(
		r#"{
		fixed: {node: 'https://nodejs.org/dist/', tool: {url: 'https://tools.example.test/', host: dl.example.com}},
		oci: {work: {url: 'https://registry.example.test/', port: 5443, auth: {mode: passthrough}, push: true}},
		npm: {work: {url: 'https://repo.example.test/npm/', host: npm.example.com, auth: {mode: service, token: abc}}}
	}"#,
	)?;
	let request = |host: &str| Request::get("/").header("Host", host).body(()).unwrap();
	for host in ["mirror.example.com", "mirror.example.com:443"] {
		assert!(g.endpoint(&request(host))?.is_none());
	}
	let repo = g.endpoint(&request("NPM.example.com"))?.unwrap();
	assert_eq!(repo.format, "npm");
	assert_eq!(repo.base.as_str(), "https://repo.example.test/npm/");
	assert!(
		matches!(&repo.access,sources::Access::Service(h) if h=="Bearer abc" && h.is_sensitive())
	);
	assert!(g.endpoint(&request("mirror.example.com:5443")).is_err());
	let secondary = g.at_port(5443);
	assert_eq!(
		secondary
			.endpoint(&request("mirror.example.com:5443"))?
			.unwrap()
			.format,
		"oci"
	);
	for host in [
		"mirror.example.com",
		"npm.example.com",
		"npm.example.com:5443",
		"mirror.example.com:5444",
		"mirror.example.com:bad",
	] {
		assert!(secondary.endpoint(&request(host)).is_err());
	}
	assert!(g.cfg.sources.route("/fixed/node/file", None, true).is_ok());
	assert!(g.cfg.sources.route("/fixed/tool/file", None, true).is_err());
	let mut double = request("mirror.example.com");
	double.headers_mut().append(
		header::HOST,
		header::HeaderValue::from_static("npm.example.com"),
	);
	assert!(g.endpoint(&double).is_err());
	Ok(())
}

#[test]
fn invalid_source_settings_never_fall_back_to_the_default_mirror() {
	for fields in [
		"",
		"port: 0",
		"port: 8443",
		"port: 443",
		"host: mirror.example.com",
		"host: other.example.com, port: 3001",
		"host: '*.example.com'",
		"host: 'example.com:123'",
		"port: 123, push: true",
		"port: 123, auth: {mode: service, token: secret}, push: true",
		"port: 123, auth: {mode: service, username: user}",
		"port: 123, auth: {mode: service, token: secret, username: user, password: test}",
		"port: 123, auth: {mode: passthrough, username: user}",
		"port: 123, auth: {mode: anonymous, token: secret}",
		"port: 123, tokenUrl: 'https://auth.example.com/'",
		"port: 123, uploadUrl: 'https://example.com/'",
		"port: 123, allowedIps: ['0.0.0.0/0']",
		"port: 123, ca: '/does/not/exist'",
	] {
		assert!(
			dedicated(&format!(
				"{{maven: {{company: {{url: 'https://repo.example.com/', {fields}}}}}}}"
			))
			.is_err(),
			"{fields}"
		);
	}
	for value in [
		"{unknown: {}}",
		"{oci: {a: 'https://example.org/'}}",
		"{oci: {a: {url: 'https://reg.example.com/v2/', port: 9000}}}",
		"{fixed: {a: {url: 'https://example.org/', port: 3000, auth: {mode: passthrough}, push: true}}}",
		"{oci: {a: {url: 'https://example.org', port: 3000}}, helm: {b: {url: 'https://example.com', port: 3000}}}",
		"{fixed: {a: {url: 'https://example.org', host: hub.example.org}, b: {url: 'https://example.com', host: hub.example.org}}}",
	] {
		assert!(dedicated(value).is_err(), "{value}");
	}
	for url in [
		"http://example.com",
		"https://user:test@example.com/",
		"https://mirror.example.com/foo",
		"https://example.com/foo?token=abc",
		"https://example.com/a/%2e%2e/b",
		"https://example.com/a%2f../b",
		"https://example.com/#fragment",
	] {
		assert!(
			dedicated(&format!("{{npm: {{a: {{url: '{url}', port: 3000}}}}}}")).is_err(),
			"{url}"
		);
	}
}

#[test]
fn service_requires_authenticated_clients_and_all_sources_require_tls() -> Result<()> {
	let doc = crate::engine::document(
		r#"
upstreams: [{type: direct}]
mirror:
  listen: 127.0.0.1:1443
  publicUrl: https://mirror.example.org
  tls: {mode: auto, domain: mirror.example.org}
  auth: {password: local}
  sources:
    maven:
      home: {url: 'https://origin.example.com/files/', port: 5443, auth: {mode: service, username: dev, password: test}}
"#,
	)?;
	let cfg = crate::config::parse(&doc)?;
	assert_eq!(
		cfg.mirror
			.unwrap()
			.additional_ports()
			.next()
			.unwrap()
			.port(),
		5443
	);
	for replacement in ["{enabled: false}", "{password: ''}"] {
		let mut bad = doc.clone();
		bad["mirror"]["auth"] = noyalib::from_str(replacement)?;
		assert!(crate::config::parse(&bad).is_err());
	}
	let mut bad = doc.clone();
	bad["mirror"]["tls"] = noyalib::from_str("{mode: off}")?;
	assert!(crate::config::parse(&bad).is_err());
	let mut collision = doc;
	collision
		.as_mapping_mut()
		.unwrap()
		.insert("http", noyalib::from_str("{listen: '127.0.0.1:5443'}")?);
	assert!(crate::config::parse(&collision).is_err());
	Ok(())
}

#[tokio::test]
async fn dedicated_tls_relay_checks_challenges_and_rewrites_metadata() -> Result<()> {
	use base64::{Engine as _, engine::general_purpose::STANDARD};
	use hyper_util::rt::TokioIo;
	use tokio_rustls::{
		TlsAcceptor,
		rustls::{ServerConfig, pki_types::PrivatePkcs8KeyDer},
	};
	let root = tempfile::tempdir()?;
	let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519)?;
	let cert = rcgen::CertificateParams::new(vec!["127.0.0.1".into()])?.self_signed(&key)?;
	let ca = root.path().join("ca.pem");
	std::fs::write(
		&ca,
		format!(
			"-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
			STANDARD.encode(cert.der())
		),
	)?;
	let tls = ServerConfig::builder_with_provider(crate::provider())
		.with_safe_default_protocol_versions()?
		.with_no_client_auth()
		.with_single_cert(
			vec![cert.der().clone()],
			PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
		)?;
	let acceptor = TlsAcceptor::from(Arc::new(tls));
	let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
	let base = format!("https://{}", listener.local_addr()?);
	let gateway = Arc::new(dedicated(&format!(
		r#"{{
		oci: {{
			personal: {{url: '{base}', host: hub.example.com, allowedIps: ['127.0.0.1/32'], ca: '{}', auth: {{mode: passthrough}}, push: true}},
			private: {{url: '{base}', host: service.example.com, allowedIps: ['127.0.0.1/32'], ca: '{}', auth: {{mode: service, username: bot, password: fixture}}}}
		}},
		cargo: {{rust: {{url: '{base}/cargo/', host: cargo.example.com, allowedIps: ['127.0.0.1/32'], ca: '{}', auth: {{mode: passthrough}}}}}}
	}}"#,
		ca.display(),
		ca.display(),
		ca.display()
	))?);
	let net = Network::new(
		vec![crate::config::Upstream::Direct],
		true,
		true,
		false,
		&Default::default(),
	)?;
	let service = tokio::spawn(async move {
		loop {
			let (socket, _) = listener.accept().await.unwrap();
			let accept = acceptor.clone();
			let origin = base.clone();
			tokio::spawn(async move {
				let io = accept.accept(socket).await.unwrap();
				let handler = hyper::service::service_fn(move |req: Request<Incoming>| {
					let base = origin.clone();
					async move {
						let auth = req
							.headers()
							.get(header::AUTHORIZATION)
							.and_then(|v| v.to_str().ok())
							.unwrap_or_default();
						let mut r = Response::builder();
						let data = match req.uri().path() {
							"/v2/" | "/v2/test/manifests/latest" if auth != "Bearer valid" => {
								r = r.status(401).header(
									header::WWW_AUTHENTICATE,
									format!(r#"Bearer realm="{base}/auth",service="repo""#),
								);
								String::new()
							}
							"/auth" => {
								if req.method() == Method::POST {
									let form =
										to_bytes(Body::new(req.into_body()), 1024).await.unwrap();
									assert!(form.starts_with(b"grant_type=password"));
									r#"{"token":"valid"}"#.into()
								} else {
									assert_eq!(auth, "Basic Ym90OmZpeHR1cmU=");
									assert!(
										req.uri()
											.query()
											.unwrap()
											.contains("repository%3Atest%3Apull")
									);
									r#"{"access_token":"valid"}"#.into()
								}
							}
							"/v2/test/manifests/latest" => "manifest".into(),
							"/v2/test/blobs/uploads/" => {
								assert_eq!(auth, "Bearer valid");
								r = r.status(202).header(
									header::LOCATION,
									format!("{base}/v2/test/blobs/uploads/abc?_state=def"),
								);
								String::new()
							}
							"/cargo/config.json" => {
								r = r
									.header(header::CONTENT_TYPE, "application/json")
									.header(header::ETAG, "original");
								format!(r#"{{"dl":"{base}/cargo/files"}}"#)
							}
							_ => panic!("unexpected request"),
						};
						Ok::<_, std::convert::Infallible>(r.body(Body::from(data)).unwrap())
					}
				});
				let _ = hyper::server::conn::http1::Builder::new()
					.serve_connection(TokioIo::new(io), handler)
					.await;
			});
		}
	});
	let send = |name: &str, method: Method, path: &str, auth: &str, data: &'static str| {
		let mut req = Request::builder()
			.method(method)
			.uri(path)
			.header(header::HOST, format!("{name}.example.com"));
		if !auth.is_empty() {
			req = req.header(header::AUTHORIZATION, auth);
		}
		if !data.is_empty() {
			req = req.header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
		}
		exchange_with_gateway(
			gateway.clone(),
			net.clone(),
			req.body(Body::from(data)).unwrap(),
		)
	};
	let r = send("hub", Method::GET, "/v2/", "", "").await?;
	assert_eq!(r.status(), 401);
	assert_eq!(
		r.headers()[header::WWW_AUTHENTICATE],
		r#"Bearer realm="https://hub.example.com/.retriever/oci/token",service="repo""#
	);
	let r = send(
		"hub",
		Method::POST,
		registry::TOKEN,
		"",
		"grant_type=password&username=test&password=fixture",
	)
	.await?;
	assert_eq!(r.status(), 200);
	assert_eq!(
		to_bytes(Body::new(r.into_body()), 1024).await?,
		r#"{"token":"valid"}"#
	);
	let r = send(
		"hub",
		Method::POST,
		"/v2/test/blobs/uploads/",
		"Bearer valid",
		"",
	)
	.await?;
	assert_eq!(r.status(), 202);
	assert_eq!(
		r.headers()[header::LOCATION],
		"https://hub.example.com/v2/test/blobs/uploads/abc?_state=def"
	);
	let r = send("service", Method::GET, "/v2/test/manifests/latest", "", "").await?;
	assert_eq!(r.status(), 401);
	let r = send(
		"service",
		Method::GET,
		"/v2/test/manifests/latest",
		"Bearer local",
		"",
	)
	.await?;
	assert_eq!(r.status(), 200);
	assert_eq!(to_bytes(Body::new(r.into_body()), 1024).await?, "manifest");
	let r = send("rust", Method::GET, "/config.json", "raw-token", "").await?;
	assert_eq!(r.status(), 421);
	let r = send("cargo", Method::GET, "/config.json", "raw-token", "").await?;
	assert_eq!(r.status(), 200);
	assert!(!r.headers().contains_key(header::ETAG));
	let config: serde_json::Value =
		serde_json::from_slice(&to_bytes(Body::new(r.into_body()), 1024).await?)?;
	assert_eq!(config["dl"], "https://cargo.example.com/files");
	assert_eq!(config["auth-required"], true);
	service.abort();
	Ok(())
}
