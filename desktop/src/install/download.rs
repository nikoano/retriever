use super::*;
use reqwest::{Client, Proxy, Url};
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader};
use tokio::io::AsyncWriteExt;

pub(super) use releases::version;
use retriever_core::updates::{self as releases, REPOSITORY};
const CHECKSUMS: &str = "SHA256SUMS";
const BUNDLE: &str = "SHA256SUMS.sigstore.json";
const MANIFEST_LIMIT: u64 = 1024 * 1024;
const ASSET_LIMIT: u64 = 512 * 1024 * 1024;
const RELEASE_PAGE_BYTES: u64 = 4 * 1024 * 1024;
const RELEASE_PAGE_LIMIT: u32 = 20;

#[derive(serde::Deserialize)]
struct Release {
	tag_name: String,
	draft: bool,
	prerelease: bool,
	assets: Vec<Asset>,
}

#[derive(serde::Deserialize)]
struct Asset {
	name: String,
	state: String,
	size: u64,
}

impl Release {
	fn compatible(self, dmg: &str) -> Option<Version> {
		if self.draft
			|| self.prerelease
			|| !self.assets.iter().any(|a| {
				a.name == dmg && a.state == "uploaded" && (1..=ASSET_LIMIT).contains(&a.size)
			}) {
			return None;
		}
		tag(&self.tag_name).ok()
	}
}

struct Source {
	base: Url,
	pinned: Option<Version>,
	github: bool,
	index: Option<Url>,
}

impl Source {
	fn new(mirror: &str) -> Result<Self> {
		let github = mirror.trim().is_empty();
		let mut base = if github {
			Url::parse(&format!(
				"https://github.com/{REPOSITORY}/releases/download/"
			))?
		} else {
			Url::parse(&format!("{}/", mirror.trim().trim_end_matches('/')))
				.context("Некорректный адрес зеркала обновлений")?
		};
		ensure!(
			base.scheme() == "https"
				&& base.host().is_some()
				&& base.username().is_empty()
				&& base.password().is_none()
				&& base.query().is_none()
				&& base.fragment().is_none(),
			"Укажите HTTPS-адрес каталога релизов без параметров и учётных данных"
		);
		let pinned = base
			.path()
			.trim_end_matches('/')
			.rsplit('/')
			.next()
			.and_then(|v| v.strip_prefix('v'))
			.and_then(|v| version(v).ok());
		if pinned.is_some() {
			base = base.join("../")?;
		}
		Ok(Self {
			base,
			pinned,
			github,
			index: None,
		})
	}
	fn retriever(mirror: &str) -> Result<Self> {
		let root = releases::mirror_base(mirror)?.join(&format!("{REPOSITORY}/releases/"))?;
		Ok(Self {
			base: root.join("download/")?,
			index: Some(root.join("latest/download/latest.txt")?),
			github: false,
			pinned: None,
		})
	}

	fn release(&self, desired: &Version) -> Result<Url> {
		ensure!(
			self.pinned.as_ref().is_none_or(|v| v == desired),
			"Зеркало указывает на другую версию"
		);
		Ok(self.base.join(&format!("v{desired}/"))?)
	}
	async fn update<F: Future<Output = Result<(Vec<u8>, bool)>>>(
		&self,
		current: &Version,
		dmg: Option<&str>,
		get: impl Fn(Url, u64) -> F,
	) -> Result<Option<Version>> {
		let api = format!("https://api.github.com/repos/{REPOSITORY}/releases");
		let candidate = if let Some(v) = &self.pinned {
			v.clone()
		} else if self.github {
			if let Some(dmg) = dmg {
				let mut best = None;
				// Порядок публикации не гарантирует порядок версий. URL из Link не открываем.
				for page in 1..=RELEASE_PAGE_LIMIT {
					let url = Url::parse(&format!("{api}?per_page=20&page={page}"))?;
					let (data, more) = get(url, RELEASE_PAGE_BYTES).await?;
					let releases: Vec<Release> = serde_json::from_slice(&data)?;
					best = releases
						.into_iter()
						.filter_map(|r| r.compatible(dmg))
						.filter(|v| v > current)
						.chain(best)
						.max();
					if !more {
						return Ok(best);
					}
				}
				bail!("Превышено ограничение на число страниц релизов GitHub");
			}
			let (data, _) = get(Url::parse(&format!("{api}/latest"))?, MANIFEST_LIMIT).await?;
			let release: serde_json::Value = serde_json::from_slice(&data)?;
			tag(release["tag_name"]
				.as_str()
				.context("GitHub не вернул тег релиза")?)?
		} else {
			let (data, _) = get(
				self.index.clone().unwrap_or(self.base.join("latest.txt")?),
				MANIFEST_LIMIT,
			)
			.await?;
			tag(std::str::from_utf8(&data)?.trim())?
		};
		if &candidate <= current {
			return Ok(None);
		}
		if let Some(dmg) = dmg {
			let (data, _) = get(self.release(&candidate)?.join(CHECKSUMS)?, MANIFEST_LIMIT).await?;
			if listed_hash(std::str::from_utf8(&data)?, dmg)?.is_none() {
				return Ok(None);
			}
		}
		Ok(Some(candidate))
	}
}

fn tag(text: &str) -> Result<Version> {
	version(text.strip_prefix('v').context("Ожидается тег vX.Y.Z")?)
}

// Весь сеанс, включая запрос Cosign к Sigstore, использует выбранный маршрут.
struct Session {
	source: Source,
	client: Client,
	proxy: String,
	_route: releases::Client,
}

impl Session {
	async fn open(
		options: &crate::controller::Options,
		yaml: &str,
		automatic: bool,
	) -> Result<Option<Self>> {
		let mut cfg = if yaml.trim().is_empty() {
			Default::default()
		} else {
			releases::Client::config(&retriever_core::engine::document(yaml)?)?
		};
		if automatic && !cfg.updates.enabled {
			return Ok(None);
		}
		if options.update_direct || !options.update_proxy.is_empty() {
			cfg.updates.transport = releases::Transport::Direct;
			cfg.updates.via = None;
		}
		let route = releases::Client::new(cfg)?;
		let (source, auth) = if !options.update_mirror.trim().is_empty() {
			let url = &options.update_mirror;
			let source = if options.retriever_mirror {
				Source::retriever(url)?
			} else {
				Source::new(url)?
			};
			(source, None)
		} else if let Some(url) = &route.options.mirror {
			(
				Source::retriever(url)?,
				route
					.options
					.auth
					.as_ref()
					.map(|a| (&*a.username, &*a.password)),
			)
		} else {
			(Source::new("")?, None)
		};
		let proxy = route
			.proxy()
			.await?
			.unwrap_or_else(|| options.update_proxy.clone());
		let client = client(&proxy, auth)?;
		Ok(Some(Self {
			source,
			client,
			proxy,
			_route: route,
		}))
	}
}

fn client(proxy: &str, auth: Option<(&str, &str)>) -> Result<Client> {
	let mut builder = Client::builder()
		.user_agent(concat!("RetrieverDesktop/", env!("CARGO_PKG_VERSION")))
		.no_proxy()
		.https_only(true)
		.connect_timeout(Duration::from_secs(20))
		.timeout(Duration::from_secs(600));
	if let Some((user, password)) = auth {
		use base64::Engine;
		let value = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"));
		let mut header = reqwest::header::HeaderValue::from_str(&format!("Basic {value}"))?;
		header.set_sensitive(true);
		let mut headers = reqwest::header::HeaderMap::new();
		headers.insert(reqwest::header::AUTHORIZATION, header);
		builder = builder
			.default_headers(headers)
			.redirect(reqwest::redirect::Policy::none());
	}
	if !proxy.trim().is_empty() {
		builder = builder.proxy(
			Proxy::all(proxy.trim())
				.map_err(|_| anyhow::anyhow!("Некорректный адрес прокси обновлений"))?,
		);
	}
	Ok(builder.build()?)
}

async fn metadata(client: &Client, url: Url, limit: u64) -> Result<(Vec<u8>, bool)> {
	let response = client.get(url).send().await?;
	let more = response
		.headers()
		.get_all(reqwest::header::LINK)
		.iter()
		.any(|value| {
			value
				.to_str()
				.is_ok_and(|text| text.contains("rel=\"next\""))
		});
	let mut data = Vec::new();
	fetch(response, &mut data, limit).await?;
	Ok((data, more))
}

async fn fetch(
	response: reqwest::Response,
	mut out: impl tokio::io::AsyncWrite + Unpin,
	limit: u64,
) -> Result<()> {
	let mut response = response.error_for_status()?;
	ensure!(
		response.status() == reqwest::StatusCode::OK,
		"Неполный ответ сервера обновлений"
	);
	let mut size = 0;
	while let Some(chunk) = response.chunk().await? {
		size += chunk.len() as u64;
		ensure!(size <= limit, "Файл обновления превышает допустимый размер");
		out.write_all(&chunk).await?;
	}
	out.flush().await?;
	ensure!(size != 0, "Пустой ответ сервера обновлений");
	Ok(())
}

fn listed_hash(manifest: &str, asset: &str) -> Result<Option<String>> {
	let mut found = None;
	for line in manifest.lines() {
		if let Some((hash, name)) = line.split_once("  ")
			&& name == asset
		{
			ensure!(
				found.is_none() && hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_hexdigit()),
				"Неоднозначная или неверная контрольная сумма {asset}"
			);
			found = Some(hash.to_ascii_lowercase());
		}
	}
	Ok(found)
}

fn expected(manifest: &str, asset: &str) -> Result<String> {
	listed_hash(manifest, asset)?
		.with_context(|| format!("В подписанном списке отсутствует {asset}"))
}

pub(super) fn checksum(path: &Path) -> Result<String> {
	let mut file = BufReader::with_capacity(128 * 1024, File::open(path)?);
	let mut hash = Sha256::new();
	loop {
		let buf = file.fill_buf()?;
		let len = buf.len();
		if len == 0 {
			break;
		}
		hash.update(buf);
		file.consume(len);
	}
	use std::fmt::Write;
	let mut out = String::with_capacity(64);
	for byte in hash.finalize() {
		write!(out, "{byte:02x}")?;
	}
	Ok(out)
}

fn cosign() -> Result<PathBuf> {
	// На Windows не запускаем одноимённый exe из текущего каталога или загрузок.
	let name = if cfg!(windows) {
		"cosign.exe"
	} else {
		"cosign"
	};
	env::split_paths(&env::var_os("PATH").unwrap_or_default())
		.filter(|p| p.is_absolute())
		.map(|p| p.join(name))
		.find(|p| p.is_file())
		.context("Для проверки подписи нужен Cosign 3 в PATH. Установите Cosign или проверьте релиз и установите его вручную.")
}

const SIGSTORE_ROOT: &str = "tuf-repo-cdn.sigstore.dev/targets/trusted_root.json";

enum Trust<'a> {
	Online(&'a str),
	Local,
}

fn verifier(
	exe: &Path,
	cache: &Path,
	dir: &Path,
	v: &Version,
	trust: Trust<'_>,
) -> Result<Command> {
	let mut cmd = background(exe);
	cmd.arg("verify-blob")
		.arg("--bundle")
		.arg(dir.join(BUNDLE))
		.arg("--certificate-identity")
		.arg(format!(
			"https://github.com/{REPOSITORY}/.github/workflows/build.yml@refs/tags/v{v}"
		))
		.args(["--timeout", "60s"])
		.args([
			"--certificate-oidc-issuer",
			"https://token.actions.githubusercontent.com",
		])
		.env("TUF_ROOT", cache);
	// Только стандартный корень Sigstore из Cosign и проверенные им метаданные TUF.
	for name in [
		"TUF_MIRROR",
		"TUF_ROOT_JSON",
		"SIGSTORE_ROOT_FILE",
		"SIGSTORE_CT_LOG_PUBLIC_KEY_FILE",
		"SIGSTORE_REKOR_PUBLIC_KEY",
		"SIGSTORE_TSA_CERTIFICATE_FILE",
	] {
		cmd.env_remove(name);
	}
	for key in [
		"HTTP_PROXY",
		"HTTPS_PROXY",
		"http_proxy",
		"https_proxy",
		"NO_PROXY",
		"no_proxy",
	] {
		cmd.env_remove(key);
	}
	match trust {
		Trust::Online(proxy) if !proxy.is_empty() => {
			cmd.env("HTTPS_PROXY", proxy).env("NO_PROXY", "");
		}
		Trust::Online(_) => (),
		Trust::Local => {
			// В Cosign 3 одного --offline недостаточно. Корень не берём из скачанного релиза.
			let root = cache.join(SIGSTORE_ROOT);
			ensure!(
				root.symlink_metadata()
					.is_ok_and(|f| f.is_file() && f.len() > 0),
				"Нет проверенного корня Sigstore в кеше Cosign. Повторите загрузку"
			);
			cmd.arg("--trusted-root").arg(root);
		}
	}
	cmd.arg(dir.join(CHECKSUMS));
	Ok(cmd)
}

fn signature(status: std::process::ExitStatus, v: &Version) -> Result<()> {
	ensure!(
		status.success(),
		"Не удалось подтвердить подпись SHA256SUMS для v{v}. Проверьте Cosign 3 и доступ к Sigstore."
	);
	Ok(())
}

pub(super) fn verify_offline(dir: &Path, v: &Version) -> Result<()> {
	let mut cmd = verifier(
		&cosign()?,
		&updates()?.join("sigstore"),
		dir,
		v,
		Trust::Local,
	)?;
	signature(cmd.output()?.status, v)
}

async fn verify(dir: &Path, v: &Version, trust: Trust<'_>) -> Result<()> {
	let cmd = verifier(&cosign()?, &updates()?.join("sigstore"), dir, v, trust)?;
	let output = tokio::process::Command::from(cmd)
		.kill_on_drop(true)
		.output()
		.await?;
	signature(output.status, v)
}

pub(super) fn validate(dir: &Path, asset: &str) -> Result<()> {
	let expected = expected(&fs::read_to_string(dir.join(CHECKSUMS))?, asset)?;
	ensure!(
		checksum(&dir.join(asset))? == expected,
		"Не совпала контрольная сумма {asset}"
	);
	Ok(())
}

pub async fn check(
	options: &crate::controller::Options,
	yaml: &str,
	automatic: bool,
) -> Result<Option<String>> {
	let Some(session) = Session::open(options, yaml, automatic).await? else {
		return Ok(None);
	};
	let source = &session.source;
	let client = &session.client;
	#[cfg(target_os = "macos")]
	let dmg = Some(Format::Dmg.asset()?);
	#[cfg(not(target_os = "macos"))]
	let dmg: Option<String> = None;
	let latest = tokio::time::timeout(
		Duration::from_secs(30),
		source.update(&version(VERSION)?, dmg.as_deref(), |url, limit| {
			metadata(client, url, limit)
		}),
	)
	.await
	.context("Истёк срок проверки обновлений")??;
	Ok(latest.map(|v| v.to_string()))
}

pub struct Prepared {
	_guard: File,
	dir: TempDir,
	format: Format,
	version: Version,
}

impl Prepared {
	// До этого шага отмена задачи может только прервать загрузку и удалить временные файлы.
	pub async fn publish(self) -> Result<bool> {
		tokio::task::spawn_blocking(move || {
			let Prepared {
				_guard,
				dir,
				format,
				version,
			} = self;
			platform::publish(dir, format, &version)
		})
		.await?
	}
}

pub async fn prepare_update(
	desired: &str,
	options: &crate::controller::Options,
	yaml: &str,
) -> Result<Prepared> {
	let v = version(desired)?;
	ensure!(
		v > version(VERSION)?,
		"Обновление должно быть новее текущей версии"
	);
	let format = platform::format()?;
	let asset = format.asset()?;
	let session = Session::open(options, yaml, false)
		.await?
		.context("Нет маршрута обновления")?;
	let url = session.source.release(&v)?;
	let client = &session.client;
	let proxy = &session.proxy;
	let guard = tokio::task::spawn_blocking(operation_lock).await??;
	cosign()?;
	let dir = stage()?;
	for name in [CHECKSUMS, BUNDLE, &asset] {
		if name == asset {
			verify(dir.path(), &v, Trust::Online(proxy)).await?;
			expected(
				&tokio::fs::read_to_string(dir.path().join(CHECKSUMS)).await?,
				&asset,
			)?;
		}
		let mut file = tokio::fs::File::create_new(dir.path().join(name)).await?;
		let limit = if name == asset {
			ASSET_LIMIT
		} else {
			MANIFEST_LIMIT
		};
		fetch(client.get(url.join(name)?).send().await?, &mut file, limit).await?;
		file.sync_all().await?;
	}
	// После скачивания повторно проверяем подпись локально до закрытия приложения.
	verify(dir.path(), &v, Trust::Local).await?;
	tokio::task::spawn_blocking(move || {
		validate(dir.path(), &asset)?;
		Ok(Prepared {
			_guard: guard,
			dir,
			format,
			version: v,
		})
	})
	.await?
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn offline_verification_requires_a_separate_tuf_root() -> Result<()> {
		let home = tempfile::tempdir()?;
		let dir = home.path().join("stage");
		let cache = home.path().join("sigstore");
		let exe = Path::new("cosign");
		let version = version("1.2.3")?;
		let local = || verifier(exe, &cache, &dir, &version, Trust::Local);
		fs::create_dir(&dir)?;
		let root = cache.join(SIGSTORE_ROOT);
		fs::write(dir.join("trusted_root.json"), "untrusted")?;
		assert!(local().is_err());
		fs::create_dir_all(root.parent().unwrap())?;
		fs::write(&root, "")?;
		assert!(local().is_err());
		fs::write(&root, "fixture")?;
		let local = local()?;
		let args = local.get_args().collect::<Vec<_>>();
		assert!(
			args.windows(2)
				.any(|p| p[0] == "--trusted-root" && p[1] == root.as_os_str())
		);
		assert!(
			args.windows(2)
				.any(|p| p[0] == "--bundle" && p[1] == dir.join(BUNDLE).as_os_str())
		);
		assert!(args.windows(2).any(|p|p[0]=="--certificate-identity" && p[1]=="https://github.com/nikoano/retriever/.github/workflows/build.yml@refs/tags/v1.2.3"));
		assert!(args.windows(2).any(|p| p[0] == "--certificate-oidc-issuer"
			&& p[1] == "https://token.actions.githubusercontent.com"));
		let online = verifier(
			exe,
			&cache,
			&dir,
			&version,
			Trust::Online("http://127.0.0.1:3128"),
		)?;
		assert!(
			!online
				.get_args()
				.any(|a| a == "--trusted-root" || a == "--offline")
		);
		assert!(
			online
				.get_envs()
				.any(|(k, v)| k == "TUF_ROOT" && v == Some(cache.as_os_str()))
		);
		Ok(())
	}

	#[test]
	fn mirror_is_https_only_and_pins_release() -> Result<()> {
		let release = version("0.12.3")?;
		for m in [
			"http://localhost",
			"https://name:secret@example.com",
			"https://example.com/?q=test",
			"https://example.com/#fragment",
		] {
			assert!(Source::new(m).is_err());
		}
		for prefix in [
			"https://example.com/down/",
			"https://example.com/down/v0.12.3",
		] {
			let src = Source::new(prefix)?;
			assert_eq!(
				src.release(&release)?.as_str(),
				"https://example.com/down/v0.12.3/"
			);
		}
		assert!(
			Source::new("https://example.com/v0.10.0")?
				.release(&release)
				.is_err()
		);
		for invalid in ["0.1.2-rc", "0.1.2+nightly", "0.1.2/../1", "unknown"] {
			assert!(version(invalid).is_err());
		}
		Ok(())
	}

	#[test]
	fn checksum_is_bound_to_exact_asset() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let asset = "test.AppImage";
		let path = dir.path().join(asset);
		fs::write(&path, "abc")?;
		let hash = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
		let line = format!("{hash}  {asset}\n");
		fs::write(dir.path().join(CHECKSUMS), &line)?;
		validate(dir.path(), asset)?;
		assert!(expected(&line.repeat(2), asset).is_err());
		assert!(expected(&line, "test").is_err());
		fs::write(path, "other")?;
		assert!(validate(dir.path(), asset).is_err());
		Ok(())
	}

	const ARM: &str = "retriever-desktop-macos-arm64.dmg";
	const INTEL: &str = "retriever-desktop-macos-amd64.dmg";

	#[tokio::test]
	async fn macos_selects_highest_compatible_stable_version_across_pages() -> Result<()> {
		use serde_json::json;
		let release = |tag: &str, asset: &str| {
			json!({
				"tag_name": tag, "draft": false, "prerelease": false,
				"assets": [{"name": asset, "size": 1, "state": "uploaded",
					"browser_download_url": "https://example.invalid/ignore"}],
			})
		};
		let mut draft = release("v8.0.0", ARM);
		draft["draft"] = json!(true);
		let mut prerelease = release("v7.0.0", ARM);
		prerelease["prerelease"] = json!(true);
		let mut incomplete = release("v6.0.0", ARM);
		incomplete["assets"][0]["state"] = json!("starter");
		let mut oversized = release("v5.0.0", ARM);
		oversized["assets"][0]["size"] = json!(ASSET_LIMIT + 1);
		let pages = [
			json!([
				draft,
				prerelease,
				incomplete,
				oversized,
				release("v4.0.0", INTEL),
				release("v3.0.0", "linux.deb"),
				release("v2.0.0", "windows.exe")
			]),
			json!([
				release("v1.12.0-rc.1", ARM),
				release("v1.11.0+build", ARM),
				release("1.11.0", ARM),
				release("v1.9.0", ARM)
			]),
			json!([release("v1.10.0", ARM), release("v1.8.0", ARM)]),
		];
		let get = async |url: Url, limit| {
			assert_eq!(limit, RELEASE_PAGE_BYTES);
			assert_eq!(url.host_str(), Some("api.github.com"));
			assert_eq!(url.path(), "/repos/nikoano/retriever/releases");
			let page: usize = url
				.query()
				.unwrap()
				.strip_prefix("per_page=20&page=")
				.unwrap()
				.parse()?;
			Ok((serde_json::to_vec(&pages[page - 1])?, page < pages.len()))
		};
		let source = Source::new("")?;
		let current = version("1.0.0")?;
		for (dmg, newest) in [(ARM, "1.10.0"), (INTEL, "4.0.0")] {
			let newest = version(newest)?;
			assert_eq!(source.update(&newest, Some(dmg), &get).await?, None);
			assert_eq!(
				source.update(&current, Some(dmg), &get).await?,
				Some(newest)
			);
		}
		assert!(
			source
				.update(&current, Some(ARM), async |_, _| Ok((b"[]".to_vec(), true)))
				.await
				.is_err()
		);
		Ok(())
	}

	#[tokio::test]
	async fn macos_checks_mirror_manifest_only_for_the_selected_release() -> Result<()> {
		let current = version("1.0.0")?;
		let get = async |url: Url, limit| {
			assert_eq!(limit, MANIFEST_LIMIT);
			let body = match url.as_str() {
				"https://example.invalid/releases/latest.txt" => "v2.0.0\n".to_owned(),
				"https://example.invalid/releases/v2.0.0/SHA256SUMS" => {
					format!("{}  {ARM}\n", "a".repeat(64))
				}
				_ => panic!("unexpected request: {url}"),
			};
			Ok((body.into_bytes(), false))
		};
		for base in [
			"https://example.invalid/releases",
			"https://example.invalid/releases/v2.0.0",
		] {
			let source = Source::new(base)?;
			assert_eq!(
				source.update(&current, Some(ARM), &get).await?,
				Some(version("2.0.0")?)
			);
			assert_eq!(source.update(&current, Some(INTEL), &get).await?, None);
		}
		Ok(())
	}

	#[tokio::test]
	async fn retriever_mirror_uses_release_assets_and_the_profile_route() -> Result<()> {
		let options = crate::controller::Options::default();
		let yaml = "updates: {mirror: https://mirror.example.org, via: [relay], auth: {username: user, password: secret}}\nupstreams: [{name: relay, type: http, address: '127.0.0.1:1'}]";
		let session = Session::open(&options, yaml, false).await?.unwrap();
		assert!(session.proxy.starts_with("http://update:"));
		let found = session
			.source
			.update(&version("1.0.0")?, None, async |url: Url, _| {
				assert_eq!(
					url.as_str(),
					"https://mirror.example.org/nikoano/retriever/releases/latest/download/latest.txt"
				);
				Ok((b"v1.2.0\n".to_vec(), false))
			})
			.await?
			.unwrap();
		assert_eq!(
			session.source.release(&found)?.as_str(),
			"https://mirror.example.org/nikoano/retriever/releases/download/v1.2.0/"
		);
		assert!(
			Session::open(&options, "updates: {enabled: false}", true)
				.await?
				.is_none()
		);
		assert!(
			Session::open(&options, "updates: {transport: upstreams}", false)
				.await
				.is_err()
		);
		Ok(())
	}

	#[tokio::test]
	async fn other_platforms_keep_latest_and_offline_pins() -> Result<()> {
		let options = crate::controller::Options {
			update_mirror: "https://example.invalid/v0.0.1".into(),
			..Default::default()
		};
		assert_eq!(check(&options, "", false).await?, None);
		let current = version("1.0.0")?;
		let pinned = Source::new("https://example.invalid/v2.0.0")?;
		assert_eq!(
			pinned.update(&current, None, async |_, _| panic!()).await?,
			Some(version("2.0.0")?)
		);
		let latest = Source::new("")?
			.update(&current, None, async |url: Url, limit| {
				assert_eq!(limit, MANIFEST_LIMIT);
				assert_eq!(url.path(), "/repos/nikoano/retriever/releases/latest");
				Ok((br#"{"tag_name":"v3.0.0"}"#.to_vec(), false))
			})
			.await?;
		assert_eq!(latest, Some(version("3.0.0")?));
		Ok(())
	}
}
