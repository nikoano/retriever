use super::*;
use serde_json::{Value, json};

const LOCAL: &str = "https://mirror.example.com";

fn config() -> Sources {
	noyalib::from_str("fixed:\n  node: https://nodejs.org/dist/\nhelm:\n  argo: https://argoproj.github.io/argo-helm/\n").unwrap()
}
fn route(path: &str) -> Route {
	config().route(path, None, true).unwrap()
}
fn rewrite(path: &str, data: Value) -> Value {
	let out = route(path)
		.rewrite(
			&serde_json::to_vec(&data).unwrap(),
			"application/json",
			LOCAL,
		)
		.unwrap();
	serde_json::from_slice(&out).unwrap()
}

#[test]
fn explicit_or_special_name() {
	let sources = config();
	sources.validate().unwrap();
	for (name, path) in [
		("maven", "group/artifact/1/artifact-1.pom"),
		("gradle", "org/plugin/marker.pom"),
		("gradle-distributions", "gradle-9.0.0-bin.zip"),
		("npm", "@types%2fnode"),
		("pypi", "simple/requests/"),
		("cargo", "config.json"),
		("go", "example.com/some/@v/v1.0.zip"),
		("nuget", "v3/index.json"),
		("gems", "versions"),
		("composer", "packages.json"),
		("debian", "dists/stable/InRelease"),
		("ubuntu", "dists/noble/InRelease"),
		(
			"rpm",
			"releases/43/Everything/x86_64/os/repodata/repomd.xml",
		),
		("alpine", "edge/main/x86_64/APKINDEX.tar.gz"),
		("github", "owner/repo/releases/latest/download/app"),
		("fixed-node", "v22.0.0/node.tar.xz"),
		("helm-argo", "index.yaml"),
	] {
		assert!(sources.is_username(name));
		let full = name
			.strip_prefix("fixed-")
			.map(|s| format!("fixed/{s}"))
			.or_else(|| name.strip_prefix("helm-").map(|s| format!("helm/{s}")))
			.unwrap_or_else(|| name.to_owned());
		let anonymous = sources
			.route(&format!("/{full}/{path}"), None, false)
			.unwrap();
		let user = sources
			.route(&format!("/{path}"), Some(name), true)
			.unwrap();
		assert_eq!(user.url, anonymous.url, "{name}");
		assert_eq!(user.source, name);
	}
	assert_eq!(
		route("/npm/@types%2fnode").url.as_str(),
		"https://registry.npmjs.org/@types%2fnode"
	);
	assert_eq!(route("/org/foo/v1/foo.jar.sha256").source, "maven");
	assert_eq!(
		route("/foo/bar/releases/download/1.0/hello.zip").source,
		"github"
	);
	assert!(sources.route("/npm/pkg", Some("pypi"), true).is_err());
	assert!(sources.route("/pkg", Some("npm"), false).is_err());
	assert!(sources.route("/requests/", None, true).is_err());
}

#[test]
fn fixed_and_redirect_boundaries() {
	let sources = config();
	for path in [
		"/fixed/node/../admin",
		"/fixed/node/%2e%2e/root",
		"/fixed/node/%252f..%252f",
		"/fixed/node/%2f..",
		"/fixed/node/a%5C..",
		"/fixed/node/%00x",
		"/fixed/node/%3Fquery",
		"/fixed/node//example.org",
		"/fixed/node/file?q=redirect",
		"/fixed/node/https://example.org",
		"/fixed/nonexistent/file",
	] {
		assert!(sources.route(path, None, true).is_err(), "{path}");
	}
	let get = route("/fixed/node/file");
	assert_eq!(get.url.as_str(), "https://nodejs.org/dist/file");
	assert!(get.redirect_allowed(&Url::parse("https://nodejs.org/dist/file2").unwrap()));
	for u in [
		"http://nodejs.org/dist/file",
		"https://nodejs.org/dist-admin/file",
		"https://nodejs.org@attacker.example/dist/a",
		"https://127.0.0.1/dist/file",
		"https://nodejs.org/dist/f?x=y",
		"https://nodejs.org:444/dist/file",
	] {
		assert!(!get.redirect_allowed(&Url::parse(u).unwrap()), "{u}");
	}
	for base in [
		"file:///etc/",
		"https://user:pass@trusted.example/",
		"https://[::1]/",
		"https://localhost/",
		"https://127.0.0.1/",
		"https://nodejs.org/path?ok=true",
		"https://nodejs.org/a/../",
	] {
		let mut bad = Sources::default();
		bad.fixed.insert("test".into(), base.into());
		assert!(bad.validate().is_err(), "{base}");
	}
}

#[test]
fn github_releases_only() {
	for path in [
		"/org/repo/releases/download/v1.2/asset",
		"/github/org/repo/releases/latest/download/asset",
		"/gradle/distributions/releases/download/v2/a.zip",
	] {
		let r = route(path);
		assert_eq!(r.url.host_str(), Some("github.com"));
		assert!(r.redirect_allowed(
			&Url::parse("https://release-assets.githubusercontent.com/asset?token=a").unwrap()
		));
		assert!(!r.redirect_allowed(&Url::parse("https://github.com/account/settings").unwrap()));
		assert!(!r.redirect_allowed(
			&Url::parse("https://release-assets.githubusercontent.com.example.org/asset").unwrap()
		));
	}
	assert!(
		config()
			.route("/github/org/repo/tree/master", None, true)
			.is_err()
	);
}

#[test]
fn archive_urls_and_digests_survive_rewrite() {
	let npm = rewrite(
		"/npm/@types%2fnode",
		json!({"versions":{"1":{"dist":{"integrity":"sha512-xyz","tarball":"https://registry.npmjs.org/@types/node/-/node.tgz"}}}}),
	);
	let dist = &npm["versions"]["1"]["dist"];
	assert_eq!(dist["integrity"], "sha512-xyz");
	assert_eq!(
		dist["tarball"],
		format!("{LOCAL}/npm/@types/node/-/node.tgz")
	);
	let pypi = rewrite(
		"/pypi/simple/pip/",
		json!({"files":[{"url":"https://files.pythonhosted.org/packages/xx/pip.whl"}]}),
	);
	assert_eq!(
		pypi["files"][0]["url"],
		format!("{LOCAL}/pypi/packages/xx/pip.whl")
	);
	let html = route("/pypi/simple/pip/")
		.rewrite(
			br#"<a href="https://files.pythonhosted.org/packages/a/pip.whl#sha256=abc">"#,
			"text/html",
			LOCAL,
		)
		.unwrap();
	assert!(
		std::str::from_utf8(&html)
			.unwrap()
			.contains("/pypi/packages/a/pip.whl#sha256=abc")
	);
	let wheel = route("/pypi/packages/a/pip.whl");
	assert!(wheel.cacheable && !wheel.needs_rewrite("application/octet-stream"));
	assert_eq!(
		wheel.url.as_str(),
		"https://files.pythonhosted.org/packages/a/pip.whl"
	);
}

#[test]
fn helm_links() {
	let index=b"entries:\n  sample:\n  - urls: [relative.tgz, https://github.com/o/r/releases/download/v1/a.tgz, https://foreign.example/b.tgz]\n    digest: abc\n";
	let data = route("/index.yaml")
		.rewrite(index, "application/octet-stream", LOCAL)
		.unwrap();
	let index: Value = noyalib::from_slice(&data).unwrap();
	let chart = &index["entries"]["sample"][0];
	assert_eq!(chart["digest"], "abc");
	assert_eq!(
		chart["urls"],
		json!([
			format!("{LOCAL}/helm/argo/relative.tgz"),
			format!("{LOCAL}/helm/argo/github/o/r/releases/download/v1/a.tgz")
		])
	);
	assert_eq!(
		route("/helm/argo/github/o/r/releases/download/v1/a.tgz")
			.url
			.host_str(),
		Some("github.com")
	);
}

#[test]
fn cargo_nuget_composer() {
	let c = rewrite("/cargo/config.json", json!({}));
	assert_eq!(c["auth-required"], true);
	assert_eq!(
		c["dl"],
		format!("{LOCAL}/cargo/crates/{{crate}}/{{crate}}-{{version}}.crate")
	);
	let n = rewrite(
		"/nuget/v3/index.json",
		json!({"resources":[{"@id":"https://api.nuget.org/v3-flatcontainer/"}]}),
	);
	assert_eq!(
		n["resources"][0]["@id"],
		format!("{LOCAL}/nuget/v3-flatcontainer/")
	);
	let m = rewrite(
		"/composer/p2/psr/log.json",
		json!({"packages":{"psr/log":[{"dist":{"url":"https://api.github.com/repos/php-fig/log/zipball/abc"}}]}}),
	);
	assert_eq!(
		m["packages"]["psr/log"][0]["dist"]["url"],
		format!("{LOCAL}/composer/github/repos/php-fig/log/zipball/abc")
	);
	assert!(
		config()
			.route("/composer/github/user/info", None, true)
			.is_err()
	);
}

#[test]
fn nuget_gzip_registration() {
	use flate2::{Compression, write::GzEncoder};
	use std::io::Write;
	let mut gz = GzEncoder::new(Vec::new(), Compression::default());
	gz.write_all(br#"{"packageContent":"https://api.nuget.org/v3-flatcontainer/a/1/a.1.nupkg"}"#)
		.unwrap();
	let meta = route("/nuget/v3/registration5-gz-semver2/a/index.json");
	let result = meta
		.rewrite(&gz.finish().unwrap(), "application/json", LOCAL)
		.unwrap();
	assert_eq!(
		serde_json::from_slice::<Value>(&result).unwrap()["packageContent"],
		format!("{LOCAL}/nuget/v3-flatcontainer/a/1/a.1.nupkg")
	);
	assert!(
		meta.rewrite(&[0x1f, 0x8b], "application/json", LOCAL)
			.is_err()
	);
}

#[test]
fn mutable_metadata_not_cached() {
	for path in [
		"/maven/g/a/maven-metadata.xml",
		"/maven/g/a/1-SNAPSHOT/a.jar",
		"/github/r/r/releases/latest/download/binary",
		"/helm/argo/github/r/r/releases/latest/download/foo.tgz",
		"/go/golang.org/x/net/@v/list",
		"/npm/lodash",
		"/ubuntu/dists/noble/InRelease",
		"/helm/argo/index.yaml",
	] {
		assert!(!route(path).cacheable, "{path}");
	}
	for path in [
		"/github/r/r/releases/download/v1/binary",
		"/r/r/releases/download/v1/binary",
		"/fixed/node/v22.0.0/node.tar.gz",
		"/go/golang.org/x/net/@v/v0.40.0.zip",
		"/gems/gems/rake-13.2.0.gem",
		"/nuget/v3-flatcontainer/a/1/a.1.nupkg",
		"/cargo/crates/anyhow/anyhow-1.0.105.crate",
	] {
		let download = route(path);
		assert!(
			download.cacheable && !download.needs_rewrite("application/octet-stream"),
			"{path}"
		);
	}
}

#[test]
fn go_checksum_proxy() {
	assert!(route("/go/sumdb/sum.golang.org/supported").local_response());
	let lookup = route("/go/sumdb/sum.golang.org/lookup/golang.org/x/net@v0.40.0");
	assert_eq!(
		lookup.url.as_str(),
		"https://sum.golang.org/lookup/golang.org/x/net@v0.40.0"
	);
	assert!(!lookup.local_response());
	assert!(
		config()
			.route("/go/sumdb/invalid.example/supported", None, false)
			.is_err()
	);
}

#[test]
fn pypi_html_links_are_rewritten_once() {
	let route = route("/pypi/simple/pip/");
	assert!(route.may_rewrite());
	let html = r#"π <a href="/simple/pip/">pip</a> https://pypi.org/simple/pip/ https://files.pythonhosted.org/packages/pip.whl#sha256=1"#;
	let output = route.rewrite(html.as_bytes(), "text/html", LOCAL).unwrap();
	assert_eq!(
		String::from_utf8(output).unwrap(),
		format!(
			r#"π <a href="{LOCAL}/pypi/simple/pip/">pip</a> {LOCAL}/pypi/simple/pip/ {LOCAL}/pypi/packages/pip.whl#sha256=1"#
		)
	);
}
