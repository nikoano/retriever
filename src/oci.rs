use anyhow::{Context, Result, bail, ensure};
use hyper::{Uri, header};
use regex::Regex;
use std::sync::LazyLock;
use url::{Position, Url};

static TAG: LazyLock<Regex> =
	LazyLock::new(|| Regex::new(r"^[a-zA-Z0-9_][a-zA-Z0-9_.-]{0,127}$").unwrap());

pub struct Route {
	pub url: Url,
	pub digest: Option<String>,
	name: String,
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
	static NAME: LazyLock<Regex> =
		LazyLock::new(|| Regex::new(r"^[a-z0-9]+(?:(?:[._/]|__|-+)[a-z0-9]+)*$").unwrap());
	ensure!(
		name.len() <= 255 && NAME.is_match(&name),
		"invalid repository"
	);
	if host == "registry-1.docker.io" && !name.contains('/') {
		name = format!("library/{name}");
	}
	let digest = reference
		.strip_prefix("sha256:")
		.filter(|h| h.len() == 64 && h.bytes().all(|c| c.is_ascii_hexdigit()))
		.map(str::to_ascii_lowercase);
	match kind {
		"tags" if reference == "list" => {}
		"blobs" if digest.is_some() => {}
		"manifests" if digest.is_some() || TAG.is_match(reference) => {}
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
impl Route {
	pub fn next_link(&self, uri: &Uri, headers: &header::HeaderMap) -> Option<String> {
		if !self.url.path().ends_with("/tags/list") {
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
			|| !(matches!(path, "" | "list" | "./list")
				|| path == self.url.path()
				|| path == &self.url[..Position::AfterPath])
		{
			return None;
		}

		// Реестр задаёт только позицию в списке. Путь и ns принадлежат запросу клиента.
		let (mut size, mut last) = (None, None);
		for field in query.split('&') {
			match field.split_once('=')? {
				("last", tag) if last.is_none() && TAG.is_match(tag) => last = Some(tag),
				("n", n)
					if size.is_none()
						&& n.bytes().all(|c| c.is_ascii_digit())
						&& n.parse::<u64>().is_ok_and(|v| v > 0) =>
				{
					size = Some(n)
				}
				_ => return None,
			}
		}
		let last = last?;
		let mut params = url::form_urlencoded::Serializer::new(String::new());
		for (key, value) in url::form_urlencoded::parse(uri.query().unwrap_or("").as_bytes()) {
			if key == "ns" {
				params.append_pair("ns", &value);
			} else if key == "last" && value == last {
				return None;
			}
		}
		if let Some(size) = size {
			params.append_pair("n", size);
		}
		params.append_pair("last", last);
		Some(format!(
			r#"<{}?{}>; rel="next""#,
			uri.path(),
			params.finish()
		))
	}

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
		match self.url.host_str().unwrap() {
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
	pub fn token_url(&self, h: &header::HeaderMap) -> Result<Url> {
		let host = self.url.host_str().unwrap();
		let realm = match host {
			"registry-1.docker.io" => "https://auth.docker.io/token",
			"ghcr.io" => "https://ghcr.io/token",
			"quay.io" => "https://quay.io/v2/auth",
			_ => bail!("unsupported registry authentication"),
		};
		let field = h
			.get(header::WWW_AUTHENTICATE)
			.context("missing challenge")?
			.to_str()?;
		static PARAM: LazyLock<Regex> =
			LazyLock::new(|| Regex::new(r#"([a-z]+)="([^"]*)""#).unwrap());
		let params: std::collections::HashMap<_, _> = PARAM
			.captures_iter(field)
			.map(|p| p.extract::<2>().1)
			.map(|[k, v]| (k, v))
			.collect();
		ensure!(
			field.to_ascii_lowercase().starts_with("bearer ")
				&& params.get("realm") == Some(&realm),
			"unexpected challenge"
		);
		let mut token = Url::parse(realm)?;
		token
			.query_pairs_mut()
			.append_pair("service", params.get("service").copied().unwrap_or(host))
			.append_pair("scope", &format!("repository:{}:pull", self.name));
		Ok(token)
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
		parse(&uri).unwrap().unwrap().next_link(&uri, &headers)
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
