use crate::oci::{self, Challenge, digest, repository, tag};
use anyhow::{Context, Result, ensure};
use hyper::{
	Method, Uri,
	header::{HeaderMap, HeaderValue},
};
use std::collections::{BTreeMap, BTreeSet};
use url::{Url, form_urlencoded};

pub(super) const TOKEN: &str = "/.retriever/oci/token";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
	Ping,
	Manifest,
	Blob,
	Tags,
	Referrers,
	Begin,
	Upload,
}

fn parse(path: &str) -> Option<(&str, Target)> {
	if matches!(path, "/v2" | "/v2/") {
		return Some(("", Target::Ping));
	}
	let path = path.strip_prefix("/v2/")?;
	if let Some((name, id)) = path.rsplit_once("/blobs/uploads/")
		&& !id.contains('/')
	{
		if !repository(name) {
			return None;
		}
		if id.is_empty() {
			return Some((name, Target::Begin));
		}
		if !matches!(id, "." | "..")
			&& id
				.bytes()
				.all(|b| b.is_ascii_alphanumeric() || b"-_.~=".contains(&b))
		{
			return Some((name, Target::Upload));
		}
		return None;
	}
	let (prefix, reference) = path.rsplit_once('/')?;
	let (name, kind) = prefix.rsplit_once('/')?;
	if !repository(name) {
		return None;
	}
	let target = match kind {
		"manifests" if tag(reference) || digest(reference).is_some() => Target::Manifest,
		"blobs" if digest(reference).is_some() => Target::Blob,
		"tags" if reference == "list" => Target::Tags,
		"referrers" if digest(reference).is_some() => Target::Referrers,
		_ => return None,
	};
	Some((name, target))
}

pub(super) fn allowed(method: &Method, uri: &Uri, push: bool) -> bool {
	if uri.authority().is_some() || uri.scheme().is_some() {
		return false;
	}
	if uri.path() == TOKEN {
		return *method == Method::GET || (*method == Method::POST && uri.query().is_none());
	}
	let Some((_, target)) = parse(uri.path()) else {
		return false;
	};
	let permitted = match *method {
		Method::GET | Method::HEAD => target != Target::Begin && (target != Target::Upload || push),
		Method::POST => push && target == Target::Begin,
		Method::PATCH => push && target == Target::Upload,
		Method::PUT => push && matches!(target, Target::Manifest | Target::Upload),
		_ => false,
	};
	if !permitted {
		return false;
	}
	let mut fields = BTreeSet::new();
	for (key, value) in form_urlencoded::parse(uri.query().unwrap_or("").as_bytes()) {
		if !match (target, key.as_ref()) {
			(Target::Tags | Target::Referrers, "n") => value.parse::<u64>().is_ok(),
			(Target::Tags, "last") => tag(&value),
			(Target::Referrers, "last") => digest(&value).is_some(),
			(Target::Referrers, "artifactType") => {
				!value.is_empty() && !value.chars().any(char::is_control)
			}
			(Target::Begin, "digest-algorithm") => {
				matches!(value.as_ref(), "sha256" | "sha384" | "sha512")
			}
			(Target::Begin, "from") => repository(&value),
			(Target::Begin, "mount" | "digest") => digest(&value).is_some(),
			(Target::Upload, "_state" | "state") => {
				!value.is_empty() && !value.chars().any(char::is_control)
			}
			(Target::Upload, "digest") => *method == Method::PUT && digest(&value).is_some(),
			_ => false,
		} || !fields.insert(key)
		{
			return false;
		}
	}
	match target {
		Target::Begin => {
			fields.contains("from") == fields.contains("mount")
				&& (!fields.contains("mount") || fields.len() == 2)
		}
		Target::Upload if *method == Method::PUT => fields.contains("digest"),
		_ => true,
	}
}

pub(super) fn challenge(
	headers: &HeaderMap,
	base: &Url,
	token_url: Option<&Url>,
) -> Result<Option<Challenge>> {
	let realm = match (token_url, oci::builtin_realm(base)) {
		(Some(explicit), _) => explicit.clone(),
		(None, Some(default)) => Url::parse(default)?,
		(None, None) => base.join("/auth")?,
	};
	Challenge::parse(headers, realm, "")
}

fn scopes(text: &str, push: bool) -> bool {
	text.is_empty()
		|| text.split(' ').all(|scope| {
			scope
				.strip_prefix("repository:")
				.and_then(|s| s.split_once(':'))
				.is_some_and(|(name, permissions)| {
					repository(name)
						&& (permissions == "pull"
							|| push && matches!(permissions, "push" | "pull,push" | "push,pull"))
				})
		})
}

impl Challenge {
	pub(super) fn local(&self, public: &Url, push: bool) -> Result<HeaderValue> {
		let mut value = format!("Bearer realm=\"{}\"", public.join(TOKEN)?);
		if !self.service.is_empty() {
			value.push_str(&format!(",service=\"{}\"", self.service));
		}
		if let Some(scope) = &self.scope
			&& !scope.is_empty()
		{
			ensure!(scopes(scope, push), "forbidden registry scope");
			value.push_str(&format!(",scope=\"{scope}\""));
		}
		Ok(value.parse()?)
	}

	pub(super) fn pull(&self, uri: &Uri) -> Result<Url> {
		// Для служебной учётки всегда сами формируем scope по исходному пути.
		let (name, _) = parse(uri.path()).context("invalid registry target")?;
		Ok(self.pull_url(name))
	}

	pub(super) fn token(
		&self,
		uri: &Uri,
		form: Option<&[u8]>,
		push: bool,
	) -> Result<(Url, Option<String>)> {
		ensure!(
			uri.path() == TOKEN && (form.is_none() || uri.query().is_none()),
			"invalid token request"
		);
		let bytes = form.unwrap_or_else(|| uri.query().unwrap_or("").as_bytes());
		ensure!(bytes.len() <= 65536, "registry token request too large");
		let mut fields = BTreeMap::new();
		let mut params = form_urlencoded::Serializer::new(String::new());
		for (key, value) in form_urlencoded::parse(bytes) {
			ensure!(
				!value.chars().any(char::is_control)
					&& !value.contains(char::REPLACEMENT_CHARACTER),
				"invalid registry token field"
			);
			let valid = match key.as_ref() {
				"service" => value == self.service,
				"scope" => scopes(&value, push),
				"client_id" => true,
				"offline_token" if form.is_none() => matches!(value.as_ref(), "true" | "false"),
				"account" if form.is_none() => true,
				"grant_type" if form.is_some() => {
					matches!(value.as_ref(), "password" | "refresh_token")
				}
				"access_type" if form.is_some() => matches!(value.as_ref(), "offline" | "online"),
				"username" | "password" | "refresh_token" if form.is_some() => true,
				_ => false,
			};
			ensure!(valid, "forbidden registry token parameter");
			params.append_pair(&key, &value);
			if key != "scope" {
				ensure!(
					fields.insert(key, value).is_none(),
					"duplicate registry token parameter"
				);
			}
		}
		if !self.service.is_empty() && !fields.contains_key("service") {
			params.append_pair("service", &self.service);
		}
		let mut realm = self.realm.clone();
		let encoded = params.finish();
		if form.is_some() {
			let valid = match fields.get("grant_type").map(|v| v.as_ref()) {
				Some("password") => {
					fields.contains_key("username")
						&& fields.contains_key("password")
						&& !fields.contains_key("refresh_token")
				}
				Some("refresh_token") => {
					fields.contains_key("refresh_token")
						&& !fields.contains_key("username")
						&& !fields.contains_key("password")
				}
				_ => false,
			};
			ensure!(valid, "invalid registry grant");
			Ok((realm, Some(encoded)))
		} else {
			if !encoded.is_empty() {
				realm.set_query(Some(&encoded));
			}
			Ok((realm, None))
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use hyper::header;

	fn check(method: Method, path: &str, push: bool) -> bool {
		allowed(&method, &path.parse().unwrap(), push)
	}

	#[test]
	fn reads_and_publishing_are_separate() {
		let hash = format!("sha256:{}", "e".repeat(64));
		let create = "/v2/company/api/blobs/uploads/";
		let upload = format!("{create}067d-3456-789b?_state=test-123%3D");
		for path in [
			"/v2/",
			"/v2/team/image/tags/list?n=2&last=v1.4",
			"/v2/app/manifests/latest",
			&format!("/v2/user/repo/blobs/{hash}"),
			&format!("/v2/nested/team/app/referrers/{hash}?artifactType=application/example"),
		] {
			assert!(check(Method::GET, path, false));
			assert!(check(Method::HEAD, path, true));
			assert!(!check(Method::DELETE, path, true));
		}
		for (method, path) in [
			(Method::POST, create),
			(Method::POST, &format!("{create}?digest={hash}")),
			(
				Method::POST,
				&format!("{create}?mount={hash}&from=team%2Fapp"),
			),
			(Method::POST, &format!("{create}?digest-algorithm=sha512")),
			(Method::GET, &upload),
			(Method::PATCH, &upload),
			(Method::PUT, &format!("{upload}&digest={hash}")),
			(Method::PUT, "/v2/team/image/manifests/prod.1"),
			(Method::PUT, &format!("/v2/team/image/manifests/{hash}")),
		] {
			assert!(!check(method.clone(), path, false), "{method} {path}");
			assert!(check(method.clone(), path, true), "{method} {path}");
			assert!(!check(Method::DELETE, path, true));
		}
		for (method, path) in [
			(Method::GET, "https://other.example/v2/"),
			(Method::GET, "/v2/_catalog"),
			(Method::GET, "/v2/x/blobs/invalid"),
			(Method::POST, "/v2/../../blobs/uploads/"),
			(Method::POST, "/v2/name/blobs/uploads/?digest-algorithm=md5"),
			(Method::PUT, "/v2/x/blobs/uploads/0?_state=1&_state=2"),
			(Method::PATCH, "/v2/x/blobs/uploads/0?_state=%0A"),
			(Method::GET, "/v2/x/tags/list?n=-1"),
			(Method::GET, "/v2/../registry/tags/list"),
			(Method::GET, "/v2/app%2fother/manifests/latest"),
			(Method::GET, "/v2/app/tags/list?last=x&last=y"),
			(Method::GET, "/v2/app/tags/list?ns=example.com"),
			(Method::GET, "/v2/app/blobs/sha256:abc"),
			(Method::PUT, "/v2/app/manifests/latest?_method=DELETE"),
			(Method::POST, "/v2/app/manifests/latest"),
			(
				Method::POST,
				&format!("{create}?mount={hash}&from=..%2fprivate"),
			),
			(Method::POST, &format!("{create}?mount={hash}")),
			(
				Method::POST,
				&format!("{create}?digest={hash}&_method=DELETE"),
			),
			(Method::PATCH, "/v2/app/blobs/uploads/.."),
			(Method::PATCH, "/v2/app/blobs/uploads/a%2Fb"),
			(Method::PATCH, "/v2/app/blobs/uploads/a?redirect=example"),
			(Method::PUT, &upload),
			(Method::PUT, create),
			(Method::DELETE, TOKEN),
			(Method::POST, &format!("{TOKEN}?scope=repository:app:pull")),
		] {
			assert!(!check(method.clone(), path, true), "{method} {path}");
		}
	}

	fn headers(raw: &str) -> HeaderMap {
		let mut h = HeaderMap::new();
		h.insert(header::WWW_AUTHENTICATE, raw.parse().unwrap());
		h
	}

	#[test]
	fn realm_must_be_pinned_before_sending_credentials() -> Result<()> {
		let base = Url::parse("https://registry.example:5000")?;
		let auth = Url::parse("https://auth.example/jwt/auth")?;
		let public = Url::parse("https://mirror.example:5443")?;
		for raw in [
			"Bearer realm=\"http://registry.example:5000/auth\"",
			"Bearer realm=\"https://registry.example:5000/admin\"",
			"Bearer realm=\"https://registry.example:5000/auth?forward=1\"",
			"Bearer realm=\"https://registry.example:5000/auth\", REALM=\"https://other.example\"",
			"Bearer realm=\"https://registry.example:5000/auth\", Basic realm=\"test\"",
			"Bearer realm=\"https://auth.example/jwt/auth\"",
			"Bearer service=\"registry\"",
			"Digest realm=\"https://registry.example:5000/auth\"",
		] {
			assert!(challenge(&headers(raw), &base, None).is_err());
		}
		let mut h = headers("Basic realm=\"private registry\"");
		assert!(challenge(&h, &base, None)?.is_none());
		h.append(
			header::WWW_AUTHENTICATE,
			"Bearer realm=\"https://registry.example:5000/auth\"".parse()?,
		);
		assert!(challenge(&h, &base, None).is_err());
		let h = headers(
			"Bearer realm=\"https://auth.example/jwt/auth\", service=\"registry\", scope=\"repository:team/image:pull,push\"",
		);
		let c = challenge(&h, &base, Some(&auth))?.unwrap();
		assert_eq!(
			c.local(&public, true)?.to_str()?,
			format!(
				"Bearer realm=\"https://mirror.example:5443{TOKEN}\",service=\"registry\",scope=\"repository:team/image:pull,push\""
			)
		);
		assert!(c.local(&public, false).is_err());
		Ok(())
	}

	#[test]
	fn hub_login_and_client_upload_keep_the_token_service_pinned() -> Result<()> {
		let hub = Url::parse("https://registry-1.docker.io/")?;
		let local = Url::parse("https://hub.example:5043/")?;
		let h =
			headers(r#"Bearer realm="https://auth.docker.io/token",service="registry.docker.io""#);
		let c = challenge(&h, &hub, None)?.unwrap();
		assert_eq!(
			c.local(&local, true)?.to_str()?,
			r#"Bearer realm="https://hub.example:5043/.retriever/oci/token",service="registry.docker.io""#
		);
		for query in [
			"account=u&client_id=docker&offline_token=true&service=registry.docker.io",
			"account=u&scope=repository%3Ateam%2Fimage%3Apush%2Cpull&service=registry.docker.io",
		] {
			let uri = format!("{TOKEN}?{query}").parse()?;
			assert!(allowed(&Method::GET, &uri, true));
			let (target, form) = c.token(&uri, None, true)?;
			assert!(form.is_none());
			assert_eq!(
				target.as_str(),
				format!("https://auth.docker.io/token?{query}")
			);
		}
		assert!(challenge(&h, &local, None).is_err());
		assert!(challenge(&h, &hub, Some(&local)).is_err());
		assert!(challenge(&HeaderMap::new(), &hub, None).is_err());
		assert!(
			c.token(&TOKEN.parse()?, Some(&vec![b'a'; 65537]), true)
				.is_err()
		);
		assert!(
			c.token(
				&format!("{TOKEN}?account=u").parse()?,
				Some(b"grant_type=password"),
				true
			)
			.is_err()
		);
		assert!(c.pull(&"/admin".parse()?).is_err());
		Ok(())
	}

	#[test]
	fn token_request_without_a_service_cannot_select_another_audience() -> Result<()> {
		let base = Url::parse("https://registry.example")?;
		let h = headers(r#"Bearer realm="https://registry.example/auth""#);
		let c = challenge(&h, &base, None)?.unwrap();
		assert_eq!(c.pull(&"/v2/".parse()?)?, c.realm);
		let (target, body) = c.token(&TOKEN.parse()?, None, false)?;
		assert_eq!(target, c.realm);
		assert!(body.is_none());
		assert!(
			c.token(&format!("{TOKEN}?service=other").parse()?, None, false)
				.is_err()
		);
		let invalid = headers(r#"Bearer realm="https://registry.example/auth",service="a b""#);
		assert!(challenge(&invalid, &base, None).is_err());
		Ok(())
	}

	#[test]
	fn service_scope_only_comes_from_repository_path() -> Result<()> {
		for (host, realm) in [
			("registry-1.docker.io", "https://auth.docker.io/token"),
			("ghcr.io", "https://ghcr.io/token"),
			("quay.io", "https://quay.io/v2/auth"),
			(
				"registry.example:5000",
				"https://registry.example:5000/auth",
			),
		] {
			let h = headers(&format!(
				"Bearer realm=\"{realm}\",service=\"registry\",scope=\"repository:other/image:push\""
			));
			let c = challenge(&h, &Url::parse(&format!("https://{host}"))?, None)?.unwrap();
			assert_eq!(
				c.pull(&"/v2/".parse()?)?.as_str(),
				format!("{realm}?service=registry")
			);
			assert_eq!(
				c.pull(&"/v2/team/image/manifests/head".parse()?)?.as_str(),
				format!("{realm}?service=registry&scope=repository%3Ateam%2Fimage%3Apull")
			);
		}
		Ok(())
	}

	#[test]
	fn docker_token_and_oauth_grants_reject_excess_scope_and_parameter_smuggling() -> Result<()> {
		let c = Challenge {
			realm: Url::parse("https://auth.example/token")?,
			service: "registry.example".into(),
			scope: None,
		};
		let uri = TOKEN.parse::<Uri>()?;
		assert!(allowed(&Method::POST, &uri, false));
		let get = |q: &str, push| c.token(&format!("{TOKEN}?{q}").parse().unwrap(), None, push);
		let (url, body) = get(
			"client_id=docker&offline_token=true&account=alice&scope=repository:team/image:pull,push&scope=repository:other:pull",
			true,
		)?;
		assert!(body.is_none());
		assert_eq!(url.query_pairs().filter(|(k, _)| k == "scope").count(), 2);
		let post = |params: &str, push| c.token(&uri, Some(params.as_bytes()), push);
		let (url, body) = post(
			"grant_type=password&username=alice&password=test%26x%2B1&scope=repository:app:pull,push+repository:base:pull",
			true,
		)?;
		assert_eq!(url, c.realm);
		assert!(body.unwrap().contains("password=test%26x%2B1"));
		assert!(
			post(
				"grant_type=refresh_token&refresh_token=secret&access_type=offline&scope=",
				false
			)
			.is_ok()
		);
		for bad in [
			"scope=registry:catalog:*",
			"scope=repository:name:*",
			"scope=repository:../x:pull",
			"scope=repository:x:delete",
			"scope=repository:x:pull,push",
			"scope=repository:x:pull&scope=repository:y:push",
			"scope=repository:x:pull%20repository:y:push",
			"scope=repository:x:pull%26scope%3Drepository:x:push",
			"scope=repository:x:pull%00",
			"service=registry.example&service=registry.example",
			"service=other",
			"redirect_uri=https://example.com/",
		] {
			assert!(get(bad, false).is_err(), "{bad}");
			assert!(
				post(
					&format!("grant_type=password&username=u&password=p&{bad}"),
					false
				)
				.is_err(),
				"{bad}"
			);
		}
		assert!(get("scope=repository:x:delete", true).is_err());
		assert!(get("username=u&password=p", true).is_err());
		assert!(post("grant_type=refresh_token&password=p", true).is_err());
		Ok(())
	}
}
