use super::*;
use crate::clients::hub::{self, Connection, Snapshot};
use retriever_core::{
	catalog::{Kind, Service},
	engine,
};
use std::net::SocketAddr;

pub(super) struct Sources<'a> {
	pub config: &'a Path,
	pub connection: Connection,
	pub current: Option<Snapshot>,
	pub previous: Option<Snapshot>,
}

impl Sources<'_> {
	pub fn hub(&mut self, ui: &mut Ui, store: &mut Store) -> Result<()> {
		let mut index = 0;
		loop {
			let connection = &mut self.connection;
			let rows = [
				tr!(
					"Адрес HTTPS     {}",
					"HTTPS URL       {}",
					"HTTPS 地址      {}",
					connection.url
				),
				tr!(
					"Токен чтения    {}",
					"Read token      {}",
					"读取令牌        {}",
					connection.token
				),
				tr!(
					"Свой CA · PEM   {}",
					"Custom CA · PEM {}",
					"自定义 CA · PEM {}",
					connection.ca_file
				),
				t("Обновить список", "Refresh list", "刷新列表").into(),
				t("Сервисы и изменения", "Services and changes", "服务和更改").into(),
				t("Запомнить подключение", "Remember connection", "记住连接").into(),
				t("Забыть Hub", "Forget Hub", "忘记 Hub").into(),
			];
			let Some(i) = ui.menu(
				t(
					"Каталог Hub · без регистрации Agent",
					"Hub catalog · no agent registration",
					"Hub 目录 · 无需注册 Agent",
				),
				&rows,
				index,
			)?
			else {
				return Ok(());
			};
			index = i;
			match i {
				0..=2 => {
					let (label, field) = match i {
						0 => (
							t(
								"Адрес Hub · https://hub.example.org:9200",
								"Hub URL · https://hub.example.org:9200",
								"Hub 地址 · https://hub.example.org:9200",
							),
							&mut connection.url,
						),
						1 => (
							t(
								"Токен чтения каталога",
								"Catalog read token",
								"目录读取令牌",
							),
							&mut connection.token,
						),
						_ => (
							t(
								"Свой CA · абсолютный путь к PEM или пустая строка",
								"Custom CA · absolute PEM path or blank",
								"自定义 CA · PEM 文件绝对路径，可留空",
							),
							&mut connection.ca_file,
						),
					};
					let entered = if i == 2 {
						ui.path(label, field, false)?
					} else {
						ui.input(label, field, false)?
					};
					if let Some(new) = entered
						&& new != *field
					{
						if i == 0 && !new.is_empty() && !valid_url(&new) {
							ui.show(
								"Hub",
								t(
									"Нужен адрес без пути, учётных данных и параметров",
									"Enter an address without a path, credentials or parameters",
									"请输入不含路径、凭据和参数的地址",
								),
							)?;
							continue;
						}
						*field = new;
						if i == 0 {
							connection.token.clear();
						}
						self.current = None;
						index += 1;
					}
				}
				3 | 4 => {
					if i == 3 {
						ui.status(t(
							"Загрузка каталога Hub…",
							"Loading Hub catalog…",
							"正在加载 Hub 目录…",
						))?;
						if let Some(last) = self.current.take() {
							self.previous = Some(last);
						}
						match ui.block_on(connection.fetch()) {
							Ok(snapshot) => self.current = Some(snapshot),
							Err(e) => {
								ui.error(e)?;
								continue;
							}
						}
					}
					if let Some(now) = &self.current {
						ui.show(
							t("Каталог Hub", "Hub catalog", "Hub 目录"),
							&catalog(now, self.previous.as_ref()),
						)?;
					} else {
						ui.show(
							"Hub",
							t(
								"Сначала нужно обновить список",
								"Refresh the list first",
								"请先刷新列表",
							),
						)?;
					}
				}
				5 => {
					let Some(snapshot) = &self.current else {
						ui.show(
							"Hub",
							t(
								"Сначала нужно обновить список",
								"Refresh the list first",
								"请先刷新列表",
							),
						)?;
						continue;
					};
					if ui.confirm(
						t("Запомнить Hub?", "Remember Hub?", "记住 Hub？"),
						t(
							"Адрес, токен, путь к CA и список для сравнения сохранятся в environment.json без шифрования.",
							"The address, token, CA path and comparison list will be saved in environment.json without encryption.",
							"地址、令牌、CA 路径和对比列表将以明文保存到 environment.json。",
						),
					)? {
						let mut next = store.saved.clone();
						next.hub = Some(snapshot.clone());
						store.save(next)?;
					}
				}
				_ => {
					if ui.confirm(
						t("Забыть Hub?", "Forget Hub?", "忘记 Hub？"),
						t(
							"Подключение и список удалятся. Файлы инструментов сохранятся.",
							"The connection and list will be removed. Tool files will remain unchanged.",
							"将删除连接和列表。工具文件保持不变。",
						),
					)? {
						if store.saved.hub.is_some() {
							let mut next = store.saved.clone();
							next.hub = None;
							store.save(next)?;
						}
						*self = Sources {
							config: self.config,
							connection: Connection::default(),
							current: None,
							previous: None,
						};
					}
				}
			}
		}
	}

	pub fn address(
		&self,
		ui: &mut Ui,
		scope: Scope<'_>,
		mirror: bool,
		value: &str,
	) -> Result<Option<String>> {
		let title = if mirror {
			t("Зеркало", "Mirror", "镜像")
		} else {
			t("Прокси", "Proxy", "代理")
		};
		let mut rows = vec![
			t(
				"Ввести адрес вручную",
				"Enter address manually",
				"手动输入地址",
			)
			.to_owned(),
			tr!(
				"Локальные входы · {}",
				"Local listeners · {}",
				"本地入口 · {}",
				self.config.display()
			),
		];
		let urls = self
			.current
			.as_ref()
			.map(|snapshot| compatible(&snapshot.catalog.services, scope, mirror))
			.unwrap_or_default();
		rows.extend(
			urls.iter()
				.map(|(name, url)| format!("Hub · {name} · {url}")),
		);
		match ui.menu(title, &rows, 0)? {
			Some(0) => {
				let new = ui.input(
					t(
						"Адрес без пути и пароля · пустое поле пропускает настройку",
						"Address without a path or password · leave blank to skip",
						"地址不含路径或密码 · 留空跳过",
					),
					value,
					false,
				)?;
				if let Some(url) = &new {
					ensure!(
						url.is_empty() || valid_url(url),
						t(
							"Нужен адрес без пути, учётных данных и параметров",
							"Enter an address without a path, credentials or parameters",
							"请输入不含路径、凭据和参数的地址"
						)
					);
				}
				Ok(new)
			}
			Some(1) => {
				let services = local(self.config)?;
				let choices = compatible(&services, scope, mirror);
				ensure!(
					!choices.is_empty(),
					t(
						"В конфигурации нет подходящих входов",
						"No suitable listeners in the configuration",
						"配置中没有合适的入口"
					)
				);
				let items = choices
					.iter()
					.map(|(name, url)| format!("{name} · {url}"))
					.collect::<Vec<_>>();
				Ok(ui.menu(title, &items, 0)?.map(|i| choices[i].1.clone()))
			}
			Some(i) => Ok(Some(urls[i - 2].1.clone())),
			None => Ok(None),
		}
	}
}

fn valid_url(raw: &str) -> bool {
	url::Url::parse(raw).is_ok_and(|url| {
		url.has_host()
			&& url.username().is_empty()
			&& url.password().is_none()
			&& url.query().is_none()
			&& url.fragment().is_none()
			&& url.path().trim_matches('/').is_empty()
			&& !raw.chars().any(|c| c.is_control() || c.is_whitespace())
	})
}

fn compatible<'a>(
	services: &'a [Service],
	scope: Scope<'_>,
	mirror: bool,
) -> Vec<(&'a str, String)> {
	services
		.iter()
		.filter_map(|s| {
			let address = match scope {
				Scope::Tool(tool) => hub::choice(s, tool, mirror, !mirror, false)?,
				Scope::Template(_) => hub::choice(s, Tool::Npm, mirror, !mirror, true)?,
				Scope::Batch(clients) => {
					let mut targets = clients
						.iter()
						.filter(|c| if mirror { c.pick.mirror } else { c.pick.proxy });
					if !targets.all(|c| hub::choice(s, c.tool, mirror, !mirror, false).is_some()) {
						return None;
					}
					s.url.clone()
				}
			};
			Some((s.name.as_str(), address))
		})
		.collect()
}

fn local(config: &Path) -> Result<Vec<Service>> {
	let yaml = fs::read_to_string(config).with_context(|| config.display().to_string())?;
	let layout = engine::describe(&engine::document(&yaml)?)?;
	let mut list = Vec::new();
	for entry in layout.entries {
		if entry.kind == "mirror"
			&& let Some(url) = &layout.mirror
		{
			list.push(Service {
				name: entry.name,
				kind: Kind::Mirror,
				url: url.clone(),
			});
			continue;
		}
		let Ok(mut addr) = entry.listen.parse::<SocketAddr>() else {
			continue;
		};
		if addr.ip().is_unspecified() {
			addr.set_ip(if addr.is_ipv4() {
				[127, 0, 0, 1].into()
			} else {
				std::net::Ipv6Addr::LOCALHOST.into()
			});
		}
		let schemes: &[&str] = match entry.kind {
			"mixed" => &["http", "socks5h"],
			"socks5" => &["socks5h"],
			"http" | "https" => &[entry.kind],
			_ => continue,
		};
		let host = match entry.domain {
			Some(name) => format!("{name}:{}", addr.port()),
			None => addr.to_string(),
		};
		for scheme in schemes {
			list.push(Service {
				name: entry.name.clone(),
				kind: Kind::Proxy,
				url: format!("{scheme}://{host}"),
			});
		}
	}
	Ok(list)
}

fn catalog(now: &Snapshot, previous: Option<&Snapshot>) -> String {
	let old = previous.filter(|s| s.connection == now.connection);
	let mut rows = vec![];
	for service in &now.catalog.services {
		let role = if service.kind == Kind::Mirror {
			t("зеркало", "mirror", "镜像")
		} else {
			t("прокси", "proxy", "代理")
		};
		let note = match old.map(|s| s.service(&service.name)) {
			Some(Some(before)) if before != service => {
				tr!(" · было {}", " · was {}", " · 之前为 {}", before.url)
			}
			Some(None) => t(" · добавлен", " · added", " · 已添加").into(),
			_ => String::new(),
		};
		rows.push(format!("{} · {role} · {}{note}", service.name, service.url));
	}
	if let Some(old) = old {
		for s in &old.catalog.services {
			if now.service(&s.name).is_none() {
				rows.push(tr!(
					"{} · недоступен",
					"{} · unavailable",
					"{} · 不可用",
					s.name
				));
			}
		}
	}
	if rows.is_empty() {
		t(
			"Нет доступных сервисов",
			"No services available",
			"没有可用服务",
		)
		.into()
	} else {
		rows.join("\n")
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use retriever_core::{catalog::Catalog, language::Language};

	#[test]
	fn localized_catalog_only_compares_snapshots_of_the_same_connection() -> Result<()> {
		let mut old = Snapshot {
			connection: Connection::default(),
			catalog: Catalog::decode(
				br#"{"services":[
				{"name":"web","type":"proxy","url":"http://old:8000"},
				{"name":"old","type":"mirror","url":"https://old"}
			]}"#,
			)?,
		};
		let now = Snapshot {
			connection: old.connection.clone(),
			catalog: Catalog::decode(
				br#"{"services":[
				{"name":"web","type":"proxy","url":"http://new:8080"},
				{"name":"repo","type":"mirror","url":"https://repo"}
			]}"#,
			)?,
		};
		let mut blank = now.clone();
		blank.catalog.services.clear();
		for (lang, expected, empty) in [
			(
				Language::Ru,
				"web · прокси · http://new:8080 · было http://old:8000\n\
				 repo · зеркало · https://repo · добавлен\nold · недоступен",
				"Нет доступных сервисов",
			),
			(
				Language::En,
				"web · proxy · http://new:8080 · was http://old:8000\n\
				 repo · mirror · https://repo · added\nold · unavailable",
				"No services available",
			),
			(
				Language::Zh,
				"web · 代理 · http://new:8080 · 之前为 http://old:8000\n\
				 repo · 镜像 · https://repo · 已添加\nold · 不可用",
				"没有可用服务",
			),
		] {
			lang.sync_scope(|| {
				assert_eq!(catalog(&now, Some(&old)), expected);
				assert_eq!(catalog(&blank, None), empty);
			});
		}
		old.connection.token = "other-reader".into();
		assert_eq!(catalog(&now, Some(&old)), catalog(&now, None));
		Ok(())
	}

	#[test]
	fn local_https_uses_tls_name_when_configured() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let file = dir.path().join("config.yaml");
		fs::write(&file,"listeners:
  - {name: edge, type: https, listen: '127.0.0.1:8443', tls: {mode: manual, domain: Edge.example.org, cert: test.pem, key: test.key}}
  - {name: lan, type: https, listen: '127.0.0.1:9443', tls: {mode: manual, cert: test.pem, key: test.key}}
upstreams: [{type: direct}]")?;
		let services = local(&file)?;
		assert_eq!(services[0].url, "https://edge.example.org:8443");
		assert_eq!(services[1].url, "https://127.0.0.1:9443");
		Ok(())
	}

	#[test]
	fn local_mixed_filters_protocols() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let file = dir.path().join("config.yaml");
		fs::write(
			&file,
			"listeners:\n  - {name: apps, type: mixed, listen: '127.0.0.1:7890', via: [local]}\nupstreams:\n  - {name: local, type: direct}\n",
		)?;
		let services = local(&file)?;
		assert_eq!(
			compatible(&services, Scope::Tool(Tool::Docker), false).len(),
			2
		);
		let gradle = compatible(&services, Scope::Tool(Tool::Gradle), false);
		assert_eq!(gradle[1].1, "socks5://127.0.0.1:7890");
		assert_eq!(
			compatible(&services, Scope::Template(Target::Engine), false).len(),
			1
		);
		assert!(compatible(&services, Scope::Tool(Tool::Npm), true).is_empty());
		assert!(!valid_url("https://user:password@mirror.example.org"));
		let clients = [Tool::Docker, Tool::Maven].map(|tool| Client {
			tool,
			pick: Selection {
				mirror: false,
				proxy: true,
			},
			form: Form::default(),
		});
		let common = compatible(&services, Scope::Batch(&clients), false);
		assert_eq!(common, vec![("apps", "http://127.0.0.1:7890".to_owned())]);
		Ok(())
	}
}
