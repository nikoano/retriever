use std::sync::LazyLock;

use anyhow::{Context, Result, bail, ensure};
use hyper::{Method, Uri};
use percent_encoding::percent_decode_str;
use regex::Regex;
use serde_json::Value;
use url::{Position, Url};

use crate::packages::{METADATA_LIMIT, metadata, npm_tarball};

fn npm_name(name: &str) -> bool {
	static NAME: LazyLock<Regex> = LazyLock::new(|| {
		Regex::new(r"^(?:@[a-zA-Z0-9~-][a-zA-Z0-9._~-]*/)?[a-zA-Z0-9~-][a-zA-Z0-9._~-]*$").unwrap()
	});
	name != "-" && NAME.is_match(name)
}

fn maven_file(path: &str) -> bool {
	let mut parts = path.rsplit('/');
	let file = parts.next().unwrap_or_default();
	if matches!(
		file,
		"maven-metadata.xml"
			| "maven-metadata.xml.md5"
			| "maven-metadata.xml.sha1"
			| "maven-metadata.xml.sha256"
			| "maven-metadata.xml.sha512"
	) {
		return parts.next().is_some();
	}
	let (Some(_version), Some(artifact), Some(_group)) = (parts.next(), parts.next(), parts.next())
	else {
		return false;
	};
	file.strip_prefix(artifact)
		.and_then(|f| f.strip_prefix('-'))
		.is_some_and(|s| s.contains('.'))
}

fn github_release(path: &str) -> bool {
	match path.split('/').collect::<Vec<_>>().as_slice() {
		[owner @ .., "releases", "download", tag, file]
		| [owner @ .., "releases", tag @ "latest", "download", file] => {
			owner.len() <= 2 && !tag.is_empty() && !file.is_empty()
		}
		_ => false,
	}
}

fn read_query(format: &str, query: &str) -> bool {
	match format {
		"npm" => query == "write=true",
		"nuget" | "cargo" | "gems" => {
			url::form_urlencoded::parse(query.as_bytes()).all(|(param, _)| {
				let key = param.to_ascii_lowercase();
				match format {
					"nuget" => matches!(
						key.as_str(),
						"q" | "skip"
							| "take"
							| "prerelease"
							| "semverlevel"
							| "packageid"
							| "packagetype"
							| "framework"
							| "id"
							| "version"
					),
					"cargo" => matches!(key.as_str(), "q" | "page" | "per_page"),
					_ => matches!(key.as_str(), "query" | "page" | "gems"),
				}
			})
		}
		_ => false,
	}
}

pub(super) fn allowed(format: &str, method: &Method, uri: &Uri, push: bool) -> bool {
	let Ok(decoded) = percent_decode_str(uri.path()).decode_utf8() else {
		return false;
	};
	let Some(path) = decoded.strip_prefix('/') else {
		return false;
	};
	if path.starts_with('/')
		|| path.contains("//")
		|| path.split('/').any(|s| matches!(s, "." | ".."))
	{
		return false;
	}
	if matches!(*method, Method::GET | Method::HEAD) {
		if uri.query().is_some_and(|query| !read_query(format, query)) {
			return false;
		}
		return match format {
			"github" => github_release(path),
			"npm" => {
				matches!(path, "-/ping" | "-/whoami")
					|| npm_name(path)
					|| path
						.split_once("/-/")
						.is_some_and(|(package, file)| npm_name(package) && file.ends_with(".tgz"))
					|| path
						.rsplit_once('/')
						.is_some_and(|(package, tag)| npm_name(package) && !tag.is_empty())
			}
			"maven" | "gradle" | "pypi" | "cargo" | "nuget" | "go" | "gems" | "composer"
			| "debian" | "ubuntu" | "alpine" | "rpm" | "helm" | "fixed" => true,
			_ => false,
		};
	}
	if !push || uri.query().is_some() || format != "npm" && uri.path().contains('%') {
		return false;
	}
	match (format, method) {
		("maven" | "gradle", &Method::PUT) => maven_file(path),
		("npm", &Method::PUT) => npm_name(path),
		("pypi", &Method::POST) => path.is_empty(),
		("cargo", &Method::PUT) => path == "api/v1/crates/new",
		// dotnet nuget push добавляет завершающий слеш к адресу из индекса.
		("nuget", &Method::PUT) => {
			matches!(path.trim_end_matches('/'), "api/v2/package" | "v2/package")
		}
		("gems", &Method::POST) => path == "api/v1/gems",
		_ => false,
	}
}

pub(super) fn rewrites(format: &str, uri: &Uri, content_type: &str) -> bool {
	let path = uri.path();
	match format {
		"npm" => !npm_tarball(path) && !path.starts_with("/-/"),
		"pypi" => path == "/simple" || path.starts_with("/simple/"),
		"cargo" => path.ends_with("/config.json"),
		"nuget" => path.ends_with(".json") || content_type.contains("json"),
		"helm" => path == "/index.yaml",
		"composer" => path.ends_with(".json"),
		_ => false,
	}
}

// Путь выбирает клиент. Домен и корень исходного репозитория задаёт только конфигурация.
struct Links<'a> {
	from: &'a Url,
	to: &'a Url,
	current: Url,
	remaining: usize,
}

impl<'a> Links<'a> {
	fn new(uri: &Uri, from: &'a Url, to: &'a Url) -> Self {
		let mut current = from.clone();
		current.set_path(&format!(
			"{}{}",
			from.path(),
			uri.path().trim_start_matches('/')
		));
		Self {
			from,
			to,
			current,
			remaining: METADATA_LIMIT,
		}
	}

	fn map(&mut self, link: &str) -> Result<String> {
		// Не даём множеству коротких ссылок увеличить дерево данных до сериализации.
		let mapped = self.local(link)?;
		self.remaining = self
			.remaining
			.checked_sub(mapped.len())
			.context("слишком большой индекс")?;
		Ok(mapped)
	}

	fn local(&self, link: &str) -> Result<String> {
		let target = self.current.join(link)?;
		ensure!(
			target.origin() == self.from.origin()
				&& target.username().is_empty()
				&& target.password().is_none(),
			"внешняя ссылка в метаданных репозитория"
		);
		let path = target.path();
		if path == self.from.path().trim_end_matches('/') {
			return Ok(format!(
				"{}{}",
				self.to.as_str().trim_end_matches('/'),
				&target[Position::AfterPath..]
			));
		}
		let relative = path
			.strip_prefix(self.from.path())
			.context("ссылка вне репозитория")?;
		let decoded = percent_decode_str(relative).decode_utf8()?;
		ensure!(
			!decoded.starts_with('/')
				&& !decoded.contains("//")
				&& !decoded.split('/').any(|s| matches!(s, "." | ".."))
				&& !decoded.chars().any(|c| c.is_control() || c == '\\'),
			"некорректный путь в метаданных"
		);
		Ok(format!(
			"{}{relative}{}",
			self.to,
			&target[Position::AfterPath..]
		))
	}

	fn npm(&mut self, link: &str) -> Result<String> {
		// npm publish сохраняет http:// даже для реестра с HTTPS.
		match link.strip_prefix("http://") {
			Some(rest) => self.map(&format!("https://{rest}")),
			None => self.map(link),
		}
	}

	fn composer(&mut self, doc: &mut Value) -> Result<()> {
		for key in [
			"metadata-url",
			"providers-url",
			"providers-api",
			"search",
			"list",
		] {
			if let Some(Value::String(link)) = doc.get_mut(key) {
				*link = self.map(link)?;
			}
		}
		if let Some(root) = doc.as_object_mut() {
			root.remove("notify-batch");
			root.remove("notify");
		}
		if let Some(versions) = doc.get_mut("packages").and_then(Value::as_object_mut) {
			for group in versions.values_mut() {
				let entries: Box<dyn Iterator<Item = &mut Value>> = match group {
					Value::Array(a) => Box::new(a.iter_mut()),
					Value::Object(m) => Box::new(m.values_mut()),
					_ => continue,
				};
				for version in entries {
					if let Some(Value::String(link)) = version.pointer_mut("/dist/url") {
						*link = self.map(link)?;
					}
				}
			}
		}
		Ok(())
	}
}

pub(super) fn rewrite(
	format: &str,
	uri: &Uri,
	data: &[u8],
	base: &Url,
	public: &Url,
	authenticated: bool,
) -> Result<Vec<u8>> {
	ensure!(
		data.len() <= METADATA_LIMIT,
		"слишком большой ответ с метаданными"
	);
	let mut links = Links::new(uri, base, public);
	match format {
		"helm" => return metadata::helm(data, false, |link| links.map(link)),
		"pypi" if !data.trim_ascii_start().starts_with(b"{") => {
			return metadata::pypi_html(data, |link| links.map(link).map(Some));
		}
		_ => (),
	}
	let mut doc: Value = serde_json::from_slice(data)?;
	match format {
		"npm" => metadata::npm(&mut doc, |link| links.npm(link))?,
		"pypi" => metadata::pypi(&mut doc, |link| links.map(link))?,
		"cargo" => {
			ensure!(
				doc.get("dl").and_then(Value::as_str).is_some(),
				"нет адреса загрузки Cargo"
			);
			for key in ["dl", "api"] {
				if let Some(Value::String(link)) = doc.get_mut(key) {
					*link = links.map(link)?.replace("%7B", "{").replace("%7D", "}");
				}
			}
			doc["auth-required"] = Value::Bool(authenticated);
		}
		"nuget" => metadata::nuget(&mut doc, |key, link| {
			if matches!(
				key,
				"@id" | "packageContent" | "registration" | "catalogEntry"
			) {
				*link = links.map(link)?;
			}
			Ok(())
		})?,
		"composer" => links.composer(&mut doc)?,
		_ => bail!("формат метаданных не поддерживается"),
	}
	metadata::encode_json(&doc)
}

pub(super) fn rewrite_publish(uri: &Uri, data: &[u8], base: &Url, public: &Url) -> Result<Vec<u8>> {
	ensure!(data.len() <= METADATA_LIMIT, "слишком большой пакет npm");
	let name = percent_decode_str(uri.path().trim_start_matches('/')).decode_utf8()?;
	let mut doc: Value = serde_json::from_slice(data)?;
	ensure!(
		npm_name(&name)
			&& doc["name"] == name.as_ref()
			&& doc["_id"] == name.as_ref()
			&& [
				"_deleted",
				"_rev",
				"_revisions",
				"time",
				"users",
				"maintainers"
			]
			.iter()
			.all(|k| doc.get(*k).is_none()),
		"ожидается публикация npm"
	);
	let (version, pkg) = doc
		.get_mut("versions")
		.and_then(Value::as_object_mut)
		.filter(|v| v.len() == 1)
		.and_then(|v| v.iter_mut().next())
		.context("ожидается одна версия npm")?;
	ensure!(
		pkg["version"] == *version
			&& pkg["name"] == name.as_ref()
			&& !version.is_empty()
			&& version
				.bytes()
				.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+')),
		"неверная версия npm"
	);
	let filename = format!("{name}-{version}.tgz");
	let signature = format!("{name}-{version}.sigstore");
	let tarball = pkg.pointer_mut("/dist/tarball").context("нет архива npm")?;
	*tarball = Value::String(
		Links::new(uri, public, base).npm(tarball.as_str().context("ожидалась ссылка npm")?)?,
	);
	ensure!(
		pkg["dist"]["tarball"] == format!("{base}{name}/-/{filename}"),
		"архив не совпадает с пакетом npm"
	);
	let attachments = doc
		.get("_attachments")
		.and_then(Value::as_object)
		.context("нет архива npm")?;
	ensure!(
		attachments
			.get(&filename)
			.and_then(|file| file["data"].as_str())
			.is_some_and(|s| !s.is_empty())
			&& attachments
				.keys()
				.all(|key| key == &filename || key == &signature),
		"неверный список файлов npm"
	);
	metadata::encode_json(&doc)
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	fn urls() -> (Url, Url) {
		(
			Url::parse("https://packages.test/repo/").unwrap(),
			Url::parse("https://mirror.test:4321/").unwrap(),
		)
	}

	fn response(format: &str, path: &str, data: Value) -> Result<Value> {
		let (base, public) = urls();
		let uri = path.parse()?;
		assert!(allowed(format, &Method::GET, &uri, false));
		assert!(rewrites(format, &uri, "application/json"));
		let doc = rewrite(
			format,
			&uri,
			&serde_json::to_vec(&data)?,
			&base,
			&public,
			true,
		)?;
		Ok(serde_json::from_slice(&doc)?)
	}

	#[test]
	fn only_specific_upload_routes() {
		for (format, method, path) in [
			("maven", Method::PUT, "/com/demo/a/1/a-1.jar.sha256"),
			("maven", Method::PUT, "/com/demo/a/maven-metadata.xml"),
			(
				"gradle",
				Method::PUT,
				"/com/a/2-SNAPSHOT/a-2-20221001.121212-1.jar",
			),
			("npm", Method::PUT, "/@demo%2ffixture"),
			("npm", Method::PUT, "/fixture"),
			("pypi", Method::POST, "/"),
			("cargo", Method::PUT, "/api/v1/crates/new"),
			("gems", Method::POST, "/api/v1/gems"),
			("nuget", Method::PUT, "/api/v2/package"),
			("nuget", Method::PUT, "/api/v2/package/"),
		] {
			let uri = path.parse().unwrap();
			assert!(allowed(format, &method, &uri, true), "{format} {path}");
			assert!(!allowed(format, &method, &uri, false));
			assert!(!allowed(
				format,
				&method,
				&format!("{path}?method=DELETE").parse().unwrap(),
				true
			));
			assert!(!allowed(format, &Method::DELETE, &uri, true));
			assert!(!allowed(format, &Method::PATCH, &uri, true));
		}
		for (format, method, path) in [
			("maven", Method::PUT, "/admin/password"),
			("npm", Method::PUT, "/@demo%2ffixture/-rev/423"),
			("npm", Method::PUT, "/-/package/a/dist-tags/latest"),
			("npm", Method::PUT, "/-/user/org.couchdb.user:somebody"),
			("npm", Method::PUT, "/a/../b"),
			("npm", Method::PUT, "/%2fadmin"),
			("pypi", Method::POST, "/simple/demo"),
			("cargo", Method::PUT, "/api/v1/crates/sample/1.0/yank"),
			("nuget", Method::POST, "/api/v2/package/id/1.0.0"),
			("gems", Method::POST, "/api/v1/gems/yank"),
			("fixed", Method::PUT, "/anything"),
		] {
			assert!(
				!allowed(format, &method, &path.parse().unwrap(), true),
				"{format} {path}"
			);
		}
	}

	#[test]
	fn upstream_read_methods_and_queries() {
		for (format, path, allowed_read) in [
			("npm", "/@scope%2Fname?write=true", true),
			("npm", "/@scope/name/-/name-3.1.tgz", true),
			("nuget", "/query?q=demo&semVerLevel=2.0.0&take=4", true),
			("gems", "/api/v1/dependencies?gems=rails", true),
			("cargo", "/api/v1/crates?q=demo&page=1", true),
			("github", "/org/app/releases/download/1/app.zip", true),
			("github", "/releases/latest/download/app.zip", true),
			("github", "/settings", false),
			("nuget", "/query?redirect=example.org", false),
			("npm", "/-/user/login", false),
			("fixed", "/data?admin=1", false),
		] {
			for method in [Method::GET, Method::HEAD] {
				assert_eq!(
					allowed(format, &method, &path.parse().unwrap(), false),
					allowed_read
				);
			}
		}
		assert!(!rewrites(
			"npm",
			&"/@scope/name/-/a.tgz".parse().unwrap(),
			"application/octet-stream"
		));
		assert!(rewrites(
			"npm",
			&"/@scope%2fname.tgz".parse().unwrap(),
			"application/json"
		));
		assert!(!rewrites(
			"pypi",
			&"/packages/a.whl".parse().unwrap(),
			"application/octet-stream"
		));
	}

	#[test]
	fn npm_round_trip_and_remove_protection() -> Result<()> {
		let (base, public) = urls();
		let uri = "/@company%2Fitem".parse()?;
		let doc = json!({"name":"@company/item","_id":"@company/item","_attachments":{"@company/item-1.0.0.tgz":{"data":"cQ=="}},"versions":{"1.0.0":{"name":"@company/item","version":"1.0.0","dist":{"tarball":"http://mirror.test:4321/@company/item/-/@company/item-1.0.0.tgz","integrity":"unchanged"}}}});
		let publish = |d: &Value| rewrite_publish(&uri, &serde_json::to_vec(d)?, &base, &public);
		let remote: Value = serde_json::from_slice(&publish(&doc)?)?;
		assert_eq!(
			remote["versions"]["1.0.0"]["dist"]["tarball"],
			"https://packages.test/repo/@company/item/-/@company/item-1.0.0.tgz"
		);
		let back = response("npm", uri.path(), remote)?;
		assert_eq!(
			back["versions"]["1.0.0"]["dist"]["tarball"],
			"https://mirror.test:4321/@company/item/-/@company/item-1.0.0.tgz"
		);
		assert_eq!(back["versions"]["1.0.0"]["dist"]["integrity"], "unchanged");
		for key in ["_deleted", "_rev", "_attachments", "name", "versions"] {
			let mut invalid = doc.clone();
			invalid[key] = json!(true);
			assert!(publish(&invalid).is_err());
		}
		let mut wrong = doc.clone();
		wrong["versions"]["1.0.0"]["dist"]["tarball"] = json!("https://attacker.test/a.tgz");
		assert!(publish(&wrong).is_err());
		Ok(())
	}

	#[test]
	fn repository_metadata_is_bound_to_the_source() -> Result<()> {
		let crate_index = response(
			"cargo",
			"/index/config.json",
			json!({"api":"https://packages.test/repo","dl":"https://packages.test/repo/dl/{crate}/{version}"}),
		)?;
		assert_eq!(crate_index["api"], "https://mirror.test:4321");
		assert_eq!(
			crate_index["dl"],
			"https://mirror.test:4321/dl/{crate}/{version}"
		);
		assert_eq!(crate_index["auth-required"], true);
		assert!(response("cargo", "/config.json", json!([])).is_err());
		let feed = response(
			"nuget",
			"/v3/index.json",
			json!({"resources":[{"@id":"https://packages.test/repo/api/v2/package","@type":"PackagePublish/2.0.0"}]}),
		)?;
		assert_eq!(
			feed["resources"][0]["@id"],
			"https://mirror.test:4321/api/v2/package"
		);
		let composer = response(
			"composer",
			"/packages.json",
			json!({"metadata-url":"/repo/p2/%package%.json","notify-batch":"/hooks","packages":{"x/y":[{"dist":{"url":"https://packages.test/repo/file.zip"}}]}}),
		)?;
		assert_eq!(
			composer["metadata-url"],
			"https://mirror.test:4321/p2/%package%.json"
		);
		assert!(composer.get("notify-batch").is_none());
		assert_eq!(
			composer["packages"]["x/y"][0]["dist"]["url"],
			"https://mirror.test:4321/file.zip"
		);
		let pip = response(
			"pypi",
			"/simple/fixture/",
			json!({"files":[{"url":"../../packages/a.whl#sha256=abc"}]}),
		)?;
		assert_eq!(
			pip["files"][0]["url"],
			"https://mirror.test:4321/packages/a.whl#sha256=abc"
		);
		for url in [
			"https://other.test/x",
			"https://user@packages.test/repo/file",
			"/repo-other/x",
			"../../../other/y",
			"/repo/file%2f..%2fadmin",
		] {
			assert!(response("pypi", "/simple/a/", json!({"files":[{"url":url}]})).is_err());
		}
		Ok(())
	}

	#[test]
	fn private_html_rewrites_attributes_and_checks_decoded_urls() -> Result<()> {
		let (base, public) = urls();
		let uri = "/simple/demo/".parse()?;
		let render = |html: &str| rewrite("pypi", &uri, html.as_bytes(), &base, &public, true);
		let html = render(
			r#"<a HREF='&#47;repo&#47;a.whl?x=1&amp;y=2#sha256=abc'>a</a><!-- href='https://other.test/' --><script>let href="outside"</script>"#,
		)?;
		let result = std::str::from_utf8(&html)?;
		assert!(result.contains(r#"="https://mirror.test:4321/a.whl?x=1&amp;y=2#sha256=abc""#));
		assert!(result.contains("<!-- href='https://other.test/' -->"));
		assert!(result.contains(r#"<script>let href="outside"</script>"#));
		for link in [
			"https&colon;//other.test/a",
			"&#x2f;&#x2f;other.test/a",
			"/repo/&#46;&#46;/else",
			"https://user&commat;packages.test/repo/a",
		] {
			assert!(
				render(&format!(r#"<a href="{link}">a</a>"#)).is_err(),
				"{link}"
			);
		}
		Ok(())
	}

	#[test]
	fn private_nuget_maps_only_service_fields_and_helm_rejects_bad_urls() -> Result<()> {
		let doc = response(
			"nuget",
			"/v3/index.json",
			json!({
				"resources":[{"@id":"https://packages.test/repo/v2/package","description":"https://other.test/"}],
				"other":["https://packages.test/repo/link"],
			}),
		)?;
		assert_eq!(
			doc["resources"][0]["@id"],
			"https://mirror.test:4321/v2/package"
		);
		assert_eq!(doc["resources"][0]["description"], "https://other.test/");
		assert_eq!(doc["other"][0], "https://packages.test/repo/link");
		assert!(
			response(
				"nuget",
				"/v3/index.json",
				json!({"resources":[{"@id":"https://other.test/upload"}]})
			)
			.is_err()
		);
		let (base, public) = urls();
		assert!(
			rewrite(
				"helm",
				&"/index.yaml".parse()?,
				b"entries: {chart: [{urls: [a.tgz, 42]}]}",
				&base,
				&public,
				true
			)
			.is_err()
		);
		Ok(())
	}

	#[test]
	fn pypi_html_and_helm_links() -> Result<()> {
		let (base, public) = urls();
		let html = rewrite(
			"pypi",
			&"/simple/fixture/".parse()?,
			br#"<a href='../../files/x.tgz'>x</a><a href="/repo/b.whl#sha256=abc">b</a>"#,
			&base,
			&public,
			true,
		)?;
		assert_eq!(html,br#"<a href="https://mirror.test:4321/files/x.tgz">x</a><a href="https://mirror.test:4321/b.whl#sha256=abc">b</a>"#);
		let helm = rewrite(
			"helm",
			&"/index.yaml".parse()?,
			b"entries: {chart: [{urls: [a.tgz]}]}",
			&base,
			&public,
			false,
		)?;
		assert!(std::str::from_utf8(&helm)?.contains("https://mirror.test:4321/a.tgz"));
		assert!(
			rewrite(
				"helm",
				&"/index.yaml".parse()?,
				b"entries: {chart: [{urls: ['https://outside.test/a.tgz']}]}",
				&base,
				&public,
				false
			)
			.is_err()
		);
		Ok(())
	}
}
