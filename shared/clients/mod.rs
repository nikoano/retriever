mod formats;
pub mod hub;
mod packages;
mod recipes;
pub mod templates;
#[cfg(test)]
mod tests;

use anyhow::{Context, Result, ensure};
use formats::Key;
use retriever_core::{language::t, tr};
use serde::{Deserialize, Serialize};
use std::{
	collections::BTreeMap,
	env, fs,
	io::{Read, Write},
	path::{Path, PathBuf},
};
use url::Url;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Tool {
	Docker,
	Gradle,
	Maven,
	Pip,
	Npm,
	Git,
	Pnpm,
	Yarn,
	Bun,
	Uv,
	Cargo,
	Go,
	Nuget,
	Composer,
	Gems,
	Bundler,
}

pub const TOOLS: [Tool; 16] = [
	Tool::Docker,
	Tool::Gradle,
	Tool::Maven,
	Tool::Pip,
	Tool::Npm,
	Tool::Git,
	Tool::Pnpm,
	Tool::Yarn,
	Tool::Bun,
	Tool::Uv,
	Tool::Cargo,
	Tool::Go,
	Tool::Nuget,
	Tool::Composer,
	Tool::Gems,
	Tool::Bundler,
];

#[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Form {
	pub executable: String,
	pub config: String,
	pub mirror: String,
	pub password: String,
	pub proxy: String,
	pub proxy_user: String,
	pub proxy_password: String,
	pub exclude: String,
	pub daemon: String,
	pub docker_mixed: bool,
}

pub struct Paths {
	pub binary: Option<PathBuf>,
	pub config: PathBuf,
	pub origin: &'static str,
}

impl Tool {
	pub fn name(self) -> &'static str {
		match self {
			Self::Docker => "Docker CLI",
			Self::Gradle => "Gradle",
			Self::Maven => "Maven",
			Self::Pip => "pip",
			Self::Npm => "npm",
			Self::Git => "Git",
			Self::Pnpm => "pnpm",
			Self::Yarn => "Yarn 2+",
			Self::Bun => "Bun",
			Self::Uv => "uv",
			Self::Cargo => "Cargo",
			Self::Go => "Go",
			Self::Nuget => "NuGet",
			Self::Composer => "Composer",
			Self::Gems => "RubyGems",
			Self::Bundler => "Bundler",
		}
	}
	pub fn mirror(self) -> bool {
		!matches!(self, Self::Docker | Self::Git)
	}
	pub fn proxy(self) -> bool {
		!matches!(
			self,
			Self::Uv | Self::Go | Self::Composer | Self::Bundler | Self::Bun
		)
	}
	pub fn exceptions(self) -> bool {
		matches!(
			self,
			Self::Docker
				| Self::Gradle
				| Self::Maven
				| Self::Git
				| Self::Npm
				| Self::Pnpm
				| Self::Nuget
		)
	}
	pub fn env(self) -> &'static str {
		match self {
			Self::Docker => "DOCKER_CONFIG",
			Self::Gradle => "GRADLE_USER_HOME",
			Self::Maven => "mvn -s",
			Self::Pip => "PIP_CONFIG_FILE",
			Self::Npm => "NPM_CONFIG_USERCONFIG",
			Self::Git => "GIT_CONFIG_GLOBAL",
			Self::Pnpm => "NPM_CONFIG_USERCONFIG",
			Self::Yarn => "",
			Self::Bun => "",
			Self::Uv => "UV_CONFIG_FILE",
			Self::Cargo => "CARGO_HOME",
			Self::Go => "GOENV",
			Self::Nuget => "",
			Self::Composer => "COMPOSER_HOME",
			Self::Gems => "",
			Self::Bundler => "BUNDLE_USER_CONFIG",
		}
	}
	pub fn directory(self) -> bool {
		matches!(
			self,
			Self::Gradle | Self::Docker | Self::Cargo | Self::Composer
		)
	}
	pub fn detect(self, form: &Form) -> Result<Paths> {
		let commands: &[&str] = match self {
			Self::Docker => &["docker"],
			Self::Gradle => &["gradle"],
			Self::Maven => &["mvn"],
			Self::Pip => &["pip", "pip3"],
			Self::Npm => &["npm"],
			Self::Git => &["git"],
			Self::Pnpm => &["pnpm"],
			Self::Yarn => &["yarn"],
			Self::Bun => &["bun"],
			Self::Uv => &["uv"],
			Self::Cargo => &["cargo"],
			Self::Go => &["go"],
			Self::Nuget => &["dotnet", "nuget"],
			Self::Composer => &["composer"],
			Self::Gems => &["gem"],
			Self::Bundler => &["bundle"],
		};
		let binary = if form.executable.is_empty() {
			commands.iter().find_map(|name| which::which(name).ok())
		} else {
			let path = PathBuf::from(&form.executable);
			ensure!(
				path.is_absolute(),
				t(
					"Нужен абсолютный путь к программе",
					"Absolute executable path required",
					"需要可执行文件的绝对路径"
				)
			);
			path.is_file().then_some(path)
		};
		let home = env::home_dir().context(t(
			"Нет домашнего каталога",
			"Home directory not found",
			"找不到主目录",
		))?;
		let environment = |key: &str| {
			env::var_os(key)
				.filter(|v| !v.is_empty())
				.map(PathBuf::from)
		};
		let xdg = || {
			environment("XDG_CONFIG_HOME")
				.filter(|p| p.is_absolute())
				.unwrap_or_else(|| home.join(".config"))
		};
		let (config, origin) = if !form.config.is_empty() {
			(PathBuf::from(&form.config), "")
		} else if self != Self::Maven
			&& !self.env().is_empty()
			&& let Some(path) = environment(self.env()).or_else(|| {
				if matches!(self, Self::Npm | Self::Pnpm) {
					environment("npm_config_userconfig")
				} else {
					None
				}
			}) {
			(path, self.env())
		} else {
			let path = match self {
				Self::Docker => home.join(".docker"),
				Self::Gradle => home.join(".gradle"),
				Self::Maven => home.join(".m2/settings.xml"),
				Self::Npm | Self::Pnpm => home.join(".npmrc"),
				Self::Yarn => home.join(".yarnrc.yml"),
				Self::Bun => environment("XDG_CONFIG_HOME")
					.unwrap_or_else(|| home.clone())
					.join(".bunfig.toml"),
				Self::Cargo => home.join(".cargo"),
				Self::Uv if cfg!(windows) => environment("APPDATA")
					.context("APPDATA")?
					.join("uv/uv.toml"),
				Self::Uv => xdg().join("uv/uv.toml"),
				Self::Go if cfg!(windows) => {
					environment("APPDATA").context("APPDATA")?.join("go/env")
				}
				Self::Go if cfg!(target_os = "macos") => {
					home.join("Library/Application Support/go/env")
				}
				Self::Go => xdg().join("go/env"),
				Self::Nuget if cfg!(windows) => environment("APPDATA")
					.context("APPDATA")?
					.join("NuGet/NuGet.Config"),
				Self::Nuget => home.join(".nuget/NuGet/NuGet.Config"),
				Self::Composer if cfg!(windows) => {
					environment("APPDATA").context("APPDATA")?.join("Composer")
				}
				Self::Composer if cfg!(target_os = "macos") || home.join(".composer").exists() => {
					home.join(".composer")
				}
				Self::Composer => xdg().join("composer"),
				Self::Gems => home.join(".gemrc"),
				Self::Bundler => environment("BUNDLE_USER_HOME")
					.unwrap_or_else(|| home.join(".bundle"))
					.join("config"),
				Self::Git => {
					let git = home.join(".gitconfig");
					let alt = xdg().join("git/config");
					if !git.exists() && alt.is_file() {
						alt
					} else {
						git
					}
				}
				Self::Pip if cfg!(windows) => environment("APPDATA")
					.context("APPDATA")?
					.join("pip/pip.ini"),
				Self::Pip
					if cfg!(target_os = "macos")
						&& home.join("Library/Application Support/pip").is_dir() =>
				{
					home.join("Library/Application Support/pip/pip.conf")
				}
				Self::Pip => xdg().join("pip/pip.conf"),
			};
			(path, "~")
		};
		ensure!(
			self != Self::Go || config != Path::new("off"),
			t(
				"GOENV=off отключает чтение конфигурации Go",
				"GOENV=off disables Go configuration loading",
				"GOENV=off 禁止读取 Go 配置"
			)
		);
		ensure!(
			config.is_absolute(),
			t(
				"Путь к конфигурации должен быть абсолютным",
				"Configuration path must be absolute",
				"配置路径必须是绝对路径"
			)
		);
		Ok(Paths {
			binary,
			config,
			origin,
		})
	}
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Saved {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub hub: Option<hub::Snapshot>,
	pub forms: BTreeMap<Tool, Form>,
	pub backups: BTreeMap<Tool, Backup>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Backup(Vec<Snapshot>);

#[derive(Clone, Serialize, Deserialize)]
struct Snapshot {
	path: PathBuf,
	before: Option<String>,
	after: Option<String>,
	keys: Vec<Key>,
}

fn read(path: &Path) -> Result<Option<String>> {
	let meta = match fs::symlink_metadata(path) {
		Ok(m) => m,
		Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
		Err(e) => return Err(e.into()),
	};
	ensure!(
		meta.is_file() && !meta.is_symlink() && !meta.permissions().readonly(),
		t(
			"Нужен обычный файл с правом записи, без ссылок",
			"Expected a writable regular file without links",
			"需要无链接的可写普通文件"
		)
	);
	#[cfg(unix)]
	{
		use std::os::unix::fs::MetadataExt;
		ensure!(
			meta.nlink() == 1,
			t(
				"Файл имеет несколько жёстких ссылок",
				"File has multiple hard links",
				"文件有多个硬链接"
			)
		);
	}
	const LIMIT: u64 = 2 * 1024 * 1024;
	let mut body = String::new();
	fs::File::open(path)?
		.take(LIMIT + 1)
		.read_to_string(&mut body)
		.context(t(
			"Нужен текстовый файл UTF-8",
			"Expected a UTF-8 text file",
			"需要 UTF-8 文本文件",
		))?;
	ensure!(
		body.len() <= LIMIT as usize && !body.contains('\0'),
		t(
			"Некорректный конфиг или размер больше 2 МиБ",
			"Invalid configuration or file larger than 2 MiB",
			"配置无效或文件超过 2 MiB"
		)
	);
	Ok(Some(body))
}

impl Snapshot {
	fn check(&self) -> Result<()> {
		ensure!(
			read(&self.path)? == self.before,
			t(
				"Файл изменился после просмотра. Откройте сравнение заново",
				"File changed after preview. Reopen the comparison",
				"文件在预览后已更改。请重新打开对比"
			)
		);
		Ok(())
	}
	fn write(&self) -> Result<()> {
		self.check()?;
		let Some(content) = &self.after else {
			fs::remove_file(&self.path)?;
			return Ok(());
		};
		let parent =
			self.path
				.parent()
				.context(t("Некорректный путь", "Invalid path", "路径无效"))?;
		fs::create_dir_all(parent)?;
		let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
		tmp.write_all(content.as_bytes())?;
		tmp.as_file().sync_all()?;
		self.check()?;
		if self.before.is_none() {
			tmp.persist_noclobber(&self.path)?;
		} else {
			tmp.persist(&self.path)?;
		}
		Ok(())
	}
}

pub struct Approved {
	pub tool: Tool,
	pub form: Option<Form>,
	pub backup: Backup,
}

impl Approved {
	pub fn check(&self) -> Result<()> {
		for file in &self.backup.0 {
			file.check()?;
		}
		Ok(())
	}
	pub fn write(&self) -> Result<()> {
		for (i, file) in self.backup.0.iter().enumerate() {
			if let Err(error) = file.write() {
				for written in self.backup.0[..i].iter().rev() {
					let mut rollback = written.clone();
					std::mem::swap(&mut rollback.before, &mut rollback.after);
					rollback.write().context(t(
						"Неполный откат. Проверьте резервную копию",
						"Rollback incomplete. Check the backup",
						"回滚未完成。请检查备份",
					))?;
				}
				return Err(error);
			}
		}
		Ok(())
	}
}

#[derive(PartialEq)]
pub struct Change {
	key: Key,
	old: Option<String>,
	new: Option<String>,
	pub selected: bool,
	pub secret: bool,
}

impl Change {
	pub fn label(&self) -> String {
		self.key.label()
	}
	pub fn conflict(&self) -> bool {
		self.old.is_some()
	}
	fn masked(&self, text: &str, old: bool) -> String {
		if self.secret {
			let address = match &self.key {
				Key::Toml(keys) => {
					matches!(keys.join(".").as_str(), "http.proxy" | "install.registry")
				}
				Key::Yaml(path) => {
					matches!(
						path.as_str(),
						"httpProxy"
							| "httpsProxy"
							| ":http_proxy"
							| "BUNDLE_MIRROR__HTTPS://RUBYGEMS__ORG/"
					) || path.starts_with(":sources")
				}
				Key::Nuget(section, key) => section == "config" && key == "http_proxy",
				_ => false,
			};
			if !address {
				return "••••••".into();
			}
		}
		self.key.display_value(text, old)
	}
	pub fn diff(&self, undo: bool) -> String {
		let mut lines = Vec::new();
		if let Some(v) = &self.old {
			lines.push(format!("− {}", self.masked(v, true)))
		}
		if let Some(v) = &self.new {
			let proposed = if matches!(self.key, Key::Script) && !undo {
				v.clone()
			} else {
				self.masked(v, undo)
			};
			lines.push(format!("+ {proposed}"))
		}
		lines.join("\n")
	}
}

pub struct Setting {
	pub current: Option<String>,
	pub proposed: Option<String>,
}

pub struct Settings {
	pub files: BTreeMap<PathBuf, BTreeMap<String, Setting>>,
	pub error: Option<String>,
}

impl Key {
	fn display_value(&self, text: &str, old: bool) -> String {
		match self {
			Key::Script => text
				.lines()
				.find_map(|line| {
					let value = line
						.trim()
						.strip_prefix("repo.url = new URI('")?
						.split_once('\'')?
						.0;
					Some(Self::safe_text(value, old))
				})
				.unwrap_or_else(|| "…".into()),
			Key::Toml(_) => text
				.parse::<toml_edit::Value>()
				.ok()
				.and_then(|value| {
					let s = value
						.as_str()
						.or_else(|| value.as_inline_table()?.get("url")?.as_str())?;
					Some(Self::safe_text(s, old))
				})
				.unwrap_or_else(|| "••••••".into()),
			Key::Yaml(_) => match serde_json::from_str::<serde_json::Value>(text) {
				Ok(serde_json::Value::String(value)) => Self::safe_text(&value, old),
				Ok(serde_json::Value::Array(items)) => items
					.iter()
					.filter_map(|v| v.as_str())
					.map(|s| Self::safe_text(s, old))
					.collect::<Vec<_>>()
					.join(", "),
				Ok(serde_json::Value::Bool(value)) => value.to_string(),
				_ => "••••••".into(),
			},
			Key::Docker(_, name)
				if name == "noProxy" && recipes::validate_exclusions(text, true).is_ok() =>
			{
				text.into()
			}
			_ => Self::safe_text(text, old),
		}
	}

	fn safe_text(text: &str, old: bool) -> String {
		if !old && !text.contains('@') {
			return text.to_string();
		}
		if let Ok(mut url) = Url::parse(text)
			&& url.has_host()
		{
			let auth = url.password().is_some() || !url.username().is_empty();
			let _ = url.set_username("");
			let _ = url.set_password(None);
			url.set_query(None);
			url.set_fragment(None);
			url.set_path("");
			if auth {
				return format!("{} · ••••••", url);
			}
			return url.to_string();
		}
		if text
			.chars()
			.all(|c| c.is_ascii_alphanumeric() || ".,|*:-_[]".contains(c))
		{
			text.to_string()
		} else {
			"••••••".into()
		}
	}
}

#[derive(PartialEq)]
pub struct FilePlan {
	pub path: PathBuf,
	body: Option<String>,
	pub changes: Vec<Change>,
	original: Option<Option<String>>,
}

impl FilePlan {
	fn new(path: PathBuf) -> Result<Self> {
		let body = read(&path).with_context(|| {
			tr!(
				"Не удалось прочитать {}",
				"Could not read {}",
				"无法读取 {}",
				path.display()
			)
		})?;
		Ok(Self {
			path,
			body,
			changes: vec![],
			original: None,
		})
	}
	fn set(&mut self, key: Key, new: String, secret: bool) -> Result<()> {
		let text = self.body.as_deref().unwrap_or_default();
		let (old, updated) = key.edit(text, Some(&new))?;
		if updated != text && old.as_ref() != Some(&new) {
			self.changes.push(Change {
				selected: old.is_none(),
				key,
				old,
				new: Some(new),
				secret,
			})
		}
		Ok(())
	}
	pub fn removes_file(&self) -> bool {
		self.original == Some(None) && self.changes.iter().all(|c| c.selected)
	}
	fn snapshot(&self) -> Result<Option<Snapshot>> {
		let mut keys = vec![];
		let mut text = self.body.clone().unwrap_or_default();
		for change in self.changes.iter().filter(|c| c.selected) {
			let (current, next) = change.key.edit(&text, change.new.as_deref())?;
			ensure!(
				current == change.old,
				t(
					"Зависимые правки. Снова откройте сравнение",
					"Dependent changes. Reopen the comparison",
					"更改存在依赖关系。请重新打开对比"
				)
			);
			text = next;
			keys.push(change.key.clone());
		}
		if keys.is_empty() {
			return Ok(None);
		}
		ensure!(
			text.len() <= 2 * 1024 * 1024,
			t(
				"Изменённый файл больше 2 МиБ",
				"Modified file exceeds 2 MiB",
				"更改后的文件超过 2 MiB"
			)
		);
		let after = if keys.len() == self.changes.len() {
			self.original.clone().unwrap_or(Some(text))
		} else {
			Some(text)
		};
		Ok(Some(Snapshot {
			path: self.path.clone(),
			before: self.body.clone(),
			after,
			keys,
		}))
	}
}

pub struct Review {
	pub tool: Tool,
	pub form: Option<Form>,
	pub files: Vec<FilePlan>,
	pub skipped: usize,
}

impl Review {
	pub fn count(&self) -> usize {
		self.files
			.iter()
			.flat_map(|f| &f.changes)
			.filter(|c| c.selected)
			.count()
	}
	pub fn approve(&self) -> Result<Approved> {
		let changes = || self.files.iter().flat_map(|f| &f.changes);
		for change in changes().filter(|c| c.selected) {
			let group = change.key.group();
			ensure!(
				group.is_empty() || !changes().any(|c| !c.selected && c.key.group() == group),
				tr!(
					"Выберите все связанные поля {group} либо пропустите их вместе",
					"Select all related fields in {group} or skip them together",
					"请同时选择或跳过 {group} 的所有关联字段"
				)
			);
		}
		let files = self
			.files
			.iter()
			.filter_map(|file| file.snapshot().transpose())
			.collect::<Result<Vec<_>>>()?;
		ensure!(
			!files.is_empty(),
			t("Не выбраны изменения", "No changes selected", "未选择更改")
		);
		Ok(Approved {
			tool: self.tool,
			form: self.form.clone(),
			backup: Backup(files),
		})
	}
	pub fn undo(tool: Tool, backup: &Backup) -> Result<Self> {
		let mut review = Self {
			tool,
			form: None,
			files: vec![],
			skipped: 0,
		};
		let mut blocked = Vec::new();
		for saved in &backup.0 {
			let mut file = FilePlan::new(saved.path.clone())?;
			let value = |key: &Key, text: &Option<String>| -> Result<Option<String>> {
				Ok(key.edit(text.as_deref().unwrap_or_default(), None)?.0)
			};
			if file.body == saved.after {
				file.original = Some(saved.before.clone());
			}
			for key in &saved.keys {
				let old = value(key, &file.body)?;
				if old != value(key, &saved.after)? {
					if !key.group().is_empty() {
						blocked.push(key.group());
					}
					review.skipped += 1;
					continue;
				}
				let new = value(key, &saved.before)?;
				if old != new {
					file.changes.push(Change {
						key: key.clone(),
						old,
						new,
						selected: true,
						secret: key.sensitive(),
					});
				}
			}
			review.files.push(file);
		}
		// В Cargo адрес и токен могут лежать в разных файлах.
		for file in &mut review.files {
			let before = file.changes.len();
			file.changes.retain(|c| !blocked.contains(&c.key.group()));
			if before != file.changes.len() {
				file.original = None;
				review.skipped += before - file.changes.len();
			}
		}
		review.files.retain(|f| !f.changes.is_empty());
		Ok(review)
	}
}

impl Key {
	fn group(&self) -> &str {
		match self {
			Self::Toml(keys)
				if keys
					.first()
					.is_some_and(|k| k == "source" || k == "registries") =>
			{
				"cargo"
			}
			Self::Json(..) => "composer",
			Self::Nuget(section, _) if section != "config" => "nuget",
			Self::Xml(section, _, _) if section == "proxies" => "proxies",
			Self::Xml(..) => "mirrors",
			Self::Line(_, k) if k.starts_with("systemProp.http.proxy") => "http",
			Self::Line(_, k) if k.starts_with("systemProp.https.proxy") => "https",
			Self::Line(_, k) if k.starts_with("systemProp.socksProxy") => "socks",
			_ => "",
		}
	}
	fn sensitive(&self) -> bool {
		let name = self.label().to_lowercase();
		matches!(self, Self::Netrc(_) | Self::Yaml(..) | Self::Toml(..))
			|| name.contains("password")
			|| name.contains("token")
	}
}
