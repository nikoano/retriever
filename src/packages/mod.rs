use std::collections::BTreeMap;

use anyhow::{Context, Result, bail, ensure};
use percent_encoding::percent_decode_str;
use url::{Host, Url};

pub(crate) mod metadata;
#[cfg(test)]
mod tests;

pub const METADATA_LIMIT: usize = 64 * 1024 * 1024;
// Владелец GitHub не может называться ~. Экранируем совпадающие с Releases пути чартов.
const HELM_LOCAL: &str = "github/~/";

#[derive(Default, Hash)]
pub struct Sources {
	pub helm: BTreeMap<String, String>,
	pub fixed: BTreeMap<String, String>,
	pub(crate) repositories: BTreeMap<(String, String), crate::mirror::Repository>,
}

#[derive(Debug)]
pub struct Route {
	pub url: Url,
	pub source: String,
	pub cacheable: bool,
	base: Url,
	metadata: Option<Metadata>,
	authenticated: bool,
}

#[derive(Debug, Clone, Copy)]
enum Metadata {
	Npm,
	PyPi,
	Cargo,
	Helm,
	NuGet,
	Composer,
}

const ORIGINS: &[(&str, &str)] = &[
	("maven", "https://repo.maven.apache.org/maven2/"),
	("gradle", "https://plugins.gradle.org/m2/"),
	(
		"gradle-distributions",
		"https://services.gradle.org/distributions/",
	),
	("npm", "https://registry.npmjs.org/"),
	("pypi", "https://pypi.org/simple/"),
	("cargo", "https://index.crates.io/"),
	("go", "https://proxy.golang.org/"),
	("nuget", "https://api.nuget.org/"),
	("gems", "https://rubygems.org/"),
	("composer", "https://repo.packagist.org/"),
	("debian", "https://deb.debian.org/debian/"),
	("debian-security", "https://deb.debian.org/debian-security/"),
	("ubuntu", "https://archive.ubuntu.com/ubuntu/"),
	("ubuntu-security", "https://security.ubuntu.com/ubuntu/"),
	("ubuntu-ports", "https://ports.ubuntu.com/ubuntu-ports/"),
	("alpine", "https://dl-cdn.alpinelinux.org/alpine/"),
	("rpm", "https://dl.fedoraproject.org/pub/fedora/linux/"),
	("github", "https://github.com/"),
];

fn builtin(s: &str) -> Option<&'static str> {
	ORIGINS
		.iter()
		.find(|(name, _)| *name == s)
		.map(|(_, url)| *url)
}

pub(crate) fn valid_name(s: &str) -> bool {
	!s.is_empty()
		&& s.len() <= 64
		&& s.bytes()
			.all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
		&& !matches!(s, "." | "..")
}

pub(crate) fn safe_path(path: &str) -> bool {
	let Ok(decoded) = percent_decode_str(path).decode_utf8() else {
		return false;
	};
	!decoded
		.chars()
		.any(|c| c.is_control() || matches!(c, '\\' | '%' | '?' | '#' | ';'))
		&& !decoded.contains("//")
		&& !decoded.split('/').any(|p| matches!(p, "." | ".."))
}

pub(crate) fn npm_tarball(path: &str) -> bool {
	percent_decode_str(path)
		.decode_utf8()
		.is_ok_and(|path| path.contains("/-/") && path.ends_with(".tgz"))
}

fn safe_origin(u: &Url) -> bool {
	u.scheme() == "https"
		&& u.username().is_empty()
		&& u.password().is_none()
		&& u.fragment().is_none()
		&& safe_path(u.path())
		&& matches!(u.host(), Some(Host::Domain(d)) if d.contains('.') && !d.ends_with('.') && d != "localhost" && !d.ends_with(".localhost"))
}

fn configured_base(s: &str) -> Result<Url> {
	let url = Url::parse(s)?;
	ensure!(
		safe_origin(&url)
			&& url.query().is_none()
			&& safe_path(s.strip_prefix("https://").unwrap_or(s)),
		"нужен базовый URL HTTPS без параметров и учётных данных"
	);
	Ok(Url::parse(&format!(
		"{}/",
		url.as_str().trim_end_matches('/')
	))?)
}

fn release_path(path: &str) -> bool {
	match path
		.trim_start_matches('/')
		.split('/')
		.collect::<Vec<_>>()
		.as_slice()
	{
		[owner, repo, "releases", "download", tag, file] if !tag.is_empty() && !file.is_empty() => {
			valid_name(owner) && valid_name(repo)
		}
		[owner, repo, "releases", "latest", "download", file] if !file.is_empty() => {
			valid_name(owner) && valid_name(repo)
		}
		_ => false,
	}
}

fn composer_zip(path: &str) -> bool {
	matches!(path.trim_start_matches('/').split('/').collect::<Vec<_>>().as_slice(),
		["repos",owner,repo,"zipball",sha] if valid_name(owner) && valid_name(repo) && valid_name(sha))
}

fn infer(path: &str) -> Result<&'static str> {
	if release_path(path) {
		return Ok("github");
	}
	if path.starts_with("distributions/gradle-") {
		return Ok("gradle-distributions");
	}
	if path.contains("/@v/") || path.starts_with("sumdb/sum.golang.org/") {
		return Ok("go");
	}
	if path == "v3/index.json" || path.starts_with("v3-flatcontainer/") {
		return Ok("nuget");
	}
	let artifact = match path.rsplit_once('.') {
		Some((file, "md5" | "sha1" | "sha256" | "sha512")) => file,
		_ => path,
	};
	let artifact = artifact.strip_suffix(".asc").unwrap_or(artifact);
	if artifact.contains(".gradle.plugin/") && artifact.ends_with(".pom") {
		return Ok("gradle");
	}
	if artifact.matches('/').count() >= 2
		&& ["/maven-metadata.xml", ".jar", ".pom", ".aar", ".module"]
			.iter()
			.any(|ext| artifact.ends_with(ext))
	{
		return Ok("maven");
	}
	bail!("неоднозначный источник, нужен явный путь или логин репозитория")
}

impl Sources {
	pub fn validate(&self) -> Result<()> {
		for (name, base) in self.helm.iter().chain(&self.fixed) {
			ensure!(valid_name(name), "недопустимое имя источника");
			configured_base(base).with_context(|| format!("источник {name}"))?;
		}
		Ok(())
	}

	fn custom(&self, user: &str) -> Option<&str> {
		user.strip_prefix("helm-")
			.and_then(|n| self.helm.get(n))
			.or_else(|| user.strip_prefix("fixed-").and_then(|n| self.fixed.get(n)))
			.map(String::as_str)
	}

	pub fn is_username(&self, user: &str) -> bool {
		builtin(user).is_some() || self.custom(user).is_some()
	}

	pub fn route(
		&self,
		path_and_query: &str,
		username: Option<&str>,
		authenticated: bool,
	) -> Result<Route> {
		let (path, query) = path_and_query
			.split_once('?')
			.map_or((path_and_query, None), |(p, q)| (p, Some(q)));
		ensure!(
			path.starts_with('/') && !path_and_query.contains('#') && safe_path(path),
			"недопустимый путь"
		);
		let path = &path[1..];
		let username = username.filter(|_| authenticated);
		let release = release_path(path);
		// Владелец репозитория GitHub может называться fixed или helm.
		// При совпадении имён отдаём приоритет настроенному источнику.
		let explicit = match path.split_once('/') {
			Some((kind @ ("fixed" | "helm"), tail)) => {
				let (name, rest) = tail
					.split_once('/')
					.context("укажите имя и путь источника")?;
				let source = format!("{kind}-{name}");
				(!release || self.custom(&source).is_some()).then_some((source, rest))
			}
			Some((name, tail)) if !release && builtin(name).is_some() => {
				Some((name.to_owned(), tail))
			}
			_ => None,
		};
		let (source, mut rest) = if let Some(selected) = explicit {
			selected
		} else {
			let source = match username {
				Some(s) => s.to_owned(),
				None if path == "index.yaml" && self.helm.len() == 1 => {
					format!("helm-{}", self.helm.keys().next().unwrap())
				}
				None => infer(path)?.to_owned(),
			};
			(source, path)
		};
		ensure!(
			username.is_none_or(|name| name == source),
			"логин не соответствует источнику"
		);
		let mut base = match builtin(&source) {
			Some(url) => Url::parse(url)?,
			None => configured_base(self.custom(&source).context("источник не настроен")?)?,
		};
		let mut metadata = None;
		let cacheable = match source.as_str() {
			"maven" | "gradle" => {
				let path = percent_decode_str(rest).decode_utf8()?;
				!path.contains("SNAPSHOT")
					&& !path.contains("maven-metadata.")
					&& rest.contains('/')
			}
			"gradle-distributions" => {
				rest = rest.strip_prefix("distributions/").unwrap_or(rest);
				ensure!(
					rest.starts_with("gradle-") && !rest.contains('/'),
					"некорректное имя дистрибутива"
				);
				true
			}
			"github" => {
				ensure!(
					release_path(rest),
					"допускаются только файлы GitHub Releases"
				);
				rest.contains("/releases/download/")
			}
			"npm" => {
				if !npm_tarball(rest) {
					metadata = Some(Metadata::Npm);
				}
				metadata.is_none()
			}
			"pypi" => {
				if rest.starts_with("packages/") {
					base = Url::parse("https://files.pythonhosted.org/")?;
					true
				} else {
					rest = if rest == "simple" {
						""
					} else {
						rest.strip_prefix("simple/").unwrap_or(rest)
					};
					metadata = Some(Metadata::PyPi);
					false
				}
			}
			"cargo" => {
				if let Some(file) = rest.strip_prefix("crates/") {
					base = Url::parse("https://static.crates.io/crates/")?;
					rest = file;
					true
				} else {
					if rest == "config.json" {
						metadata = Some(Metadata::Cargo);
					}
					false
				}
			}
			"nuget" => {
				if let Some(search) = rest.strip_prefix("search/") {
					base = Url::parse("https://azuresearch-usnc.nuget.org/")?;
					rest = search;
				}
				if rest.ends_with(".json") || matches!(rest, "autocomplete" | "query") {
					metadata = Some(Metadata::NuGet);
				}
				rest.ends_with(".nupkg")
			}
			"composer" => {
				if let Some(zip) = rest.strip_prefix("github/") {
					ensure!(composer_zip(zip), "ожидался архив Composer с GitHub");
					base = Url::parse("https://api.github.com/")?;
					rest = zip;
					zip.rsplit('/')
						.next()
						.is_some_and(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
				} else {
					if rest == "packages.json" || rest.starts_with("p2/") {
						metadata = Some(Metadata::Composer);
					}
					false
				}
			}
			"go" => {
				if let Some(file) = rest.strip_prefix("sumdb/") {
					rest = file
						.strip_prefix("sum.golang.org/")
						.context("неизвестный сервер контрольных сумм")?;
					ensure!(
						rest == "supported"
							|| rest == "latest"
							|| rest.starts_with("lookup/")
							|| rest.starts_with("tile/"),
						"неизвестный запрос sumdb"
					);
					base = Url::parse("https://sum.golang.org/")?;
					false
				} else {
					rest.contains("/@v/")
						&& !percent_decode_str(rest).decode_utf8()?.ends_with("/list")
				}
			}
			"gems" => rest.ends_with(".gem"),
			"rpm" | "debian" | "debian-security" | "ubuntu" | "ubuntu-ports"
			| "ubuntu-security" | "alpine" => {
				rest.ends_with(".rpm")
					|| rest.ends_with(".deb")
					|| rest.ends_with(".apk")
					|| rest.contains("/by-hash/")
			}
			k if k.starts_with("helm-") => {
				if let Some(path) = rest.strip_prefix(HELM_LOCAL) {
					rest = path;
				} else if let Some(asset) = rest.strip_prefix("github/") {
					ensure!(release_path(asset), "ожидался файл GitHub Releases");
					base = Url::parse("https://github.com/")?;
					rest = asset;
				}
				if rest == "index.yaml" {
					metadata = Some(Metadata::Helm);
				}
				rest.ends_with(".tgz") && !rest.contains("/releases/latest/download/")
			}
			k if k.starts_with("fixed-") => {
				ensure!(
					query.is_none(),
					"параметры фиксированного источника запрещены"
				);
				true
			}
			_ => bail!("неизвестный источник"),
		};
		let mut url = base.clone();
		url.set_path(&format!("{}{rest}", base.path()));
		url.set_query(query);
		ensure!(
			safe_origin(&url) && url.path().starts_with(base.path()),
			"выход за пределы источника"
		);
		Ok(Route {
			url,
			source,
			cacheable,
			base,
			metadata,
			authenticated,
		})
	}
}

impl Route {
	// Без успешной пробы Go обходит зеркало и подключается напрямую к базе сумм.
	pub fn local_response(&self) -> bool {
		self.source == "go"
			&& self.url.host_str() == Some("sum.golang.org")
			&& self.url.path() == "/supported"
	}

	pub fn redirect_allowed(&self, url: &Url) -> bool {
		if !safe_origin(url) {
			return false;
		}
		if self.source.starts_with("fixed-") {
			return url.origin() == self.base.origin()
				&& url.path().starts_with(self.base.path())
				&& url.query().is_none();
		}
		if url.port().is_some() && url.origin() != self.base.origin() {
			return false;
		}
		let host = url.host_str().unwrap_or_default();
		let github_cdn = matches!(
			host,
			"release-assets.githubusercontent.com"
				| "objects.githubusercontent.com"
				| "github-releases.githubusercontent.com"
		);
		let github_release = host == "github.com" && release_path(url.path());
		if self.base.host_str() == Some("github.com") {
			return github_release || github_cdn;
		}
		if self.source.starts_with("helm-") {
			return (url.origin() == self.base.origin()
				&& url.path().starts_with(self.base.path()))
				|| github_release
				|| github_cdn;
		}
		if self.source == "composer" && self.base.host_str() == Some("api.github.com") {
			return host == "codeload.github.com"
				|| (host == "api.github.com" && composer_zip(url.path()));
		}
		if url.origin() == self.base.origin() && url.path().starts_with(self.base.path()) {
			return true;
		}
		match self.source.as_str() {
			"gradle-distributions" => {
				github_release || github_cdn || host == "downloads.gradle.org"
			}
			"gradle" => matches!(
				host,
				"plugins-artifacts.gradle.org" | "repo.maven.apache.org" | "repo1.maven.org"
			),
			"go" => {
				host == "storage.googleapis.com"
					&& url.path().starts_with("/proxy-golang-org-prod/")
			}
			"gems" => matches!(host, "index.rubygems.org" | "rubygems.org"),
			"nuget" => host == "globalcdn.nuget.org",
			"debian" | "debian-security" => host == "cdn-fastly.deb.debian.org",
			_ => false,
		}
	}
}
