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
fn gradle_marker_and_sidecars_share_the_same_registry() {
	let marker = "org/example/example.gradle.plugin/1.0/example.gradle.plugin-1.0.pom";
	for suffix in [
		"",
		".sha1",
		".sha256",
		".sha512",
		".md5",
		".asc",
		".asc.sha256",
	] {
		let file = format!("{marker}{suffix}");
		assert_eq!(
			route(&format!("/{file}")).url.as_str(),
			format!("https://plugins.gradle.org/m2/{file}")
		);
		assert_eq!(route(&format!("/maven/{file}")).source, "maven");
		assert_eq!(
			route(&format!("/org/foo/1/foo.pom{suffix}")).source,
			"maven"
		);
	}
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
fn helm_local_charts_round_trip_even_with_github_paths() -> Result<()> {
	let sources = config();
	let index = sources.route("/index.yaml", Some("helm-argo"), true)?;
	let paths = [
		"github/chart.tgz",
		"github/o/r/releases/download/v1/a.tgz",
		"github/~/chart.tgz",
		"releases/download/v1/a.tgz",
		"https://github.com/o/r/releases/download/v1/a.tgz",
	];
	let body = format!("entries: {{sample: [{{urls: [{}]}}]}}", paths.join(", "));
	let data = index.rewrite(body.as_bytes(), "application/yaml", LOCAL)?;
	let doc: Value = noyalib::from_slice(&data)?;
	let urls = doc["entries"]["sample"][0]["urls"].as_array().unwrap();
	assert_eq!(urls.len(), paths.len());
	for (url, path) in urls.iter().zip(paths) {
		let local = url.as_str().unwrap().strip_prefix(LOCAL).unwrap();
		let expected = index.url.join(path)?;
		for login in [None, Some("helm-argo")] {
			let chart = sources.route(local, login, true)?;
			assert_eq!(chart.source, "helm-argo");
			assert_eq!(chart.url, expected);
		}
	}
	Ok(())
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
fn npm_tarball_suffix_in_package_name_is_metadata() {
	for path in ["/npm/@example%2ffixture.tgz", "/npm/@example/fixture.tgz"] {
		let metadata = route(path);
		assert!(!metadata.cacheable, "{path}");
		assert!(metadata.needs_rewrite("application/json"), "{path}");
	}
	let archive = route("/npm/@example/fixture.tgz/-/fixture.tgz-1.0.0.tgz");
	assert!(archive.cacheable && !archive.may_rewrite());
}

#[test]
fn mutable_metadata_not_cached() {
	for path in [
		"/maven/g/a/maven-metadata.xml",
		"/maven/g/a/%6Daven-metadata.xml",
		"/maven/g/a/1-SNAPSHOT/a.jar",
		"/gradle/g/a/1-%53NAPSHOT/a.jar",
		"/github/r/r/releases/latest/download/binary",
		"/helm/argo/github/r/r/releases/latest/download/foo.tgz",
		"/go/golang.org/x/net/@v/list",
		"/go/golang.org/x/net/@v/%6Cist",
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
fn pypi_html_only_rewrites_links() -> Result<()> {
	let route = route("/pypi/simple/pip/");
	assert!(route.may_rewrite());
	let untouched = r#"π https://pypi.org/simple/pip/ <!-- <a href="/simple/comment"> --> <script>let url = 'https://files.pythonhosted.org/packages/pip.whl';</script>"#;
	let html = format!(
		r#"{untouched}<a data-href="/simple/fixture/" href='/simple/pip/'>pip</a><a href=https://files.pythonhosted.org/packages/pip.whl#sha256=1>x</a>"#
	);
	let output = route.rewrite(html.as_bytes(), "text/html", LOCAL)?;
	let expected = format!(
		r#"{untouched}<a data-href="/simple/fixture/" href="{LOCAL}/pypi/simple/pip/">pip</a><a href="{LOCAL}/pypi/packages/pip.whl#sha256=1">x</a>"#
	);
	assert_eq!(String::from_utf8(output)?, expected);
	Ok(())
}

#[test]
fn pypi_html_decodes_entities_before_routing() -> Result<()> {
	let route = route("/pypi/simple/pip/");
	let html=br#"<a href="https&#58;//files.pythonhosted.org/packages/a.whl?a=1&amp;b=2#sha256=123" data-requires-python="&gt;=3">file</a><a href="../next/">next</a><a href="https://other.example/simple/">elsewhere</a>"#;
	let output = String::from_utf8(route.rewrite(html, "text/html", LOCAL)?)?;
	assert!(output.contains(&format!(
		r#"href="{LOCAL}/pypi/packages/a.whl?a=1&amp;b=2#sha256=123""#
	)));
	assert!(output.contains(r#"data-requires-python="&gt;=3""#));
	assert!(output.contains(&format!(r#"href="{LOCAL}/pypi/simple/next/""#)));
	assert!(output.contains(r#"href="https://other.example/simple/""#));
	assert!(!output.contains("&amp;amp;"));
	assert!(route.rewrite(&[0xff], "text/html", LOCAL).is_err());
	Ok(())
}

#[test]
fn shared_metadata_walk_visits_nested_links() {
	let doc = rewrite(
		"/npm/example",
		json!({
			"dist":{"tarball":"https://registry.npmjs.org/example/-/a.tgz"},
			"versions":{"1":{"dist":{"tarball":"https://registry.npmjs.org/example/-/b.tgz"}}}
		}),
	);
	assert_eq!(
		doc["dist"]["tarball"],
		format!("{LOCAL}/npm/example/-/a.tgz")
	);
	assert_eq!(
		doc["versions"]["1"]["dist"]["tarball"],
		format!("{LOCAL}/npm/example/-/b.tgz")
	);
	let doc = rewrite(
		"/nuget/v3/index.json",
		json!({
			"resources":[{"@id":"https://azuresearch-ussc.nuget.org/query"}],
			"other":["https://api.nuget.org/path", "https://different.example/file"],
		}),
	);
	assert_eq!(
		doc["resources"][0]["@id"],
		format!("{LOCAL}/nuget/search/query")
	);
	assert_eq!(doc["other"][0], format!("{LOCAL}/nuget/path"));
	assert_eq!(doc["other"][1], "https://different.example/file");
}

#[test]
fn unavailable_helm_links_are_omitted_from_builtin_index() -> Result<()> {
	let yaml=b"entries: {chart: [{urls: [a.tgz, 42]}, {urls: [https://other.test/chart.tgz]}, {urls: []}, {name: x}]}";
	let out = route("/index.yaml").rewrite(yaml, "application/yaml", LOCAL)?;
	let doc: Value = noyalib::from_slice(&out)?;
	assert_eq!(
		doc["entries"]["chart"],
		json!([{"urls":[format!("{LOCAL}/helm/argo/a.tgz")]}])
	);
	Ok(())
}

#[test]
fn configured_sources_own_their_explicit_release_paths() -> Result<()> {
	let sources = config();
	for (kind, name, base) in [
		("fixed", "node", "https://nodejs.org/dist/"),
		("helm", "argo", "https://argoproj.github.io/argo-helm/"),
	] {
		for path in [
			"releases/download/v1/test.tgz",
			"releases/latest/download/test.tgz",
		] {
			let full = format!("/{kind}/{name}/{path}");
			let login = format!("{kind}-{name}");
			for (user, auth) in [(None, false), (None, true), (Some(login.as_str()), true)] {
				let route = sources.route(&full, user, auth)?;
				assert_eq!(route.url.as_str(), format!("{base}{path}"));
				assert_eq!(route.source, login);
			}
			let explicit = sources.route(&format!("/github{full}"), None, false)?;
			assert_eq!(explicit.url.as_str(), format!("https://github.com{full}"));
			assert!(sources.route(&full, Some("maven"), true).is_err());
			let unconfigured = Sources::default().route(&full, None, true)?;
			assert_eq!(unconfigured.source, "github");
		}
	}
	Ok(())
}
