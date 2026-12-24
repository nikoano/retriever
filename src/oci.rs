use anyhow::{Context, Result, bail, ensure};
use hyper::{
	Uri,
	header::{self, HeaderMap},
};
use regex::Regex;
use std::{collections::BTreeMap, sync::LazyLock};
use url::{Position, Url};

pub(crate) fn repository(name: &str) -> bool {
	static NAME: LazyLock<Regex> =
		LazyLock::new(|| Regex::new(r"^[a-z0-9]+(?:(?:[._/]|__|-+)[a-z0-9]+)*$").unwrap());
	name.len() <= 255 && NAME.is_match(name)
}

pub(crate) fn tag(name: &str) -> bool {
	static TAG: LazyLock<Regex> =
		LazyLock::new(|| Regex::new(r"^[a-zA-Z0-9_][a-zA-Z0-9_.-]{0,127}$").unwrap());
	TAG.is_match(name)
}

pub(crate) fn digest(value: &str) -> Option<(&str, &str)> {
	let (algorithm, hex) = value.split_once(':')?;
	let valid = matches!(
		(algorithm, hex.len()),
		("sha256", 64) | ("sha384", 96) | ("sha512", 128)
	) && hex.bytes().all(|b| b.is_ascii_hexdigit());
	valid.then_some((algorithm, hex))
}

pub struct Route {
	pub url: Url,
	pub digest: Option<String>,
	name: String,
}
pub(crate) fn cdn_allowed(registry: &str, host: &str) -> bool {
	match registry {
		"quay.io" => host.ends_with(".quay.io"),
		"ghcr.io" => host == "pkg-containers.githubusercontent.com",
		"registry-1.docker.io" => {
			matches!(
				host,
				"production.cloudflare.docker.com" | "production.cloudfront.docker.com"
			) || host.ends_with(".r2.cloudflarestorage.com")
		}
		"registry.k8s.io" => {
			host.ends_with("-docker.pkg.dev")
				|| matches!(host, "storage.googleapis.com" | "cdn.registry.k8s.io")
		}
		_ => false,
	}
}
fn registry(key: &str) -> Option<&'static str> {
	match key {
		"docker.io" | "registry-1.docker.io" | "docker" => Some("registry-1.docker.io"),
		"ghcr.io" | "ghcr" => Some("ghcr.io"),
		"quay.io" | "quay" => Some("quay.io"),
		"registry.k8s.io" | "k8s" => Some("registry.k8s.io"),
		_ => None,
	}
}
pub fn parse(uri: &Uri) -> Result<Option<Route>> {
	let mut params = url::form_urlencoded::parse(uri.query().unwrap_or("").as_bytes())
		.filter(|(k, _)| k == "ns");
	let ns = params
		.next()
		.map(|(_, v)| registry(&v).context("unsupported registry"))
		.transpose()?;
	ensure!(params.next().is_none(), "duplicate ns");
	if matches!(uri.path(), "/v2" | "/v2/") {
		return Ok(None);
	}
	let raw = uri.path().strip_prefix("/v2/").context("expected /v2/")?;
	let (host, path) = if let Some(h) = ns {
		(h, raw)
	} else if let Some((head, tail)) = raw.split_once('/')
		&& let Some(h) = registry(head)
	{
		(h, tail)
	} else {
		// Без ns и явного префикса используем только Docker Hub.
		("registry-1.docker.io", raw)
	};
	let mut parts = path.rsplitn(3, '/');
	let reference = parts.next().unwrap();
	let kind = parts.next().context("missing endpoint")?;
	let mut name = parts.next().context("missing repository")?.to_owned();
	ensure!(repository(&name), "invalid repository");
	if host == "registry-1.docker.io" && !name.contains('/') {
		name = format!("library/{name}");
	}
	// Публичное зеркало проверяет SHA-256 при записи в кеш.
	let digest = match digest(reference) {
		Some(("sha256", hex)) => Some(hex.to_ascii_lowercase()),
		_ => None,
	};
	match kind {
		"tags" if reference == "list" => {}
		"blobs" if digest.is_some() => {}
		"manifests" if digest.is_some() || tag(reference) => {}
		_ => bail!("unsupported registry request"),
	}
	let mut url = Url::parse(&format!("https://{host}/v2/{name}/{kind}/{reference}"))?;
	if kind == "tags" {
		for (key, value) in url::form_urlencoded::parse(uri.query().unwrap_or("").as_bytes()) {
			if matches!(&*key, "n" | "last") {
				url.query_pairs_mut().append_pair(&key, &value);
			}
		}
	}
	Ok(Some(Route { url, digest, name }))
}
pub(crate) fn next_link(url: &Url, uri: &Uri, headers: &HeaderMap) -> Option<String> {
	let (prefix, item) = url.path().rsplit_once('/')?;
	let referrers = prefix.ends_with("/referrers") && digest(item).is_some();
	if !referrers && !url.path().ends_with("/tags/list") {
		return None;
	}
	static NEXT: LazyLock<Regex> = LazyLock::new(|| {
		Regex::new(r#"(?i)^<([^<>\s]+)>\s*;\s*rel\s*=\s*(?:"next"|next)$"#).unwrap()
	});
	let mut links = headers
		.get_all(header::LINK)
		.iter()
		.filter_map(|v| v.to_str().ok())
		.flat_map(|v| v.split(','))
		.filter_map(|v| NEXT.captures(v.trim()).map(|c| c.extract::<1>().1[0]));
	let (path, query) = links.next()?.split_once('?')?;
	if links.next().is_some()
		|| !(path.is_empty()
			|| path.strip_prefix("./").unwrap_or(path) == item
			|| path == url.path()
			|| path == &url[..Position::AfterPath])
	{
		return None;
	}

	// Реестр задаёт только позицию в списке. Путь, ns и фильтр принадлежат запросу клиента.
	let (mut size, mut last, mut artifact) = (None, None, None);
	for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
		match key.as_ref() {
			"last"
				if last.is_none()
					&& if referrers {
						digest(&value).is_some()
					} else {
						tag(&value)
					} =>
			{
				last = Some(value)
			}
			"n" if size.is_none()
				&& value.bytes().all(|c| c.is_ascii_digit())
				&& value.parse::<u64>().is_ok_and(|v| v > 0) =>
			{
				size = Some(value)
			}
			"artifactType" if referrers && artifact.is_none() => artifact = Some(value),
			_ => return None,
		}
	}
	let last = last?;
	let mut params = url::form_urlencoded::Serializer::new(String::new());
	for (key, value) in url::form_urlencoded::parse(uri.query().unwrap_or("").as_bytes()) {
		if key == "ns" {
			params.append_pair("ns", &value);
		} else if key == "artifactType" && referrers {
			if artifact.take().is_some_and(|v| v != value) {
				return None;
			}
			params.append_pair("artifactType", &value);
		} else if key == "last" && value == last {
			return None;
		}
	}
	if artifact.is_some() {
		return None;
	}
	if let Some(size) = size {
		params.append_pair("n", &size);
	}
	params.append_pair("last", &last);
	Some(format!(
		r#"<{}?{}>; rel="next""#,
		uri.path(),
		params.finish()
	))
}

impl Route {
	pub fn redirect_allowed(&self, u: &Url) -> bool {
		if u.scheme() != "https"
			|| u.port().is_some()
			|| !u.username().is_empty()
			|| u.password().is_some()
		{
			return false;
		}
		let host = u.host_str().unwrap_or_default();
		if u.origin() == self.url.origin() {
			return u.path().starts_with("/v2/");
		}
		cdn_allowed(self.url.host_str().unwrap(), host)
	}
	pub fn token_url(&self, headers: &HeaderMap) -> Result<Url> {
		let realm = builtin_realm(&self.url).context("unsupported registry authentication")?;
		let auth = Challenge::parse(headers, Url::parse(realm)?, self.url.host_str().unwrap())?
			.context("expected Bearer challenge")?;
		Ok(auth.pull_url(&self.name))
	}
}

pub(crate) fn builtin_realm(base: &Url) -> Option<&'static str> {
	match (base.host_str()?, base.port()) {
		("registry-1.docker.io", None) => Some("https://auth.docker.io/token"),
		("ghcr.io", None) => Some("https://ghcr.io/token"),
		("quay.io", None) => Some("https://quay.io/v2/auth"),
		_ => None,
	}
}

pub(crate) struct Challenge {
	pub(crate) realm: Url,
	pub(crate) service: String,
	pub(crate) scope: Option<String>,
}

fn parameters(headers: &HeaderMap) -> Result<Option<BTreeMap<String, &str>>> {
	let mut values = headers.get_all(header::WWW_AUTHENTICATE).iter();
	let field = values
		.next()
		.context("missing registry challenge")?
		.to_str()?;
	ensure!(values.next().is_none(), "ambiguous registry challenge");
	let (scheme, mut rest) = field
		.trim()
		.split_once(' ')
		.context("invalid registry challenge")?;
	let basic = scheme.eq_ignore_ascii_case("Basic");
	ensure!(
		basic || scheme.eq_ignore_ascii_case("Bearer"),
		"invalid registry challenge"
	);
	static PARAM: LazyLock<Regex> =
		LazyLock::new(|| Regex::new(r#"^([a-zA-Z0-9_-]+)\s*=\s*"([^"\\]*)"\s*(?:,|$)"#).unwrap());
	let mut fields = BTreeMap::new();
	while !rest.is_empty() {
		rest = rest.trim_start();
		let part = PARAM.captures(rest).context("invalid registry challenge")?;
		let (prefix, [name, value]) = part.extract();
		ensure!(
			fields.insert(name.to_ascii_lowercase(), value).is_none(),
			"duplicate registry parameter"
		);
		rest = &rest[prefix.len()..];
	}
	Ok((!basic).then_some(fields))
}

impl Challenge {
	pub(crate) fn parse(
		headers: &HeaderMap,
		realm: Url,
		default_service: &str,
	) -> Result<Option<Self>> {
		let Some(fields) = parameters(headers)? else {
			return Ok(None);
		};
		// Пароль можно отправлять только на заранее известный адрес.
		ensure!(
			realm.scheme() == "https"
				&& realm.username().is_empty()
				&& realm.password().is_none()
				&& realm.query().is_none()
				&& realm.fragment().is_none()
				&& fields.get("realm") == Some(&realm.as_str()),
			"untrusted registry token service"
		);
		let service = fields.get("service").copied().unwrap_or(default_service);
		ensure!(
			service
				.bytes()
				.all(|b| b.is_ascii_graphic() && b != b'"' && b != b'\\'),
			"invalid registry service name"
		);
		Ok(Some(Challenge {
			realm,
			service: service.into(),
			scope: fields.get("scope").map(|v| v.to_string()),
		}))
	}

	// Для служебного и анонимного доступа используем своё имя репозитория и только pull.
	pub(crate) fn pull_url(&self, name: &str) -> Url {
		let mut token = self.realm.clone();
		if !self.service.is_empty() {
			token
				.query_pairs_mut()
				.append_pair("service", &self.service);
		}
		if !name.is_empty() {
			token
				.query_pairs_mut()
				.append_pair("scope", &format!("repository:{name}:pull"));
		}
		token
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	fn next(request: &str, links: &[&str]) -> Option<String> {
		let uri = request.parse::<Uri>().unwrap();
		let mut headers = header::HeaderMap::new();
		for link in links {
			headers.append(header::LINK, link.parse().unwrap());
		}
		next_link(&parse(&uri).unwrap().unwrap().url, &uri, &headers)
	}

	#[test]
	fn tags_next_page_keeps_client_route() {
		for (request, link, expected) in [
			(
				"/v2/ghcr.io/a/b/tags/list?n=2",
				r#"<https://ghcr.io/v2/a/b/tags/list?last=v1.2-rc_1&n=2>; rel="next""#,
				"/v2/ghcr.io/a/b/tags/list?n=2&last=v1.2-rc_1",
			),
			(
				"/v2/alpine/tags/list?n=5&last=1&ns=docker.io",
				"</v2/library/alpine/tags/list?n=5&last=2>;rel=next",
				"/v2/alpine/tags/list?ns=docker.io&n=5&last=2",
			),
			(
				"/v2/redis/tags/list",
				"<https://registry-1.docker.io/v2/library/redis/tags/list?last=7>; rel=next",
				"/v2/redis/tags/list?last=7",
			),
			(
				"/v2/quay/team/name/tags/list",
				"<list?last=first>; rel=prev, <?last=second&n=10>; REL=Next",
				"/v2/quay/team/name/tags/list?n=10&last=second",
			),
			(
				"/v2/a/b/tags/list?ns=ghcr.io",
				"<list?last=v3>; rel=next",
				"/v2/a/b/tags/list?ns=ghcr.io&last=v3",
			),
		] {
			let page = next(request, &["<?last=old>; rel=prev", link]).unwrap();
			assert_eq!(page, format!(r#"<{expected}>; rel="next""#));
			let route = |s: &str| parse(&s.parse().unwrap()).unwrap().unwrap().url;
			assert_eq!(route(request).path(), route(expected).path());
			assert_eq!(route(request).origin(), route(expected).origin());
		}
	}

	#[test]
	fn tags_reject_unrelated_or_invalid_links() {
		let request = "/v2/ghcr.io/a/b/tags/list?last=prior";
		for target in [
			"https://quay.io/v2/a/b/tags/list?last=v2",
			"http://ghcr.io/v2/a/b/tags/list?last=v2",
			"https://user@ghcr.io/v2/a/b/tags/list?last=v2",
			"//other.example/v2/a/b/tags/list?last=v2",
			"/v2/a/c/tags/list?last=v2",
			"/v2/a/b/manifests/v2?last=v2",
			"?last=v2&ns=docker.io",
			"?last=v2&other=x",
			"?last=v2#fragment",
			"?last=v2&last=v3",
			"?last=v2&n=2&n=3",
			"?last=v2&n=-1",
			"?last=v2&n=0",
			"?last=v 2",
			"?last=v%202",
			"?last=prior",
			"?last=",
			"?n=10",
		] {
			assert_eq!(
				next(request, &[&format!("<{target}>; rel=next")]),
				None,
				"{target}"
			);
		}
		let link = "<?last=v2>; rel=next";
		assert_eq!(next(request, &["<?last=v2>; rel=prev"]), None);
		assert_eq!(next(request, &[link, "<?last=v3>; rel=next"]), None);
		assert_eq!(next("/v2/ghcr.io/a/b/manifests/latest", &[link]), None);
	}

	#[test]
	fn public_mirror_only_accepts_a_single_builtin_token_realm() -> Result<()> {
		let mut h = header::HeaderMap::new();
		let request = |path: &str| parse(&path.parse().unwrap()).unwrap().unwrap();
		let hub = request("/v2/docker/alpine/manifests/latest");
		h.insert(
			header::WWW_AUTHENTICATE,
			r#"Bearer realm="https://auth.docker.io/token",scope="repository:other/image:push""#
				.parse()?,
		);
		assert_eq!(
			hub.token_url(&h)?.as_str(),
			"https://auth.docker.io/token?service=registry-1.docker.io&scope=repository%3Alibrary%2Falpine%3Apull"
		);
		h.append(
			header::WWW_AUTHENTICATE,
			r#"Bearer realm="https://other.example/token""#.parse()?,
		);
		assert!(hub.token_url(&h).is_err());
		for invalid in [
			r#"Bearer realm="https://other.example/token", realm="https://auth.docker.io/token""#,
			r#"Bearer realm="https://registry-1.docker.io/auth""#,
			r#"Basic realm="https://auth.docker.io/token""#,
		] {
			h.insert(header::WWW_AUTHENTICATE, invalid.parse()?);
			assert!(hub.token_url(&h).is_err());
		}
		h.insert(
			header::WWW_AUTHENTICATE,
			r#"Bearer realm="https://registry.k8s.io/auth""#.parse()?,
		);
		assert!(
			request("/v2/registry.k8s.io/test/manifests/latest")
				.token_url(&h)
				.is_err()
		);
		Ok(())
	}

	#[test]
	fn namespace() {
		let route = |s: &str| parse(&s.parse().unwrap()).unwrap().unwrap().url.to_string();
		assert_eq!(
			route("/v2/ghcr.io/a/b/manifests/1"),
			"https://ghcr.io/v2/a/b/manifests/1"
		);
		assert_eq!(
			route("/v2/quay/name/manifests/latest?ns=docker.io"),
			"https://registry-1.docker.io/v2/quay/name/manifests/latest"
		);
		assert_eq!(
			route("/v2/redis/manifests/latest"),
			"https://registry-1.docker.io/v2/library/redis/manifests/latest"
		);
		for path in [
			"/v2/foo/blob/xx",
			"/v2/x/blobs/uploads/",
			"/v2/?ns=127.0.0.1",
			"/v2/foo/manifests/1?ns=quay.io&ns=ghcr.io",
			"/v2/../foo/manifests/latest",
		] {
			assert!(parse(&path.parse().unwrap()).is_err())
		}
	}
}
