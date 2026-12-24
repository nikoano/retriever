use super::*;
use noyalib::path::join_keys;

pub(super) fn cargo_path(dir: &Path, name: &str) -> PathBuf {
	let legacy = dir.join(name);
	if legacy.is_file() {
		legacy
	} else {
		dir.join(format!("{name}.toml"))
	}
}

impl FilePlan {
	fn toml(&mut self, keys: &[&str], v: &str, secret: bool) -> Result<()> {
		self.set(
			Key::Toml(keys.iter().map(|s| s.to_string()).collect()),
			serde_json::to_string(v)?,
			secret,
		)
	}
	fn yaml(&mut self, path: &str, v: impl Serialize, secret: bool) -> Result<()> {
		self.set(
			Key::Yaml(path.to_string()),
			serde_json::to_string(&v)?,
			secret,
		)
	}
	fn json(&mut self, keys: &[&str], v: &str, secret: bool) -> Result<()> {
		self.set(
			Key::Json(keys.iter().map(|s| s.to_string()).collect()),
			v.into(),
			secret,
		)
	}
	fn nuget(&mut self, section: &str, key: &str, v: &str, secret: bool) -> Result<()> {
		self.set(Key::Nuget(section.into(), key.into()), v.into(), secret)
	}
	fn gems(&mut self, url: &str, secret: bool) -> Result<()> {
		let doc = noyalib::cst::parse_document(self.body.as_deref().unwrap_or_default())
			.map_err(|_| anyhow::anyhow!("Проверьте .gemrc"))?;
		let config = doc.as_value();
		if let Some(existing) = config.get(":sources") {
			let sources = existing
				.as_sequence()
				.context("Проверьте список :sources")?;
			if sources.iter().any(|s| s.as_str() == Some(url)) {
				return Ok(());
			}
			let index = sources
				.iter()
				.position(|v| {
					v.as_str().is_some_and(|s| {
						s.trim_end_matches('/') == "https://rubygems.org" || s.ends_with("/gems/")
					})
				})
				.context("В .gemrc задан собственный набор источников без rubygems.org")?;
			self.yaml(&format!(":sources[{index}]"), url, secret)
		} else {
			self.yaml(":sources", [url], secret)
		}
	}
	pub(super) fn package_mirror(
		&mut self,
		tool: Tool,
		url: &Url,
		password: &str,
		dir: &Path,
		files: &mut Vec<FilePlan>,
	) -> Result<()> {
		let base = url.as_str().trim_end_matches('/');
		let authority = base.split_once("://").unwrap().1;
		let auth = !password.is_empty();
		match tool {
			Tool::Yarn => {
				ensure!(!password.contains("${"), "Пароль содержит подстановку Yarn");
				let registry = format!("{base}/npm");
				self.yaml("npmRegistryServer", &registry, false)?;
				if auth {
					let scope = format!("//{authority}/npm");
					self.yaml(
						&join_keys(["npmRegistries", &scope, "npmAuthToken"]),
						password,
						true,
					)?;
					self.yaml(
						&join_keys(["npmRegistries", &scope, "npmAlwaysAuth"]),
						true,
						false,
					)?;
				}
			}
			Tool::Bun => {
				let mut registry = toml_edit::InlineTable::new();
				registry.insert("url", format!("{base}/npm/").into());
				if auth {
					registry.insert("token", password.into());
				}
				registry.fmt();
				self.set(
					Key::Toml(vec!["install".into(), "registry".into()]),
					registry.to_string(),
					auth,
				)?;
			}
			Tool::Uv => {
				if let Some(text) = &self.body {
					let doc = text
						.parse::<toml_edit::DocumentMut>()
						.map_err(|_| anyhow::anyhow!("Проверьте uv.toml"))?;
					ensure!(
						!doc.get("index")
							.and_then(|i| i.as_array_of_tables())
							.is_some_and(|arr| arr
								.iter()
								.any(|t| t.get("default").and_then(|v| v.as_bool()) == Some(true))),
						"В uv.toml уже задан основной индекс через [[index]]"
					);
				}
				self.toml(&["index-url"], &format!("{base}/pypi/simple/"), false)?;
			}
			Tool::Cargo => {
				let index = format!("sparse+{base}/cargo/");
				self.toml(&["source", "crates-io", "replace-with"], "retriever", false)?;
				self.toml(&["source", "retriever", "registry"], &index, false)?;
				self.toml(&["registries", "retriever", "index"], &index, false)?;
				self.toml(
					&["registries", "retriever", "credential-provider"],
					"cargo:token",
					false,
				)?;
				let mut credentials = FilePlan::new(cargo_path(dir, "credentials"))?;
				if auth {
					credentials.toml(&["registries", "retriever", "token"], password, true)?;
					files.push(credentials);
				} else if self
					.changes
					.iter()
					.any(|c| c.label() == "registries.retriever.index")
				{
					let key = Key::Toml(vec![
						"registries".into(),
						"retriever".into(),
						"token".into(),
					]);
					ensure!(
						key.edit(credentials.body.as_deref().unwrap_or_default(), None)?
							.0
							.is_none(),
						"В credentials.toml есть токен старого реестра. Задайте пароль нового зеркала"
					);
				}
			}
			Tool::Go => {
				self.line("", "GOPROXY", &format!("{base}/go/"), false)?;
			}
			Tool::Nuget => {
				ensure!(url.scheme() == "https", "Для NuGet нужен HTTPS");
				let id = format!(
					"Retriever_{}",
					authority
						.chars()
						.map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
						.collect::<String>()
				);
				let index = format!("{base}/nuget/v3/index.json");
				let standard = Key::Nuget("packageSources".into(), "nuget.org".into())
					.edit(self.body.as_deref().unwrap_or_default(), None)?
					.0;
				if standard
					.as_deref()
					.is_none_or(|s| s == "https://api.nuget.org/v3/index.json")
				{
					self.nuget("disabledPackageSources", "nuget.org", "true", false)?;
				}
				self.nuget("packageSources", &id, &index, false)?;
				if auth {
					let section = format!("packageSourceCredentials/{id}");
					self.nuget(&section, "Username", "reader", false)?;
					self.nuget(&section, "ClearTextPassword", password, true)?;
				}
			}
			Tool::Composer => {
				self.json(
					&["repositories", "packagist.org", "type"],
					"composer",
					false,
				)?;
				self.json(
					&["repositories", "packagist.org", "url"],
					&format!("{base}/composer/"),
					false,
				)?;
				if auth {
					let mut creds = FilePlan::new(dir.join("auth.json"))?;
					creds.json(&["http-basic", authority, "username"], "reader", false)?;
					creds.json(&["http-basic", authority, "password"], password, true)?;
					files.push(creds);
				}
			}
			Tool::Bundler | Tool::Gems => {
				let mut endpoint = url.join("gems/")?;
				if auth {
					endpoint.set_username("reader").unwrap();
					endpoint.set_password(Some(password)).unwrap();
				}
				if tool == Tool::Gems {
					self.gems(endpoint.as_str(), auth)?;
				} else {
					self.yaml(
						"BUNDLE_MIRROR__HTTPS://RUBYGEMS__ORG/",
						endpoint.as_str(),
						auth,
					)?;
				}
			}
			_ => anyhow::bail!("Проверьте выбор клиента"),
		}
		Ok(())
	}

	pub(super) fn package_proxy(&mut self, tool: Tool, url: &Url, bypass: &str) -> Result<()> {
		let proxy = url.as_str().trim_end_matches('/');
		let auth = url.password().is_some();
		match tool {
			Tool::Yarn => {
				self.yaml("httpProxy", proxy, auth)?;
				self.yaml("httpsProxy", proxy, auth)?;
			}
			Tool::Nuget => {
				self.nuget("config", "http_proxy", proxy, auth)?;
				if !bypass.is_empty() {
					self.nuget("config", "no_proxy", bypass, false)?;
				}
			}
			Tool::Cargo => self.toml(&["http", "proxy"], proxy, auth)?,
			Tool::Gems => self.yaml(":http_proxy", proxy, auth)?,
			_ => anyhow::bail!("Для этого клиента настройте прокси через окружение"),
		}
		Ok(())
	}
}
