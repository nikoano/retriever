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
				format!("Адрес HTTPS     {}", connection.url),
				format!("Токен чтения    {}", masked(&connection.token)),
				format!("Свой CA · PEM   {}", connection.ca_file),
				"Обновить список".into(),
				"Сервисы и изменения".into(),
				"Запомнить подключение".into(),
				"Забыть Hub".into(),
			];
			let Some(i) = ui.menu("Каталог Hub · без регистрации Agent", &rows, index)?
			else {
				return Ok(());
			};
			index = i;
			match i {
				0..=2 => {
					let (label, field) = match i {
						0 => (
							"Адрес Hub · https://hub.example.org:9200",
							&mut connection.url,
						),
						1 => ("Токен чтения каталога", &mut connection.token),
						_ => (
							"Свой CA · абсолютный путь к PEM или пустая строка",
							&mut connection.ca_file,
						),
					};
					if let Some(new) = ui.input(label, field, i == 1)?
						&& new != *field
					{
						if i == 0 && !new.is_empty() && !valid_url(&new) {
							ui.show("Hub", "Нужен адрес без пути, учётных данных и параметров")?;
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
						ui.status("Загрузка каталога Hub…")?;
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
						ui.show("Каталог Hub", &catalog(now, self.previous.as_ref()))?;
					} else {
						ui.show("Hub", "Сначала нужно обновить список")?;
					}
				}
				5 => {
					let Some(snapshot) = &self.current else {
						ui.show("Hub", "Сначала нужно обновить список")?;
						continue;
					};
					if ui.confirm("Запомнить Hub?", "Адрес, токен, путь к CA и список для сравнения сохранятся в environment.json без шифрования.")? {
						let mut next = store.saved.clone();
						next.hub = Some(snapshot.clone());
						store.save(next)?;
					}
				}
				_ => {
					if ui.confirm(
						"Забыть Hub?",
						"Подключение и список удалятся. Файлы инструментов сохранятся.",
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
			"Зеркало"
		} else {
			"Прокси"
		};
		let mut rows = vec![
			"Ввести адрес вручную".to_owned(),
			format!("Локальные входы · {}", self.config.display()),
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
					"Адрес без пути и пароля · пустое поле пропускает настройку",
					value,
					false,
				)?;
				if let Some(url) = &new {
					ensure!(
						url.is_empty() || valid_url(url),
						"Нужен адрес без пути, учётных данных и параметров"
					);
				}
				Ok(new)
			}
			Some(1) => {
				let services = local(self.config)?;
				let choices = compatible(&services, scope, mirror);
				ensure!(!choices.is_empty(), "В конфигурации нет подходящих входов");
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
			"зеркало"
		} else {
			"прокси"
		};
		let note = match old.map(|s| s.service(&service.name)) {
			Some(Some(before)) if before != service => format!(" · было {}", before.url),
			Some(None) => " · добавлен".into(),
			_ => String::new(),
		};
		rows.push(format!("{} · {role} · {}{note}", service.name, service.url));
	}
	if let Some(old) = old {
		for s in &old.catalog.services {
			if now.service(&s.name).is_none() {
				rows.push(format!("{} · недоступен", s.name));
			}
		}
	}
	if rows.is_empty() {
		"Нет доступных сервисов".into()
	} else {
		rows.join("\n")
	}
}

#[cfg(test)]
mod tests {
	use super::*;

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
