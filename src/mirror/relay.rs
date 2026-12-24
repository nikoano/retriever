use super::sources::{Access, Endpoint, safe_path};
use super::*;
use hyper::Uri;
use tokio::sync::OwnedSemaphorePermit;

fn unauthorized(oci: bool) -> Reply {
	let mut r = error(StatusCode::UNAUTHORIZED);
	r.headers_mut().insert(
		header::WWW_AUTHENTICATE,
		HeaderValue::from_static("Basic realm=\"Retriever\""),
	);
	if oci {
		r.headers_mut().insert(
			"docker-distribution-api-version",
			HeaderValue::from_static("registry/2.0"),
		);
	}
	r
}

fn one<'a>(headers: &'a HeaderMap, name: &str) -> Result<Option<&'a HeaderValue>> {
	let mut values = headers.get_all(name).iter();
	let value = values.next();
	ensure!(values.next().is_none(), "ambiguous header");
	Ok(value)
}

fn copy_headers(src: &HeaderMap, dst: &mut HeaderMap, names: &[&'static str]) {
	for &name in names {
		if let Some(value) = src.get(name) {
			dst.insert(name, value.clone());
		}
	}
}

fn content_type(h: &HeaderMap) -> &str {
	h.get(header::CONTENT_TYPE)
		.and_then(|v| v.to_str().ok())
		.unwrap_or_default()
}

fn identity(h: &HeaderMap) -> bool {
	h.get_all(header::CONTENT_ENCODING)
		.iter()
		.all(|v| v.as_bytes().eq_ignore_ascii_case(b"identity"))
}

fn auth_headers(ep: &Endpoint, src: &HeaderMap, method: &Method) -> Result<HeaderMap> {
	let mut headers = HeaderMap::new();
	match &ep.access {
		Access::Anonymous => {}
		Access::Service(v) => {
			headers.insert(header::AUTHORIZATION, v.clone());
		}
		Access::Passthrough => {
			let special = match (ep.format.as_str(), method) {
				("nuget", &Method::PUT) => Some("x-nuget-apikey"),
				("npm", &Method::PUT) => Some("npm-otp"),
				("gems", &Method::POST) => Some("otp"),
				_ => None,
			};
			for k in std::iter::once("authorization").chain(special) {
				if let Some(v) = one(src, k)? {
					ensure!(!v.as_bytes().is_empty(), "empty credential");
					let mut v = v.clone();
					v.set_sensitive(true);
					headers.insert(k, v);
				}
			}
		}
	}
	Ok(headers)
}

impl Endpoint {
	fn remote(&self, uri: &Uri, method: &Method) -> Result<Url> {
		if *method == Method::POST
			&& self.format == "pypi"
			&& let Some(url) = &self.upload_url
		{
			return Ok(url.clone());
		}
		let resource = uri.path_and_query().context("missing path")?.as_str();
		let url = Url::parse(&format!(
			"{}{}",
			self.base,
			resource.strip_prefix('/').context("relative path")?
		))?;
		ensure!(
			url.origin() == self.base.origin()
				&& url.path().starts_with(self.base.path())
				&& url.fragment().is_none(),
			"outside repository"
		);
		Ok(url)
	}

	fn local(&self, url: &Url) -> Result<HeaderValue> {
		ensure!(
			url.origin() == self.base.origin()
				&& url.username().is_empty()
				&& url.password().is_none()
				&& url.fragment().is_none()
				&& safe_path(url.path()),
			"untrusted destination"
		);
		let path = url[Position::BeforePath..]
			.strip_prefix(self.base.path())
			.context("outside repository")?;
		Ok(format!("{}{path}", self.public).parse()?)
	}

	fn cdn(&self, url: &Url) -> bool {
		if url.scheme() != "https"
			|| url.port().is_some()
			|| !url.username().is_empty()
			|| url.password().is_some()
			|| url.fragment().is_some()
		{
			return false;
		}
		let host = url.host_str().unwrap_or_default();
		let origin = self.base.host_str().unwrap_or_default();
		match self.format.as_str() {
			"oci" => oci::cdn_allowed(origin, host),
			"github" => {
				origin == "github.com"
					&& matches!(
						host,
						"release-assets.githubusercontent.com"
							| "objects.githubusercontent.com"
							| "github-releases.githubusercontent.com"
					)
			}
			_ => false,
		}
	}

	async fn send(
		&self,
		net: &Network,
		url: &Url,
		method: Method,
		headers: &HeaderMap,
		body: Body,
	) -> Result<Response<Incoming>> {
		let req = upstream_request(url, method, headers, body)?;
		let io = net
			.repository_socket(url, &self.allowed_ips, &self.tls)
			.await?;
		net::exchange(io, req).await
	}

	async fn token(&self, net: &Network, req: Request<Incoming>) -> Result<Reply> {
		let (parts, body) = req.into_parts();
		let headers = auth_headers(self, &parts.headers, &parts.method)?;
		let form = if parts.method == Method::POST {
			if !content_type(&parts.headers)
				.split(';')
				.next()
				.unwrap_or("")
				.trim()
				.eq_ignore_ascii_case("application/x-www-form-urlencoded")
			{
				return Ok(error(StatusCode::UNSUPPORTED_MEDIA_TYPE));
			}
			let Ok(data) = timeout(BODY_IDLE, to_bytes(Body::new(body), 65536)).await? else {
				return Ok(error(StatusCode::PAYLOAD_TOO_LARGE));
			};
			Some(data)
		} else {
			None
		};
		// Пароль идёт только на заранее разрешённый адрес выдачи токена.
		let probe = self
			.send(
				net,
				&self.base.join("v2/")?,
				Method::GET,
				&HeaderMap::new(),
				Body::empty(),
			)
			.await?;
		ensure!(
			probe.status() == StatusCode::UNAUTHORIZED,
			"registry did not request authentication"
		);
		let challenge = registry::challenge(probe.headers(), &self.base, self.token_url.as_ref())?
			.context("missing registry challenge")?;
		let Ok((url, encoded)) = challenge.token(&parts.uri, form.as_deref(), self.push) else {
			return Ok(error(StatusCode::FORBIDDEN));
		};
		let mut headers = headers;
		let body = if let Some(form) = encoded {
			headers.insert(
				header::CONTENT_TYPE,
				HeaderValue::from_static("application/x-www-form-urlencoded"),
			);
			Body::from(form)
		} else {
			Body::empty()
		};
		let res = self.send(net, &url, parts.method, &headers, body).await?;
		ensure!(!res.status().is_redirection(), "forbidden token redirect");
		let status = res.status();
		let mut r = Response::new(with_idle_timeout(Body::new(res.into_body()), BODY_IDLE));
		*r.status_mut() = status;
		r.headers_mut().insert(
			header::CONTENT_TYPE,
			HeaderValue::from_static("application/json"),
		);
		Ok(r)
	}

	async fn pull_token(
		&self,
		net: &Network,
		challenge: oci::Challenge,
		uri: &Uri,
	) -> Result<HeaderValue> {
		let url = challenge.pull(uri)?;
		let headers = auth_headers(self, &HeaderMap::new(), &Method::GET)?;
		let res = self
			.send(net, &url, Method::GET, &headers, Body::empty())
			.await?;
		registry_token(res).await
	}
}

impl Gateway {
	pub(super) fn endpoint<B>(&self, req: &Request<B>) -> Result<Option<&Endpoint>> {
		if self.endpoints.is_empty() {
			return Ok(None);
		}
		let host = one(req.headers(), "host")?
			.context("missing host")?
			.to_str()?;
		let matches = |addr: &str| {
			host.eq_ignore_ascii_case(addr)
				|| host.strip_suffix(":443").is_some_and(|h| {
					h.eq_ignore_ascii_case(addr) && (addr.ends_with(']') || !addr.contains(':'))
				})
		};
		if self.port.is_none()
			&& self
				.cfg
				.public_url
				.strip_prefix("https://")
				.is_some_and(matches)
		{
			return Ok(None);
		}
		self.endpoints
			.iter()
			.find(|ep| {
				ep.port == self.port
					&& matches(&ep.public[Position::BeforeHost..Position::AfterPort])
			})
			.map(Some)
			.context("unknown endpoint")
	}

	async fn slot(&self) -> Result<OwnedSemaphorePermit> {
		Ok(timeout(METADATA_WAIT, self.metadata.clone().acquire_owned()).await??)
	}

	pub(super) async fn relay(
		&self,
		req: Request<Incoming>,
		net: &Network,
		ep: &Endpoint,
	) -> Result<Reply> {
		let uri = req.uri();
		let method = req.method();
		let read = matches!(*method, Method::GET | Method::HEAD);
		let oci = ep.format == "oci";
		let pass = matches!(ep.access, Access::Passthrough);
		if uri.authority().is_some()
			|| uri.scheme().is_some()
			|| !safe_path(uri.path())
			|| one(req.headers(), "authorization").is_err()
		{
			return Ok(error(StatusCode::BAD_REQUEST));
		}
		if !pass && self.login(req.headers()).is_err() {
			return Ok(unauthorized(oci));
		}
		let allowed = if oci {
			registry::allowed(method, uri, ep.push)
		} else {
			artifacts::allowed(&ep.format, method, uri, ep.push)
		};
		if !allowed {
			return Ok(error(StatusCode::METHOD_NOT_ALLOWED));
		}
		if oci && uri.path() == registry::TOKEN {
			return if pass {
				ep.token(net, req).await
			} else {
				Ok(error(StatusCode::FORBIDDEN))
			};
		}
		let (parts, incoming) = req.into_parts();
		let (method, uri, src) = (parts.method, parts.uri, parts.headers);
		let Ok(auth) = auth_headers(ep, &src, &method) else {
			return Ok(error(StatusCode::BAD_REQUEST));
		};
		if !read {
			if !ep.push || !pass {
				return Ok(error(StatusCode::FORBIDDEN));
			}
			if !auth.contains_key(header::AUTHORIZATION) && !auth.contains_key("x-nuget-apikey") {
				return Ok(unauthorized(oci));
			}
			if !identity(&src) {
				return Ok(error(StatusCode::UNSUPPORTED_MEDIA_TYPE));
			}
		}
		let metadata = artifacts::rewrites(&ep.format, &uri, "");
		let mut headers = upstream_headers(&src, metadata);
		headers.extend(auth);
		let url = ep.remote(&uri, &method)?;
		let body = if read {
			Body::empty()
		} else {
			if ep.format == "npm" {
				let Ok(slot) = self.slot().await else {
					return Ok(error(StatusCode::SERVICE_UNAVAILABLE));
				};
				let Ok(bytes) =
					timeout(BODY_IDLE, to_bytes(Body::new(incoming), METADATA_LIMIT)).await?
				else {
					return Ok(error(StatusCode::PAYLOAD_TOO_LARGE));
				};
				let (base, public, target) = (ep.base.clone(), ep.public.clone(), uri.clone());
				let Ok(data) = tokio::task::spawn_blocking(move || {
					artifacts::rewrite_publish(&target, &bytes, &base, &public)
				})
				.await?
				else {
					return Ok(error(StatusCode::BAD_REQUEST));
				};
				headers.insert(
					header::CONTENT_TYPE,
					HeaderValue::from_static("application/json"),
				);
				Body::from(bytes::Bytes::from_owner(MetadataBody { data, _slot: slot }))
			} else {
				copy_headers(
					&src,
					&mut headers,
					&[
						"content-type",
						"content-length",
						"content-range",
						"digest",
						"docker-content-digest",
						"x-checksum-sha1",
						"x-checksum-md5",
						"x-checksum-sha256",
						"x-checksum-sha512",
					],
				);

				with_idle_timeout(Body::new(incoming), BODY_IDLE)
			}
		};
		let slot = if metadata && method == Method::GET {
			let Ok(slot) = self.slot().await else {
				return Ok(error(StatusCode::SERVICE_UNAVAILABLE));
			};
			Some(slot)
		} else {
			None
		};
		let mut res = ep.send(net, &url, method.clone(), &headers, body).await?;
		if !pass && oci && res.status() == StatusCode::UNAUTHORIZED {
			let Some(challenge) =
				registry::challenge(res.headers(), &ep.base, ep.token_url.as_ref())?
			else {
				return Ok(error(StatusCode::FORBIDDEN));
			};
			let Ok(token) = ep.pull_token(net, challenge, &uri).await else {
				return Ok(error(StatusCode::FORBIDDEN));
			};
			headers.insert(header::AUTHORIZATION, token);
			res = ep
				.send(net, &url, method.clone(), &headers, Body::empty())
				.await?;
		}
		if res.status() == StatusCode::UNAUTHORIZED && !pass {
			return Ok(error(StatusCode::FORBIDDEN));
		}
		// Подписанные URL хранилищ читаем сами и без учётных данных источника.
		if res.status().is_redirection()
			&& read
			&& let Some(dest) = res.headers().get(header::LOCATION)
		{
			let dest = url.join(dest.to_str()?)?;
			if ep.cdn(&dest) {
				res = send(
					net,
					&dest,
					method.clone(),
					&upstream_headers(&src, false),
					None,
				)
				.await?;
				ensure!(
					!res.status().is_redirection(),
					"unexpected storage redirect"
				);
			}
		}
		let status = res.status();
		let mut reply = Response::new(Body::empty());
		*reply.status_mut() = status;
		let out = reply.headers_mut();
		let h = res.headers();
		if oci
			&& read
			&& status == StatusCode::OK
			&& let Some(link) = oci::next_link(&url, &uri, h)
		{
			out.insert(header::LINK, link.parse()?);
		}
		copy_headers(
			h,
			out,
			&[
				"content-type",
				"docker-distribution-api-version",
				"docker-content-digest",
				"docker-upload-uuid",
				"retry-after",
				"range",
				"ratelimit-limit",
				"ratelimit-remaining",
				"oci-subject",
			],
		);
		if let Some(loc) = h.get(header::LOCATION) {
			let dest = url.join(loc.to_str()?)?;
			if let Ok(local) = ep.local(&dest) {
				out.insert(header::LOCATION, local);
			} else {
				ensure!(!status.is_redirection(), "untrusted redirect");
			}
		}
		if pass && status == StatusCode::UNAUTHORIZED {
			let value = if oci
				&& let Some(challenge) = registry::challenge(h, &ep.base, ep.token_url.as_ref())?
			{
				challenge.local(&ep.public, ep.push)?
			} else if !oci
				&& h.get(header::WWW_AUTHENTICATE)
					.is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"OTP"))
			{
				HeaderValue::from_static("OTP")
			} else {
				HeaderValue::from_static("Basic realm=\"Registry\"")
			};
			out.insert(header::WWW_AUTHENTICATE, value);
		}
		let rewrite = read
			&& status == StatusCode::OK
			&& artifacts::rewrites(&ep.format, &uri, content_type(h));
		if rewrite {
			if let Some(status) = rewritten_precondition(&src) {
				*reply.status_mut() = status;
				return Ok(reply);
			}
			ensure!(identity(h), "unexpected compressed metadata");
			if method == Method::GET {
				// Некоторые ответы NuGet распознаются только по Content-Type.
				let permit = match slot {
					Some(slot) => Ok(slot),
					None => self.slot().await,
				};
				let Ok(slot) = permit else {
					return Ok(error(StatusCode::SERVICE_UNAVAILABLE));
				};
				let bytes = timeout(
					BODY_IDLE,
					to_bytes(Body::new(res.into_body()), METADATA_LIMIT),
				)
				.await??;
				let (format, base, public) =
					(ep.format.clone(), ep.base.clone(), ep.public.clone());
				let authenticated = pass || self.cfg.auth.enabled;
				let data = tokio::task::spawn_blocking(move || {
					artifacts::rewrite(&format, &uri, &bytes, &base, &public, authenticated)
				})
				.await??;
				*reply.body_mut() =
					Body::from(bytes::Bytes::from_owner(MetadataBody { data, _slot: slot }));
			}
		} else {
			copy_headers(
				h,
				out,
				&[
					"content-length",
					"content-encoding",
					"content-range",
					"accept-ranges",
					"etag",
					"last-modified",
					"digest",
					"x-checksum-sha1",
					"x-checksum-sha256",
					"x-checksum-md5",
				],
			);
			if method != Method::HEAD {
				*reply.body_mut() = with_idle_timeout(Body::new(res.into_body()), BODY_IDLE);
			}
		}
		Ok(reply)
	}
}
