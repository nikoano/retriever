use super::*;
use crate::tui::ui::column;
use std::{process::Stdio, time::Duration};

enum Action {
	Address(bool),
	Text(&'static str, fn(&mut Form) -> &mut String, Option<bool>),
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
			Scope::Batch(_) => t(
				"Общие настройки · пустой адрес пропускается",
				"Shared settings · blank addresses are skipped",
				"共用设置 · 跳过空地址",
			),
			Scope::Tool(t) => t.name(),
			Scope::Template(_) => t(
				"Подключения для шаблона",
				"Template connections",
				"模板连接",
			),
		};
		loop {
			let mut rows = vec![];
			let mut actions = vec![];
			let mut add = |label: &str, action: Action| {
				let value = match &action {
					Action::Address(true) => form.mirror.as_str(),
					Action::Address(false) => form.proxy.as_str(),
					Action::Text(_, field, _) => field(form).as_str(),
					Action::Mixed => {
						if form.docker_mixed {
							t("вкл.", "on", "开")
						} else {
							t("выкл.", "off", "关")
						}
					}
					_ => "",
				};
				rows.push(format!("{} {value}", column(label, 25)));
				actions.push(action);
			};
			if pick.mirror {
				add(t("Зеркало", "Mirror", "镜像"), Action::Address(true));
				if !matches!(scope, Scope::Template(target) if !target.credentials()) {
					add(
						t("Пароль зеркала", "Mirror password", "镜像密码"),
						Action::Text(
							t(
								"Пароль зеркала · reader",
								"Mirror password · reader",
								"镜像密码 · reader",
							),
							|f| &mut f.password,
							None,
						),
					);
				}
			}
			if pick.proxy {
				add(t("Прокси", "Proxy", "代理"), Action::Address(false));
				add(
					t("Пользователь прокси", "Proxy username", "代理用户名"),
					Action::Text(
						t("Пользователь прокси", "Proxy username", "代理用户名"),
						|f| &mut f.proxy_user,
						None,
					),
				);
				add(
					t("Пароль прокси", "Proxy password", "代理密码"),
					Action::Text(
						t("Пароль прокси", "Proxy password", "代理密码"),
						|f| &mut f.proxy_password,
						None,
					),
				);
				if !matches!(scope, Scope::Tool(t) if !t.exceptions()) {
					add(
						t("Исключения", "Exclusions", "排除项"),
						Action::Text(
							t(
								"Исключения через запятую · CIDR только для Docker CLI",
								"Comma-separated exclusions · CIDR for Docker CLI only",
								"排除项用逗号分隔 · 仅 Docker CLI 支持 CIDR",
							),
							|f| &mut f.exclude,
							None,
						),
					);
				}
			}
			if let Scope::Tool(tool) = scope {
				if tool == Tool::Docker {
					add(
						t(
							"HTTP и SOCKS5 · mixed",
							"HTTP and SOCKS5 · mixed",
							"HTTP 和 SOCKS5 · mixed",
						),
						Action::Mixed,
					);
					add(
						"Docker daemon",
						Action::Text(
							t(
								"Адрес Docker daemon · пустое поле для всех демонов",
								"Docker daemon address · blank for all daemons",
								"Docker 守护进程地址 · 留空表示所有守护进程",
							),
							|f| &mut f.daemon,
							None,
						),
					);
				}
				add(
					t("Программа", "Executable", "可执行文件"),
					Action::Text(
						t(
							"Абсолютный путь или пустое поле для поиска в PATH",
							"Absolute path or blank to search PATH",
							"绝对路径，留空则在 PATH 中查找",
						),
						|f| &mut f.executable,
						Some(false),
					),
				);
				let label = if tool.directory() {
					t(
						"Каталог конфигурации",
						"Configuration directory",
						"配置目录",
					)
				} else {
					t("Файл конфигурации", "Configuration file", "配置文件")
				};
				add(
					label,
					Action::Text(
						t(
							"Абсолютный путь или пустое поле для стандартных настроек",
							"Absolute path or blank for default settings",
							"绝对路径，留空则使用默认设置",
						),
						|f| &mut f.config,
						Some(tool.directory()),
					),
				);
				add(
					t("Обнаружить пути", "Detect paths", "检测路径"),
					Action::Paths(tool),
				);
				add(
					t("Запустить проверку версии", "Run version check", "检查版本"),
					Action::Version(tool),
				);
				add(
					t("Запомнить пути", "Remember paths", "记住路径"),
					Action::Save(tool),
				);
			}
			add(t("Каталог Hub", "Hub catalog", "Hub 目录"), Action::Hub);
			add(
				match scope {
					Scope::Batch(_) => t(
						"Подставить выбранным клиентам",
						"Apply to selected clients",
						"应用到所选客户端",
					),
					Scope::Tool(_) => t("Готово", "Done", "完成"),
					Scope::Template(_) => t("Подготовить шаблон", "Prepare template", "准备模板"),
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
				Action::Text(label, field, directory) => {
					let value = field(form);
					let input = match directory {
						Some(dir) => ui.path(label, value, dir)?,
						None => ui.input(label, value, false)?,
					};
					if let Some(new) = input {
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
			t("Сохранить пути?", "Save paths?", "保存路径？"),
			t(
				"Пути к программе и настройкам сохранятся в environment.json. Файлы клиента не изменятся.",
				"Executable and configuration paths will be saved in environment.json. Client files will remain unchanged.",
				"程序和配置路径将保存到 environment.json。客户端文件不会更改。",
			),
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
		.unwrap_or_else(|| t("не найдена", "not found", "未找到").into());
	let mut text = tr!(
		"Программа · {binary}\nКонфигурация · {config} {}",
		"Executable · {binary}\nConfiguration · {config} {}",
		"可执行文件 · {binary}\n配置 · {config} {}",
		paths.origin
	);
	if !form.config.is_empty() {
		let quoted = config.to_string().replace('\'', "'\\''");
		let hint = if tool == Tool::Maven {
			format!("mvn -s '{quoted}'")
		} else if !name.is_empty() {
			format!("export {name}='{quoted}'")
		} else {
			t(
				"Способ подключения файла зависит от клиента",
				"How to use this file depends on the client",
				"文件的使用方式取决于客户端",
			)
			.to_owned()
		};
		text.push_str(&tr!(
			"\n\nИспользование в sh\n{hint}",
			"\n\nUsage in sh\n{hint}",
			"\n\n在 sh 中使用\n{hint}"
		));
	}
	ui.show(tool.name(), &text)
}

fn version(ui: &mut Ui, tool: Tool, form: &Form) -> Result<()> {
	let binary = tool.detect(form)?.binary.context(t(
		"Программа не найдена",
		"Executable not found",
		"找不到可执行文件",
	))?;
	let arg = if tool == Tool::Go {
		"version"
	} else {
		"--version"
	};
	if !ui.confirm(
		t(
			"Запустить проверку версии?",
			"Run version check?",
			"检查版本？",
		),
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
	ui.status(t("Проверка версии…", "Checking version…", "正在检查版本…"))?;
	let status =
		ui.block_on(async { tokio::time::timeout(Duration::from_secs(15), cmd.status()).await })??;
	ensure!(
		status.success(),
		tr!(
			"Ошибка запуска {arg} · {status}",
			"Failed to run {arg} · {status}",
			"运行 {arg} 失败 · {status}"
		)
	);
	ui.show(
		tool.name(),
		t(
			"Проверка версии прошла",
			"Version check passed",
			"版本检查通过",
		),
	)
}
