use super::*;

fn address(raw: &str) -> Result<Url> {
	let url = Url::parse(raw).context("Нужен URL с протоколом и адресом")?;
	ensure!(
		url.has_host()
			&& url.username().is_empty()
			&& url.password().is_none()
			&& url.path().trim_matches('/').is_empty()
			&& url.query().is_none()
			&& url.fragment().is_none()
			&& !raw.contains(['\n', '\r', '\\', '\'', '"', '`', '$', ';']),
		"Укажите адрес без пароля, пути и параметров"
	);
	Ok(url)
}

pub(super) fn validate_exclusions(text: &str, cidr: bool) -> Result<()> {
	for item in text.split(',').map(|item| item.trim_matches(' ')) {
		if item.contains('/') {
			ensure!(
				cidr,
				"Для этого клиента Desktop не поддерживает исключения в формате CIDR"
			);
			ensure!(
				item.parse::<ipnet::IpNet>().is_ok(),
				"Неверная подсеть CIDR. Пример: 192.168.0.0/16"
			);
		} else {
			ensure!(
				item.chars()
					.all(|c| c.is_ascii_alphanumeric() || ".*-_:[]".contains(c)),
				"Недопустимый символ в исключениях. Адреса разделяются запятыми"
			);
		}
	}
	Ok(())
}

impl Form {
	pub(super) fn mirror_url(&self) -> Result<Option<Url>> {
		if self.mirror.is_empty() {
			ensure!(self.password.is_empty(), "Укажите зеркало для пароля");
			return Ok(None);
		}
		let url = address(&self.mirror)?;
		ensure!(
			matches!(url.scheme(), "http" | "https"),
			"Зеркало должно использовать HTTP или HTTPS"
		);
		let local = matches!(url.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"));
		ensure!(
			self.password.is_empty() || local || url.scheme() == "https",
			"Для передачи пароля зеркала используйте HTTPS"
		);
		ensure!(
			!self
				.password
				.chars()
				.any(|c| c.is_control() || c.is_whitespace()),
			"Для зеркала используйте пароль без пробельных символов"
		);
		Ok(Some(url))
	}
	pub(super) fn proxy_url(&self, tool: Tool) -> Result<Option<Url>> {
		if self.proxy.is_empty() {
			ensure!(
				self.exclude.is_empty()
					&& self.proxy_user.is_empty()
					&& self.proxy_password.is_empty(),
				"Укажите адрес прокси"
			);
			return Ok(None);
		}
		let mut url = address(&self.proxy)?;
		ensure!(
			self.proxy_user.is_empty() == self.proxy_password.is_empty(),
			"Нужны логин и пароль прокси"
		);
		if !self.proxy_user.is_empty() {
			ensure!(
				!self.proxy_user.contains(':')
					&& [&self.proxy_user, &self.proxy_password]
						.iter()
						.all(|v| !v.chars().any(|c| c.is_control() || c.is_whitespace())
							&& !v.contains("${")),
				"Проверьте учётные данные прокси"
			);
			ensure!(
				tool != Tool::Gradle
					|| (self.proxy_user.is_ascii()
						&& self.proxy_password.is_ascii()
						&& url.scheme() == "http"),
				"Для Gradle используйте HTTP-прокси с логином и паролем ASCII"
			);
			url.set_username(&self.proxy_user)
				.map_err(|_| anyhow::anyhow!("Проверьте логин"))?;
			url.set_password(Some(&self.proxy_password))
				.map_err(|_| anyhow::anyhow!("Проверьте пароль"))?;
		}
		let allowed = match tool {
			Tool::Docker | Tool::Git | Tool::Pip => {
				matches!(url.scheme(), "http" | "https" | "socks5" | "socks5h")
			}
			Tool::Gradle => matches!(url.scheme(), "http" | "socks5"),
			Tool::Maven | Tool::Nuget => url.scheme() == "http",
			Tool::Npm | Tool::Pnpm | Tool::Cargo | Tool::Yarn | Tool::Gems => {
				matches!(url.scheme(), "http" | "https")
			}
			_ => false,
		};
		ensure!(
			allowed && url.port_or_known_default().is_some(),
			"Этот клиент требует другой протокол прокси или явный порт"
		);
		validate_exclusions(&self.exclude, tool == Tool::Docker)?;
		Ok(Some(url))
	}

	fn proxies(&self, tool: Tool) -> Result<Vec<Url>> {
		let Some(url) = self.proxy_url(tool)? else {
			return Ok(vec![]);
		};
		if tool != Tool::Docker || !self.docker_mixed {
			return Ok(vec![url]);
		}
		ensure!(
			url.scheme() != "https",
			"Вход mixed принимает HTTP и SOCKS5 без TLS до прокси"
		);
		let authority = &url[url::Position::BeforeUsername..url::Position::AfterHost];
		let port = url.port_or_known_default().unwrap();
		let socks = if url.scheme() == "socks5" {
			"socks5"
		} else {
			"socks5h"
		};
		Ok(vec![
			Url::parse(&format!("http://{authority}:{port}"))?,
			Url::parse(&format!("{socks}://{authority}:{port}"))?,
		])
	}

	fn daemon_key(&self) -> Result<&str> {
		if self.daemon.is_empty() {
			return Ok("default");
		}
		let d = Url::parse(&self.daemon).context("Нужен адрес Docker daemon")?;
		ensure!(
			matches!(d.scheme(), "tcp" | "ssh" | "unix" | "npipe")
				&& d.password().is_none()
				&& d.query().is_none()
				&& d.fragment().is_none(),
			"Проверьте адрес демона"
		);
		Ok(&self.daemon)
	}

	fn main_file(tool: Tool, paths: &Paths) -> Result<FilePlan> {
		FilePlan::new(match tool {
			Tool::Docker | Tool::Composer => paths.config.join("config.json"),
			Tool::Cargo => packages::cargo_path(&paths.config, "config"),
			Tool::Gradle => paths.config.join("gradle.properties"),
			_ => paths.config.clone(),
		})
	}

	pub fn settings(&self, tool: Tool) -> Result<Settings> {
		let paths = tool.detect(self)?;
		let main = Self::main_file(tool, &paths)?;
		let mut files = BTreeMap::new();
		let scope = if tool == Tool::Docker {
			self.daemon_key()?
		} else {
			""
		};
		files.insert(main.path.clone(), main.current(tool, scope)?);
		if tool == Tool::Gradle {
			let script = FilePlan::new(paths.config.join("init.d/retriever.init.gradle"))?;
			if let Some(text) = &script.body {
				files.insert(
					script.path,
					BTreeMap::from([(
						Key::Script.label(),
						Setting {
							current: Some(Key::Script.display_value(text, true)),
							proposed: None,
						},
					)]),
				);
			}
		}
		let mut settings = Settings { files, error: None };
		if self.proxy.is_empty() && self.mirror.is_empty() {
			return Ok(settings);
		}
		match self.plan(tool, &paths, main) {
			Ok(review) => {
				for file in review.files {
					let rows = settings.files.entry(file.path).or_default();
					for change in file.changes {
						rows.insert(
							change.label(),
							Setting {
								current: change.old.as_deref().map(|v| change.masked(v, true)),
								proposed: change.new.as_deref().map(|v| change.masked(v, false)),
							},
						);
					}
				}
			}
			Err(e) => settings.error = Some(e.to_string()),
		}
		Ok(settings)
	}

	pub fn preview(&self, tool: Tool) -> Result<Review> {
		let paths = tool.detect(self)?;
		self.plan(tool, &paths, Self::main_file(tool, &paths)?)
	}

	fn plan(&self, tool: Tool, paths: &Paths, mut main: FilePlan) -> Result<Review> {
		let mirror = self.mirror_url()?;
		let proxies = self.proxies(tool)?;
		ensure!(
			mirror.is_some() || !proxies.is_empty(),
			"Укажите зеркало или прокси"
		);
		ensure!(
			mirror.is_none() || tool.mirror(),
			"У этого клиента нет глобальной настройки зеркала"
		);
		let mut files = vec![];
		if let Some(url) = mirror {
			let host = url.host_str().unwrap();
			ensure!(
				host.chars()
					.all(|c| c.is_ascii_alphanumeric() || ".-_:[]".contains(c)),
				"Проверьте имя зеркала"
			);
			let base = url.as_str().trim_end_matches('/');
			let pass = &self.password;
			let auth = !pass.is_empty();
			match tool {
				Tool::Gradle => {
					let mut script =
						FilePlan::new(paths.config.join("init.d/retriever.init.gradle"))?;
					ensure!(
						script.body.as_deref().is_none_or(|s| s.is_empty()
							|| s.trim_start_matches('\u{feff}')
								.starts_with("// Retriever Desktop\n")
							|| s.starts_with("// Retriever Desktop\r\n")),
						"Файл retriever.init.gradle занят пользовательским скриптом"
					);
					let prop = format!(
						"retrieverMirror.{}.{}.password",
						host.replace([':', '[', ']'], "_"),
						url.port_or_known_default().unwrap()
					);
					if auth {
						ensure!(
							pass.is_ascii(),
							"Для gradle.properties используйте пароль ASCII"
						);
						main.line("", &prop, &pass.replace('\\', "\\\\"), true)?;
					}
					script.set(
						Key::Script,
						gradle_script(base, &prop, auth, url.scheme() == "http"),
						false,
					)?;
					files.push(script);
				}
				Tool::Maven => {
					let id = format!("retriever-{host}-{}", url.port_or_known_default().unwrap());
					let section = "mirrors";
					main.maven_switch(section, &id)?;
					main.xml(section, &id, "mirrorOf", "central")?;
					main.xml(section, &id, "url", &format!("{base}/maven/"))?;
					if auth {
						ensure!(!pass.contains("${"), "Пароль содержит подстановку Maven");
						main.xml("servers", &id, "username", "reader")?;
						main.xml("servers", &id, "password", pass)?;
					}
				}
				Tool::Npm | Tool::Pnpm => {
					main.line("", "registry", &format!("{base}/npm/"), false)?;
					if auth {
						ensure!(!pass.contains("${"), "Пароль содержит подстановку npm");
						let scope = base.split_once("://").unwrap().1;
						main.line("", &format!("//{scope}/npm/:_authToken"), pass, true)?;
					}
				}
				Tool::Pip => main.line(
					"global",
					"index-url",
					&format!("{base}/pypi/simple/"),
					false,
				)?,
				_ => main.package_mirror(tool, &url, pass, &paths.config, &mut files)?,
			}
			if auth && matches!(tool, Tool::Pip | Tool::Go | Tool::Uv) {
				ensure!(
					!pass.contains(['\\', '\'', '"', '#']),
					"Пароль не подходит для netrc"
				);
				let home = env::home_dir().context("HOME")?;
				let path = env::var_os("NETRC").map(PathBuf::from).unwrap_or_else(|| {
					let dot = home.join(".netrc");
					if cfg!(windows) && !dot.exists() {
						home.join("_netrc")
					} else {
						dot
					}
				});
				ensure!(path.is_absolute(), "Проверьте NETRC");
				let mut netrc = FilePlan::new(path)?;
				netrc.set(
					Key::Netrc(host.into()),
					format!("machine {host} login reader password {pass}"),
					true,
				)?;
				files.push(netrc);
			}
		}
		for (index, url) in proxies.into_iter().enumerate() {
			let proxy = url.as_str().trim_end_matches('/');
			let host = url.host_str().unwrap();
			let port = url.port_or_known_default().unwrap().to_string();
			let exceptions = self
				.exclude
				.split(',')
				.map(str::trim)
				.filter(|s| !s.is_empty())
				.collect::<Vec<_>>();
			let bypass = exceptions.join(",");
			let socks = url.scheme().starts_with("socks");
			match tool {
				Tool::Docker => {
					let daemon = self.daemon_key()?;
					let mut set = |k: &str, v: &str| {
						main.set(Key::Docker(daemon.into(), k.into()), v.into(), false)
					};
					if socks {
						set("allProxy", proxy)?;
					} else {
						set("httpProxy", proxy)?;
						set("httpsProxy", proxy)?;
					}
					if index == 0 && !bypass.is_empty() {
						set("noProxy", &bypass)?;
					}
				}
				Tool::Gradle => {
					if socks {
						main.line("", "systemProp.socksProxyHost", host, false)?;
						main.line("", "systemProp.socksProxyPort", &port, false)?;
						if !bypass.is_empty() {
							main.line(
								"",
								"systemProp.socksNonProxyHosts",
								&exceptions.join("|"),
								false,
							)?;
						}
					} else {
						for scheme in ["http", "https"] {
							main.line("", &format!("systemProp.{scheme}.proxyHost"), host, false)?;
							main.line("", &format!("systemProp.{scheme}.proxyPort"), &port, false)?;
							if !self.proxy_user.is_empty() {
								main.line(
									"",
									&format!("systemProp.{scheme}.proxyUser"),
									&self.proxy_user.replace('\\', "\\\\"),
									false,
								)?;
								main.line(
									"",
									&format!("systemProp.{scheme}.proxyPassword"),
									&self.proxy_password.replace('\\', "\\\\"),
									true,
								)?;
							}
						}
						if !bypass.is_empty() {
							main.line(
								"",
								"systemProp.http.nonProxyHosts",
								&exceptions.join("|"),
								false,
							)?;
						}
					}
				}
				Tool::Maven => {
					main.maven_switch("proxies", "retriever")?;
					for (k, v) in [
						("active", "true"),
						("protocol", "http"),
						("host", host),
						("port", &port),
					] {
						main.xml("proxies", "retriever", k, v)?;
					}
					if !self.proxy_user.is_empty() {
						main.xml("proxies", "retriever", "username", &self.proxy_user)?;
						main.xml("proxies", "retriever", "password", &self.proxy_password)?;
					}
					if !bypass.is_empty() {
						main.xml(
							"proxies",
							"retriever",
							"nonProxyHosts",
							&exceptions.join("|"),
						)?;
					}
				}
				Tool::Git => {
					main.line("http", "proxy", proxy, false)?;
					for domain in exceptions {
						for scheme in ["http", "https"] {
							main.line(
								&format!("http \"{scheme}://{domain}\""),
								"proxy",
								"",
								false,
							)?;
						}
					}
				}
				Tool::Pip => {
					ensure!(
						bypass.is_empty(),
						"Для исключений pip используйте переменную NO_PROXY"
					);
					main.line("global", "proxy", proxy, false)?;
				}
				Tool::Npm | Tool::Pnpm => {
					main.line("", "proxy", proxy, false)?;
					main.line("", "https-proxy", proxy, false)?;
					if !bypass.is_empty() {
						main.line("", "noproxy", &bypass, false)?;
					}
				}
				_ => main.package_proxy(tool, &url, &bypass)?,
			}
		}
		ensure!(
			files.iter().all(|f| f.path != main.path),
			"Совпадают пути разных файлов"
		);
		if self.proxy_password.is_empty() {
			for change in &main.changes {
				let key = match &change.key {
					Key::Line(_, k) if k.ends_with(".proxyHost") || k.ends_with(".proxyPort") => {
						let prefix = k.rsplit_once('.').unwrap().0;
						Key::Line(String::new(), format!("{prefix}.proxyPassword"))
					}
					Key::Xml(section, id, k)
						if section == "proxies" && matches!(k.as_str(), "host" | "port") =>
					{
						Key::Xml(section.clone(), id.clone(), "password".into())
					}
					_ => continue,
				};
				ensure!(
					key.edit(main.body.as_deref().unwrap_or_default(), None)?
						.0
						.is_none(),
					"Задан пароль старого прокси. Укажите реквизиты нового прокси или уберите старые в файле клиента"
				);
			}
		}
		files.insert(0, main);
		for group in [
			"mirrors", "proxies", "http", "https", "socks", "nuget", "cargo", "composer",
		] {
			if files
				.iter()
				.flat_map(|f| &f.changes)
				.any(|c| c.key.group() == group && !c.selected)
			{
				for c in files
					.iter_mut()
					.flat_map(|f| &mut f.changes)
					.filter(|c| c.key.group() == group)
				{
					c.selected = false;
				}
			}
		}
		files.retain(|f| !f.changes.is_empty());
		Ok(Review {
			tool,
			form: Some(self.clone()),
			files,
			skipped: 0,
		})
	}
}

impl FilePlan {
	pub(super) fn line(&mut self, section: &str, key: &str, v: &str, secret: bool) -> Result<()> {
		self.set(Key::Line(section.into(), key.into()), v.into(), secret)
	}
	fn xml(&mut self, section: &str, id: &str, key: &str, v: &str) -> Result<()> {
		self.set(
			Key::Xml(section.into(), id.into(), key.into()),
			v.into(),
			key == "password",
		)
	}
}

fn gradle_script(base: &str, prop: &str, auth: bool, http: bool) -> String {
	let mut extra = String::new();
	if http {
		extra.push_str("\n\t\trepo.allowInsecureProtocol = true");
	}
	if auth {
		extra.push_str(&format!("\n\t\trepo.credentials {{\n\t\t\tusername = 'reader'\n\t\t\tpassword = providers.gradleProperty('{prop}').orNull\n\t\t}}"));
	}
	format!(
		r#"// Retriever Desktop
def redirect = {{ repos, providers ->
	repos.withType(org.gradle.api.artifacts.repositories.MavenArtifactRepository).all {{ repo ->
		def origin = repo.url?.toString()?.replaceAll('/+$', '')
		def source = [
			'https://repo.maven.apache.org/maven2': 'maven',
			'https://repo1.maven.org/maven2': 'maven',
			'https://plugins.gradle.org/m2': 'gradle'
		][origin]
		if (!source) return
		repo.url = new URI('{base}/' + source + '/'){extra}
	}}
}}
gradle.beforeSettings {{ settings ->
	redirect(settings.pluginManagement.repositories, settings.providers)
	redirect(settings.dependencyResolutionManagement.repositories, settings.providers)
}}
gradle.settingsEvaluated {{ settings ->
	def plugins = settings.pluginManagement.repositories
	if (plugins.empty) plugins.gradlePluginPortal()
}}
gradle.beforeProject {{ project ->
	redirect(project.repositories, project.providers)
	redirect(project.buildscript.repositories, project.providers)
}}
"#
	)
}

impl Form {
	pub async fn probe(&self, tool: Tool) -> Result<()> {
		let mirror = self.mirror_url()?;
		let proxies = self.proxies(tool)?;
		ensure!(
			mirror.is_some() || !proxies.is_empty(),
			"Укажите адрес для проверки"
		);
		let client = || {
			reqwest::Client::builder()
				.no_proxy()
				.timeout(std::time::Duration::from_secs(12))
				.redirect(reqwest::redirect::Policy::none())
		};
		if let Some(url) = mirror {
			let path = match tool {
				Tool::Pip | Tool::Uv => "pypi/simple/pip/",
				Tool::Cargo => "cargo/config.json",
				Tool::Go => "go/golang.org/x/text/@v/list",
				Tool::Composer => "composer/packages.json",
				Tool::Gems | Tool::Bundler => "gems/specs.4.8.gz",
				Tool::Nuget => "nuget/v3/index.json",
				Tool::Npm | Tool::Pnpm | Tool::Yarn | Tool::Bun => "npm/is-number",
				_ => "maven/junit/junit/4.13.2/junit-4.13.2.pom",
			};
			let mut request = client().build()?.get(url.join(path)?);
			if !self.password.is_empty() {
				request = request.basic_auth("reader", Some(&self.password));
			}
			let mut response = request.send().await.context("Нет связи с зеркалом")?;
			ensure!(
				response.status().is_success(),
				"Зеркало · HTTP {}",
				response.status()
			);
			ensure!(
				response.chunk().await?.is_some(),
				"Зеркало вернуло пустой ответ"
			);
		}
		for url in proxies {
			let proxy = reqwest::Proxy::all(url)
				.map_err(|_| anyhow::anyhow!("Не удалось настроить прокси"))?;
			let mut response = client()
				.proxy(proxy)
				.build()?
				.get("https://repo.maven.apache.org/maven2/junit/junit/4.13.2/junit-4.13.2.pom")
				.send()
				.await
				.context("Ошибка запроса через прокси")?;
			ensure!(
				response.status().is_success(),
				"Прокси · HTTP {}",
				response.status()
			);
			ensure!(
				response.chunk().await?.is_some(),
				"Пустой ответ через прокси"
			);
		}
		Ok(())
	}
}
