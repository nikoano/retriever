use super::*;
use std::{process::Stdio, time::Duration};

enum Action {
	Address(bool),
	Text(&'static str, fn(&mut Form) -> &mut String, bool),
	Mixed,
	Paths(Tool),
	Version(Tool),
	Save(Tool),
	Hub,
	Done,
}

impl Session<'_> {
	pub(super) fn fields(
		&mut self,
		ui: &mut Ui,
		scope: Scope<'_>,
		pick: Selection,
		form: &mut Form,
	) -> Result<bool> {
		let mut index = 0;
		let title = match scope {
			Scope::Batch(_) => "Общие настройки · пустой адрес пропускается",
			Scope::Tool(t) => t.name(),
			Scope::Template(_) => "Подключения для шаблона",
		};
		loop {
			let mut rows = vec![];
			let mut actions = vec![];
			let mut add = |label: &str, action: Action| {
				let value = match &action {
					Action::Address(true) => form.mirror.as_str(),
					Action::Address(false) => form.proxy.as_str(),
					Action::Text(_, field, true) => masked(field(form)),
					Action::Text(_, field, false) => field(form).as_str(),
					Action::Mixed => {
						if form.docker_mixed {
							"вкл."
						} else {
							"выкл."
						}
					}
					_ => "",
				};
				rows.push(format!("{label:<25} {value}"));
				actions.push(action);
			};
			if pick.mirror {
				add("Зеркало", Action::Address(true));
				if !matches!(scope, Scope::Template(target) if !target.credentials()) {
					add(
						"Пароль зеркала",
						Action::Text("Пароль зеркала · reader", |f| &mut f.password, true),
					);
				}
			}
			if pick.proxy {
				add("Прокси", Action::Address(false));
				add(
					"Пользователь прокси",
					Action::Text("Пользователь прокси", |f| &mut f.proxy_user, false),
				);
				add(
					"Пароль прокси",
					Action::Text("Пароль прокси", |f| &mut f.proxy_password, true),
				);
				if !matches!(scope, Scope::Tool(t) if !t.exceptions()) {
					add(
						"Исключения",
						Action::Text(
							"Исключения через запятую · CIDR только для Docker CLI",
							|f| &mut f.exclude,
							false,
						),
					);
				}
			}
			if let Scope::Tool(t) = scope {
				if t == Tool::Docker {
					add("HTTP и SOCKS5 · mixed", Action::Mixed);
					add(
						"Docker daemon",
						Action::Text(
							"Адрес Docker daemon · пустое поле для всех демонов",
							|f| &mut f.daemon,
							false,
						),
					);
				}
				add(
					"Программа",
					Action::Text(
						"Абсолютный путь или пустое поле для поиска в PATH",
						|f| &mut f.executable,
						false,
					),
				);
				let label = if t.directory() {
					"Каталог конфигурации"
				} else {
					"Файл конфигурации"
				};
				add(
					label,
					Action::Text(
						"Абсолютный путь или пустое поле для стандартных настроек",
						|f| &mut f.config,
						false,
					),
				);
				add("Обнаружить пути", Action::Paths(t));
				add("Запустить проверку версии", Action::Version(t));
				add("Запомнить пути", Action::Save(t));
			}
			add("Каталог Hub", Action::Hub);
			add(
				match scope {
					Scope::Batch(_) => "Подставить выбранным клиентам",
					Scope::Tool(_) => "Готово",
					Scope::Template(_) => "Подготовить шаблон",
				},
				Action::Done,
			);
			let Some(i) = ui.menu(title, &rows, index)? else {
				return Ok(false);
			};
			index = i;
			let result = match actions[i] {
				Action::Address(mirror) => {
					let address = if mirror {
						&mut form.mirror
					} else {
						&mut form.proxy
					};
					match self.sources.address(ui, scope, mirror, address) {
						Ok(Some(new)) if new != *address => {
							*address = new;
							if mirror {
								form.password.clear();
							} else {
								form.proxy_password.clear();
								form.proxy_user.clear();
								form.docker_mixed = false;
							}
							Ok(())
						}
						Ok(_) => Ok(()),
						Err(error) => Err(error),
					}
				}
				Action::Text(label, field, secret) => {
					let value = field(form);
					if let Some(new) = ui.input(label, value, secret)? {
						*value = new;
					}
					Ok(())
				}
				Action::Mixed => {
					form.docker_mixed ^= true;
					Ok(())
				}
				Action::Paths(tool) => paths(ui, tool, form),
				Action::Version(tool) => version(ui, tool, form),
				Action::Save(tool) => self.remember(ui, tool, form),
				Action::Hub => self.sources.hub(ui, &mut self.store),
				Action::Done => return Ok(true),
			};
			if let Err(error) = result {
				ui.error(error)?;
			}
		}
	}

	fn remember(&mut self, ui: &mut Ui, tool: Tool, form: &Form) -> Result<()> {
		tool.detect(form)?;
		if ui.confirm(
			"Сохранить пути?",
			"Пути к программе и настройкам сохранятся в environment.json. Файлы клиента не изменятся.",
		)? {
			let mut next = self.store.saved.clone();
			let stored = next.forms.entry(tool).or_default();
			stored.executable.clone_from(&form.executable);
			stored.config.clone_from(&form.config);
			self.store.save(next)?;
		}
		Ok(())
	}
}

fn paths(ui: &mut Ui, tool: Tool, form: &Form) -> Result<()> {
	let paths = tool.detect(form)?;
	let name = tool.env();
	let config = paths.config.display();
	let binary = paths
		.binary
		.map(|b| b.display().to_string())
		.unwrap_or_else(|| "не найдена".into());
	let mut text = format!(
		"Программа · {binary}\nКонфигурация · {config} {}",
		paths.origin
	);
	if !form.config.is_empty() {
		let quoted = config.to_string().replace('\'', "'\\''");
		let hint = if tool == Tool::Maven {
			format!("mvn -s '{quoted}'")
		} else if !name.is_empty() {
			format!("export {name}='{quoted}'")
		} else {
			"Способ подключения файла зависит от клиента".to_owned()
		};
		text.push_str(&format!("\n\nИспользование в sh\n{hint}"));
	}
	ui.show(tool.name(), &text)
}

fn version(ui: &mut Ui, tool: Tool, form: &Form) -> Result<()> {
	let binary = tool.detect(form)?.binary.context("Программа не найдена")?;
	let arg = if tool == Tool::Go {
		"version"
	} else {
		"--version"
	};
	if !ui.confirm(
		"Запустить проверку версии?",
		&format!("{} {arg}", binary.display()),
	)? {
		return Ok(());
	}
	let temp = tempfile::tempdir()?;
	let mut cmd = tokio::process::Command::new(binary);
	cmd.arg(arg)
		.current_dir(temp.path())
		.stdin(Stdio::null())
		.stdout(Stdio::null())
		.stderr(Stdio::null())
		.kill_on_drop(true);
	ui.status("Проверка версии…")?;
	let status =
		ui.block_on(async { tokio::time::timeout(Duration::from_secs(15), cmd.status()).await })??;
	ensure!(status.success(), "Ошибка запуска {arg} · {status}");
	ui.show(tool.name(), "Проверка версии прошла")
}
