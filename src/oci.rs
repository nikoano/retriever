use anyhow::{Context, Result, bail, ensure};
use hyper::{Uri, header};
use regex::Regex;
use std::sync::LazyLock;
use url::Url;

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
	static TAG: LazyLock<Regex> =
		LazyLock::new(|| Regex::new(r"^[a-zA-Z0-9_][a-zA-Z0-9_.-]{0,127}$").unwrap());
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
