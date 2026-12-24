mod hub;
use super::*;
use crate::clients::templates::{Output, TARGETS, Target};
use crate::clients::{Form, Paths, Review, Settings, TOOLS, Tool};

struct Fields {
	exe: Entity<InputState>,
	config: Entity<InputState>,
	mirror: Entity<InputState>,
	password: Entity<InputState>,
	proxy: Entity<InputState>,
	proxy_user: Entity<InputState>,
	proxy_password: Entity<InputState>,
	exclude: Entity<InputState>,
	daemon: Entity<InputState>,
	docker_mixed: bool,
	paths: Option<Paths>,
}

impl Fields {
	fn new(form: &Form, w: &mut Window, cx: &mut Context<Desktop>) -> Self {
		let fields = Self {
			exe: input("PATH", &form.executable, false, w, cx),
			config: input("", &form.config, false, w, cx),
			mirror: input("https://mirror.example.com", &form.mirror, false, w, cx),
			password: input("", &form.password, true, w, cx),
			proxy: input("http://192.168.1.50:3128", &form.proxy, false, w, cx),
			proxy_user: input("", &form.proxy_user, false, w, cx),
			proxy_password: input("", &form.proxy_password, true, w, cx),
			exclude: input(
				"localhost,127.0.0.1,*.example.org",
				&form.exclude,
				false,
				w,
				cx,
			),
			daemon: input("default", &form.daemon, false, w, cx),
			docker_mixed: form.docker_mixed,
			paths: None,
		};
		for entry in [
			&fields.config,
			&fields.exe,
			&fields.daemon,
			&fields.mirror,
			&fields.password,
			&fields.proxy,
			&fields.proxy_user,
			&fields.proxy_password,
			&fields.exclude,
		] {
			let mut value = entry.read(cx).value();
			let path = entry == &fields.config || entry == &fields.exe;
			cx.observe(entry, move |this, input, cx| {
				let next = input.read(cx).value();
				if value != next {
					value = next;
					if path {
						let active = this.clients.active;
						this.clients.tools[active].paths = None;
					}
					this.clients.invalidate();
					cx.notify();
				}
			})
			.detach();
		}
		for (address, password) in [
			(&fields.mirror, fields.password.clone()),
			(&fields.proxy, fields.proxy_password.clone()),
		] {
			use gpui_kit::component::input::InputEvent;
			cx.subscribe_in(address, w, move |_, _, event: &InputEvent, w, cx| {
				if matches!(event, InputEvent::Change) && !password.read(cx).value().is_empty() {
					password.update(cx, |field, cx| field.set_value("", w, cx));
				}
			})
			.detach();
		}
		fields
	}
	fn form(&self, cx: &App) -> Form {
		let value = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
		Form {
			executable: value(&self.exe),
			config: value(&self.config),
			mirror: value(&self.mirror),
			password: self.password.read(cx).value().to_string(),
			proxy: value(&self.proxy),
			proxy_user: value(&self.proxy_user),
			proxy_password: self.proxy_password.read(cx).value().to_string(),
			exclude: value(&self.exclude),
			daemon: value(&self.daemon),
			docker_mixed: self.docker_mixed,
		}
	}
}

pub(super) struct Panel {
	hub: hub::HubPanel,
	active: usize,
	template: Option<usize>,
	source: Fields,
	parameter: Entity<InputState>,
	output: Vec<Output>,
	tools: Vec<Fields>,
	review: Option<Review>,
	reading: Option<Task<()>>,
	settings: Option<Result<Settings, String>>,
	working: bool,
}

impl Panel {
	pub(super) fn invalidate(&mut self) {
		self.reading = None;
		self.settings = None;
	}

	pub(super) fn clear_hub(&mut self, state: &State, w: &mut Window, cx: &mut Context<Desktop>) {
		let open = self.hub.open;
		self.hub = hub::HubPanel::new(state, w, cx);
		self.hub.open = open;
	}

	pub fn new(state: &State, w: &mut Window, cx: &mut Context<Desktop>) -> Self {
		Self {
			active: 0,
			hub: hub::HubPanel::new(state, w, cx),
			template: None,
			source: Fields::new(&Form::default(), w, cx),
			parameter: input("", "", false, w, cx),
			output: vec![],
			tools: TOOLS
				.iter()
				.map(|tool| {
					Fields::new(
						state.clients.forms.get(tool).unwrap_or(&Form::default()),
						w,
						cx,
					)
				})
				.collect(),
			review: None,
			reading: None,
			settings: None,
			working: false,
		}
	}
}

fn field(name: &'static str, entry: &Entity<InputState>) -> Div {
	row().child(div().w(px(171.)).child(name)).child(
		div()
			.flex_1()
			.min_w_0()
			.child(Input::new(entry).aria_label(name)),
	)
}

impl Desktop {
	fn client_scan(&mut self, w: &mut Window, cx: &mut Context<Self>) {
		self.clients.invalidate();
		let forms = self
			.clients
			.tools
			.iter()
			.map(|f| f.form(cx))
			.collect::<Vec<_>>();
		let request = tokio::task::spawn_blocking(move || {
			TOOLS
				.into_iter()
				.zip(forms)
				.map(|(tool, form)| tool.detect(&form))
				.collect::<Vec<_>>()
		});
		self.clients.working = true;
		cx.spawn_in(w, async move |view, cx| {
			let result = request.await;
			let _ = cx.update(|_, cx| {
				view.update(cx, |this, cx| {
					this.clients.working = false;
					if let Ok(paths) = result {
						for (i, (fields, path)) in
							this.clients.tools.iter_mut().zip(paths).enumerate()
						{
							match path {
								Ok(p) => fields.paths = Some(p),
								Err(e) => {
									fields.paths = None;
									if this.clients.active == i {
										this.message = e.to_string();
									}
								}
							}
						}
					}
					cx.notify()
				})
			});
		})
		.detach();
	}
	fn client_job(&mut self, job: Job, w: &mut Window, cx: &mut Context<Self>) {
		let idx = self.clients.active;
		let tool = TOOLS[idx];
		let form = self.clients.tools[idx].form(cx);
		let saved = self.state.clients.clone();
		let request_form = form.clone();
		let request = tokio::spawn(async move {
			let form = request_form;
			match job {
				Job::Restore => Review::undo(tool, &saved.backups[&tool]).map(Some),
				Job::Preview => form.preview(tool).map(Some),
				Job::Test => form.probe(tool).await.map(|_| None),
				Job::Version => {
					use anyhow::{Context as _, ensure};
					let path = tool.detect(&form)?.binary.context("Программа не найдена")?;
					let dir = tempfile::tempdir()?;
					let mut cmd = tokio::process::Command::new(path);
					#[cfg(windows)]
					cmd.creation_flags(0x08000000);
					cmd.current_dir(dir.path())
						.arg(if tool == Tool::Go {
							"version"
						} else {
							"--version"
						})
						.kill_on_drop(true)
						.stdin(std::process::Stdio::null())
						.stdout(std::process::Stdio::null())
						.stderr(std::process::Stdio::null());
					let status =
						tokio::time::timeout(Duration::from_secs(15), cmd.status()).await??;
					ensure!(status.success(), "Ошибка запуска --version");
					Ok(None)
				}
			}
		});
		self.clients.working = true;
		cx.spawn_in(w, async move |view, cx| {
			let result = request.await;
			let _ = cx.update(|_, cx| {
				view.update(cx, |this, cx| {
					this.clients.working = false;
					if this.clients.active != idx
						|| this.clients.tools[idx].form(cx) != form
						|| this.page != Page::Clients
					{
						cx.notify();
						return;
					}
					match result {
						Ok(Ok(Some(review))) => this.clients.review = Some(review),
						Ok(Ok(None)) => {
							this.message =
								this.t("Проверка прошла", "Check passed", "检查通过").into()
						}
						Ok(Err(e)) => this.message = format!("{e:#}"),
						Err(_) => {
							this.message =
								this.t("Ошибка проверки", "Check failed", "检查失败").into()
						}
					}
					cx.notify()
				})
			});
		})
		.detach();
	}
	pub(super) fn apply_client(&mut self) {
		if let Some(review) = self.clients.review.take() {
			match review.approve() {
				Ok(plan) => self.send(Command::Clients(Box::new(plan))),
				Err(e) => {
					self.message = e.to_string();
					self.clients.review = Some(review);
				}
			}
		}
	}
	fn client_review(&self, r: &Review, cx: &Context<Self>) -> Div {
		let p = self.colors;
		let undo = r.form.is_none();
		let action = if undo {
			self.t("Восстановить", "Restore", "还原")
		} else {
			self.t("Применить", "Apply", "应用")
		};
		let count = r.count();
		let help = if undo {
			self.t(
				"Параметры, изменённые после записи, пропущены. Снимите отметки с тех, которые хотите оставить.",
				"Later edits are skipped. Uncheck any settings to keep.",
				"跳过后续更改。取消勾选要保留的设置。"
			)
		} else {
			self.t(
				"Существующие значения пропущены. Подтвердите каждую замену. В файлах клиентов пароли хранятся открыто.",
				"Existing values are skipped. Select each replacement explicitly. Client files store passwords in plain text.",
				"默认跳过已有设置。请逐项选择要替换的值。客户端配置文件以明文存储密码。"
			)
		};
		let back = button(
			cx,
			"back-form",
			self.t("Назад", "Back", "返回"),
			"",
			|this, _, _| this.clients.review = None,
		);
		let heading = format!(
			"{} · {}",
			r.tool.name(),
			self.t("Изменения", "Changes", "更改")
		);
		let apply = button(
			cx,
			"client-apply",
			format!("{action} ({count})"),
			"check",
			move |this, _, _| {
				let msg=this.t(
				"Записать выбранные изменения? Desktop сохранит параметры формы и последнюю резервную копию для этого инструмента в зашифрованных настройках.",
				"Write the selected changes? Desktop will store form values and the latest backup for this tool in encrypted settings.",
				"写入所选更改？桌面端会将表单值和此工具的最新备份保存到加密设置。"
			);
				this.ask(action, msg, Pending::Clients)
			},
		);
		let mut header = p
			.panel()
			.child(
				row()
					.flex_wrap()
					.child(title(heading))
					.child(space())
					.child(back)
					.child(apply.primary().disabled(count == 0 || self.state.busy)),
			)
			.child(p.note(help));
		if r.skipped > 0 {
			header = header.child(p.tag(
				format!(
					"{} · {}",
					self.t("Пропущено", "Skipped", "已跳过"),
					r.skipped
				),
				false,
			));
		}
		if r.files.is_empty() {
			header = header.child(self.t("Нет изменений", "No changes", "没有更改"));
		}
		let mut page = column().gap(px(14.)).child(header);
		for (i, file) in r.files.iter().enumerate() {
			let mut card = p.panel().child(title(file.path.display().to_string()));
			for (j, change) in file.changes.iter().enumerate() {
				let name = change.label();
				let tag = if undo {
					action
				} else if change.conflict() {
					self.t("Заменить", "Replace", "替换")
				} else {
					self.t("Добавить", "Add", "添加")
				};
				card = card.child(
					p.line()
						.child(
							column().flex_1().gap(px(5.)).child(name.clone()).child(
								div()
									.text_size(px(13.))
									.text_color(rgb(if change.selected {
										p.accent
									} else {
										p.hint
									}))
									.child(change.diff(undo)),
							),
						)
						.child(p.note(tag))
						.child(
							Switch::new(("edit", i * 1000 + j))
								.checked(change.selected)
								.accessibility_label(format!("{tag} {name}"))
								.color(rgb(TEAL))
								.on_change(cx.listener(move |this, selected: &bool, _, cx| {
									if let Some(edit) = this
										.clients
										.review
										.as_mut()
										.and_then(|r| r.files.get_mut(i))
										.and_then(|file| file.changes.get_mut(j))
									{
										edit.selected = *selected;
									}
									cx.notify();
								})),
						),
				);
			}
			if file.removes_file() {
				card = card.child(p.note(self.t(
					"Файл создан мастером и будет удалён",
					"The wizard created this file and will remove it",
					"将删除由向导创建的文件",
				)));
			}
			page = page.child(card);
		}
		page
	}
	fn read_settings(&mut self, w: &mut Window, cx: &mut Context<Self>) {
		let panel = &mut self.clients;
		if panel.reading.is_some()
			|| panel.review.is_some()
			|| panel.template.is_some()
			|| panel.hub.open
		{
			return;
		}
		let tool = TOOLS[panel.active];
		let form = panel.tools[panel.active].form(cx);
		panel.reading = Some(cx.spawn_in(w, async move |view, cx| {
			cx.background_executor()
				.timer(Duration::from_millis(250))
				.await;
			let result = tokio::task::spawn_blocking(move || form.settings(tool)).await;
			let _ = cx.update(|_, cx| {
				view.update(cx, |this, cx| {
					this.clients.settings = Some(match result {
						Ok(result) => result.map_err(|e| format!("{e:#}")),
						Err(_) => Err(this
							.t(
								"Ошибка чтения настроек",
								"Could not read settings",
								"无法读取设置",
							)
							.into()),
					});
					cx.notify();
				})
			});
		}));
	}

	fn current_settings(&self) -> Div {
		let p = self.colors;
		let mut card = p.panel().child(title(self.t(
			"Текущие настройки",
			"Current settings",
			"当前设置",
		)));
		let settings = match &self.clients.settings {
			None => return card.child(p.note(self.t("Чтение…", "Reading…", "正在读取…"))),
			Some(Err(e)) => return card.child(p.note(e.clone()).text_color(rgb(p.error))),
			Some(Ok(settings)) => settings,
		};
		let mut index = 0usize;
		for (path, rows) in &settings.files {
			card = card.child(p.note(path.display().to_string()));
			if rows.is_empty() {
				card = card.child(p.note(self.t(
					"Нет настроек подключения",
					"No connection settings",
					"未配置连接",
				)));
				continue;
			}
			let cell = || div().flex_1().min_w_0().text_size(px(13.));
			card = card.child(
				row()
					.child(cell().child(self.t("Параметр", "Setting", "参数")))
					.child(cell().child(self.t("Сейчас", "Current", "当前值")))
					.child(cell().child(self.t("Предлагается", "Proposed", "建议值"))),
			);
			for (key, setting) in rows {
				let current = setting.current.as_deref().unwrap_or("—");
				let proposed = setting.proposed.as_deref().unwrap_or_else(|| {
					if settings.error.is_some() {
						"—"
					} else {
						self.t("Без изменений", "Unchanged", "不变")
					}
				});
				card = card.child(
					p.line()
						.child(cell().child(key.clone()))
						.child(cell().child(current.to_owned()))
						.child(
							cell()
								.text_color(rgb(if setting.proposed.is_some() {
									p.accent
								} else {
									p.hint
								}))
								.child(proposed.to_owned()),
						)
						.id(("client-setting", index))
						.role(Role::Group)
						.aria_label(format!("{key} · {current} → {proposed}")),
				);
				index += 1;
			}
		}
		if let Some(error) = &settings.error {
			card = card.child(p.note(error.clone()).text_color(rgb(p.error)));
		}
		card
	}

	pub(super) fn clients(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Div {
		self.read_settings(w, cx);
		let p = self.colors;
		let panel = &self.clients;
		if let Some(review) = &panel.review {
			return self.client_review(review, cx);
		}
		let modes = row()
			.child(
				button(
					cx,
					"client-mode",
					self.t("Клиенты", "Clients", "客户端"),
					"",
					|this, _, _| {
						this.clients.hub.open = false;
						this.clients.template = None;
						this.clients.output.clear();
					},
				)
				.when(!panel.hub.open && panel.template.is_none(), |b| b.primary()),
			)
			.child(
				button(
					cx,
					"template-mode",
					self.t("Шаблоны", "Templates", "模板"),
					"",
					|this, _, _| {
						this.clients.hub.open = false;
						this.clients.template.get_or_insert(0);
					},
				)
				.when(!panel.hub.open && panel.template.is_some(), |b| b.primary())
				.disabled(panel.working),
			);
		let modes = modes.child(
			button(cx, "hub-mode", "Hub", "", |this, _, _| {
				this.clients.hub.open = true;
				this.clients.output.clear();
			})
			.when(panel.hub.open, |b| b.primary())
			.disabled(panel.working),
		);
		if panel.hub.open {
			return column()
				.gap(px(14.))
				.child(modes)
				.child(self.service_catalog(cx));
		}
		if let Some(index) = panel.template {
			return column()
				.gap(px(14.))
				.child(modes)
				.child(self.templates(index, cx));
		}
		let idx = panel.active;
		let tool = TOOLS[idx];
		let fields = &panel.tools[idx];
		let locked = panel.working || self.state.busy;
		let mut tabs = row().flex_wrap();
		for (i, t) in TOOLS.into_iter().enumerate() {
			let found = panel.tools[i]
				.paths
				.as_ref()
				.is_some_and(|p| p.binary.is_some());
			tabs = tabs.child(
				button(
					cx,
					("client", i),
					t.name(),
					if found { "check" } else { "" },
					move |this, _, _| {
						this.clients.active = i;
						this.clients.invalidate();
					},
				)
				.small()
				.when(i == idx, |b| b.primary())
				.disabled(locked),
			)
		}
		let scan = self.t("Обнаружить", "Detect", "检测");
		let directory = tool.directory();
		let mut paths = p
			.panel()
			.child(
				row()
					.child(title(self.t("Пути", "Paths", "路径")))
					.child(space())
					.child(
						button(cx, "client-detect", scan, "search", Self::client_scan)
							.small()
							.disabled(locked),
					),
			)
			.child(p.note(self.t(
				"Пустые поля включают автоопределение. Программа для записи настроек не требуется.",
				"Leave paths blank for automatic detection. You can configure a tool before installing it.",
				"留空以自动检测。无需先安装工具。",
			)));
		for (i, (name, entry)) in [
			(self.t("Программа", "Executable", "可执行文件"), &fields.exe),
			(
				if directory {
					self.t("Каталог настроек", "Config directory", "配置目录")
				} else {
					self.t("Файл настроек", "Config file", "配置文件")
				},
				&fields.config,
			),
		]
		.into_iter()
		.enumerate()
		{
			let target = entry.clone();
			paths = paths.child(
				field(name, entry).child(
					button(
						cx,
						("browse-client", i),
						self.t("Обзор", "Browse", "浏览"),
						"folder-open",
						move |this, w, cx| {
							let dialog = rfd::FileDialog::new();
							if let Some(path) = if i == 1 && directory {
								dialog.pick_folder()
							} else {
								dialog.pick_file()
							} {
								target.update(cx, |field, cx| {
									field.set_value(path.display().to_string(), w, cx)
								});
								this.clients.tools[idx].paths = None;
							}
						},
					)
					.small(),
				),
			);
		}
		if let Some(found) = &fields.paths {
			let missing = self.t("Программа не найдена", "Executable not found", "未找到程序");
			paths = paths.child(p.note(format!(
					"{}\n{}  {}",
					found
						.binary
						.as_ref()
						.map(|b| b.display().to_string())
						.unwrap_or_else(|| missing.into()),
					found.origin,
					found.config.display()
				)));
		}
		paths = paths.child(
			row()
				.flex_wrap()
				.child(
					button(
						cx,
						"auto-client",
						self.t("Вернуть автоопределение", "Reset paths", "恢复自动检测"),
						"",
						move |this, w, cx| {
							let fields = &mut this.clients.tools[idx];
							for input in [&fields.config, &fields.exe] {
								input.update(cx, |field, cx| field.set_value("", w, cx));
							}
							fields.paths = None;
							this.client_scan(w, cx)
						},
					)
					.small()
					.disabled(locked),
				)
				.child(
					button(
						cx,
						"client-save-paths",
						self.t("Запомнить пути", "Save paths", "保存路径"),
						"check",
						move |this, _, cx| {
							let form = this.clients.tools[idx].form(cx);
							this.ask(
								this.t("Запомнить пути?", "Save paths?", "保存路径？"),
								this.t(
									"Пути сохранятся только в Desktop. Пустое поле возвращает автоопределение.",
									"Paths are saved only in Desktop. Blank fields restore automatic detection.",
									"路径仅保存在桌面端。留空恢复自动检测。",
								),
								Pending::Run(Command::ClientPaths(
									tool,
									form.executable,
									form.config,
								)),
							);
						},
					)
					.small()
					.disabled(locked),
				)
				.child(
					button(
						cx,
						"client-version",
						self.t("Запустить --version", "Run --version", "运行 --version"),
						"",
						|this, w, cx| this.client_job(Job::Version, w, cx),
					)
					.small()
					.disabled(locked),
				),
		);
		paths = paths.child(p.note(format!(
			"{} · {}",
			if tool.env().is_empty() {
				tool.name()
			} else {
				tool.env()
			},
			self.t(
				"Для своего пути задайте его и в клиенте. Переменные среды не меняются.",
				"Custom paths must also be set in the client. Environment variables are unchanged.",
				"自定义路径也需在客户端中设置。不会更改环境变量。"
			)
		)));
		let path = fields.config.read(cx).value().trim().to_owned();
		if !tool.env().is_empty() && !path.is_empty() && !path.chars().any(char::is_control) {
			let path = if cfg!(windows) {
				path.replace('\'', "''")
			} else {
				path.replace('\'', "'\\''")
			};
			let command = if tool == Tool::Maven {
				format!("mvn -s '{path}'")
			} else if cfg!(windows) {
				format!("$env:{} = '{path}'", tool.env())
			} else {
				format!("export {}='{path}'", tool.env())
			};
			let preview = p.note(command.clone());
			let copy = button(
				cx,
				"client-copy-env",
				self.t("Копировать", "Copy", "复制"),
				"copy",
				move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(command.clone())),
			);
			paths = paths.child(
				row()
					.child(div().flex_1().child(preview))
					.child(copy.small()),
			);
		}
		let hint=self.t(
			"Введите адрес или подставьте его из текущего профиля. Оставьте адрес пустым, чтобы пропустить настройку.",
			"Enter an address or use one from the current profile. Leave an address blank to skip it.",
			"输入地址或使用当前配置中的地址。地址留空可跳过该设置。"
		);
		let mut settings = p
			.panel()
			.child(title(self.t("Подключения", "Connections", "连接")))
			.child(p.note(hint));
		if tool.mirror() {
			settings = settings
				.child(field(
					self.t("Зеркало", "Mirror", "镜像服务"),
					&fields.mirror,
				))
				.child(field(
					self.t("Пароль reader", "Reader password", "reader 密码"),
					&fields.password,
				));
		}
		if tool.proxy() {
			settings = self.proxy_fields(settings, fields, tool.exceptions());
		} else {
			settings = settings.child(p.note(self.t(
				"Прокси для сеанса можно задать в «Шаблоны → HTTP_PROXY».",
				"Set a session proxy in Templates → HTTP_PROXY.",
				"可在模板 → HTTP_PROXY 中设置会话代理。",
			)));
		}
		if matches!(tool, Tool::Pnpm | Tool::Npm) {
			settings = settings.child(p.note(self.t(
				"npm и pnpm по умолчанию читают один файл .npmrc.",
				"npm and pnpm share .npmrc by default.",
				"npm 和 pnpm 默认共用 .npmrc。",
			)));
		}
		if tool == Tool::Docker {
			let mixed = self.t(
				"HTTP и SOCKS5 на одном порту (mixed)",
				"HTTP and SOCKS5 on one port (mixed)",
				"同一端口使用 HTTP 和 SOCKS5 (mixed)",
			);
			settings = settings.child(
				row().child(div().flex_1().child(mixed)).child(
					Switch::new("docker-mixed")
						.accessibility_label(mixed)
						.checked(fields.docker_mixed)
						.color(rgb(TEAL))
						.disabled(locked)
						.on_change(cx.listener(move |this, v: &bool, _, cx| {
							this.clients.tools[idx].docker_mixed = *v;
							this.clients.invalidate();
							cx.notify();
						})),
				),
			);
			let note=self.t(
					"Для RUN и контейнеров. Пустой адрес демона означает default. Удалённой сборке нужен адрес, доступный из контейнера. Образы и FROM настраиваются на сервере.","For RUN and containers. Blank daemon means default. A remote build needs an address reachable from the container. Configure pulls and FROM on the server.","用于 RUN 和容器。守护进程留空表示 default。远程构建必须能从容器访问该地址。在服务器上配置拉取和 FROM。"
				);
			settings = settings
				.child(field(
					self.t("Docker daemon", "Docker daemon", "Docker 守护进程"),
					&fields.daemon,
				))
				.child(p.note(note));
		}
		if tool == Tool::Gradle {
			let note=self.t(
				"Init-скрипт для Gradle 7+ меняет Maven Central и Plugin Portal. Скачивание самого Gradle через Wrapper использует настройки прокси.","The Gradle 7+ init script targets Maven Central and Plugin Portal. The Wrapper download uses proxy settings.","Gradle 7+ 初始化脚本配置 Maven Central 和插件门户。Wrapper 下载使用代理设置。"
			);
			settings = settings.child(p.note(note));
		}
		let local = self.source_buttons(fields, tool, tool.mirror(), tool.proxy(), cx);
		let actions = row()
			.flex_wrap()
			.child(
				button(
					cx,
					"client-undo",
					self.t("Откат", "Undo", "撤销"),
					"undo-2",
					|this, w, cx| this.client_job(Job::Restore, w, cx),
				)
				.disabled(locked || !self.state.clients.backups.contains_key(&tool)),
			)
			.child(space())
			.child(
				button(
					cx,
					"client-probe",
					self.t("Проверить адреса", "Test addresses", "测试地址"),
					"globe",
					|this, w, cx| this.client_job(Job::Test, w, cx),
				)
				.disabled(locked),
			)
			.child(
				button(
					cx,
					"client-review",
					self.t("Просмотр изменений", "Review changes", "查看更改"),
					"file-text",
					|this, w, cx| this.client_job(Job::Preview, w, cx),
				)
				.primary()
				.disabled(locked),
			);
		column()
			.gap(px(14.))
			.child(modes)
			.child(tabs)
			.child(settings.child(local).child(actions))
			.child(self.current_settings())
			.child(paths)
	}
	fn proxy_fields(&self, mut settings: Div, fields: &Fields, exceptions: bool) -> Div {
		settings = settings.child(field(
			self.t("Адрес прокси", "Proxy URL", "代理地址"),
			&fields.proxy,
		));
		settings = settings
			.child(field(
				self.t("Логин прокси", "Proxy username", "代理用户名"),
				&fields.proxy_user,
			))
			.child(field(
				self.t("Пароль прокси", "Proxy password", "代理密码"),
				&fields.proxy_password,
			));
		if exceptions {
			settings = settings.child(field(
				self.t("Исключения", "Bypass", "例外"),
				&fields.exclude,
			));
		}
		settings
	}
	fn source_buttons(
		&self,
		fields: &Fields,
		tool: Tool,
		allow_mirror: bool,
		allow_proxy: bool,
		cx: &Context<Self>,
	) -> Div {
		let mut local = row().flex_wrap();
		for (i, entry) in self
			.state
			.listeners
			.iter()
			.filter(|l| l.enabled)
			.enumerate()
		{
			for (j, kind) in tools::protocols(&entry.kind).enumerate() {
				let mirror = kind == "mirror";
				let address = if mirror && allow_mirror {
					self.state.mirror.clone()
				} else {
					tools::local(kind, &entry.listen).map(|p| p.0)
				};
				let Some(mut url) = address else { continue };
				if !mirror
					&& (!allow_proxy
						|| kind == "socks5"
							&& !matches!(tool, Tool::Docker | Tool::Git | Tool::Pip | Tool::Gradle)
						|| kind == "https"
							&& matches!(tool, Tool::Maven | Tool::Gradle | Tool::Nuget))
				{
					continue;
				}
				if kind == "socks5" && tool == Tool::Gradle {
					url = url.replacen("socks5h://", "socks5://", 1);
				}
				let password = if mirror {
					fields.password.clone()
				} else {
					fields.proxy_password.clone()
				};
				let target = if mirror {
					fields.mirror.clone()
				} else {
					fields.proxy.clone()
				};
				local = local.child(
					button(
						cx,
						("client-local", i * 2 + j),
						format!("{} · {url}", entry.name),
						"",
						move |_, w, cx| {
							password.update(cx, |field, cx| field.set_value("", w, cx));
							target.update(cx, |field, cx| field.set_value(url.clone(), w, cx));
						},
					)
					.small(),
				);
			}
		}

		self.catalog_buttons(local, fields, tool, allow_mirror, allow_proxy, cx)
	}
}

#[derive(Clone, Copy)]
enum Job {
	Restore,
	Preview,
	Test,
	Version,
}

impl Desktop {
	fn templates(&self, index: usize, cx: &Context<Self>) -> Div {
		let p = self.colors;
		let panel = &self.clients;
		let (target, name) = TARGETS[index];
		let mut page = column().gap(px(14.));
		if !panel.output.is_empty() {
			let head = row().child(title(name)).child(space()).child(button(
				cx,
				"template-back",
				self.t("Назад", "Back", "返回"),
				"",
				|this, _, _| this.clients.output.clear(),
			));
			page=page.child(head).child(p.note(self.t(
				"Сверьте с текущими файлами сервера. Пароли в просмотре заменены. Скопировать или сохранить можно каждый фрагмент отдельно.",
				"Merge with existing server settings. Passwords are masked in previews. Copy or save each fragment separately.",
				"请与服务器现有配置合并。预览中隐藏密码。可分别复制或保存每个片段。"
			)));
			for (i, item) in panel.output.iter().enumerate() {
				let mut actions = row().child(column().flex_1().child(title(item.path.clone())));
				if item.private() {
					actions = actions.child(p.tag(self.t("Секрет", "Secret", "含密钥"), false));
				}
				for (save, label, icon) in [
					(false, self.t("Копировать", "Copy", "复制"), "copy"),
					(
						true,
						self.t("Сохранить как", "Save as", "另存为"),
						"folder-open",
					),
				] {
					actions=actions.child(button(cx,("template-export",i*2+usize::from(save)),label,icon,move |this,_,cx|{
						let file=&this.clients.output[i];
						if file.private(){
							let msg=this.t("В полном тексте есть пароль или его кодировка. Передавайте его только доверенным получателям. Ограничьте доступ к файлу.","The full text includes a password or encoded credentials. Share it only with trusted recipients and restrict file access.","完整内容包含密码或编码的凭据。请仅与可信方共享并限制文件访问权限。");
							this.ask(label,msg,Pending::Template(i,save));
						}else{
							this.export_template(i,save,cx);
						}
					}).small());
				}
				page = page.child(
					p.panel()
						.child(actions)
						.child(div().text_size(px(13.)).child(item.preview.clone())),
				);
			}
			return page;
		}
		let mut tabs = row().flex_wrap();
		for (i, (_, label)) in TARGETS.iter().enumerate() {
			tabs = tabs.child(
				button(cx, ("target", i), *label, "", move |this, w, cx| {
					this.clients.template = Some(i);
					this.clients
						.parameter
						.update(cx, |field, cx| field.set_value("", w, cx));
				})
				.small()
				.when(index == i, |b| b.primary()),
			);
		}
		let fields = &panel.source;
		let hint=match target{
			Target::Engine|Target::BuildKit=>self.t("Прозрачное зеркало требует доступа без пароля или отдельной настройки авторизации на сборщике. Docker Engine зеркалирует только Docker Hub.","Transparent pulls require passwordless access or separate builder authentication. Engine mirrors Docker Hub only.","透明拉取需要免密访问或单独配置构建器认证。Engine 仅镜像 Docker Hub。"),
			Target::Containerd|Target::K0s=>self.t("Фрагмент для containerd 2.x и отдельный hosts.toml на каждый реестр. Оригинальный реестр остаётся резервным.","For containerd 2.x with one hosts.toml per registry. The original registry remains a fallback.","适用于 containerd 2.x，每个仓库一个 hosts.toml。原仓库仍可回退。"),
			Target::Poetry=>self.t("Первая команда изменит pyproject.toml только при запуске в проекте. Вторую выполните для зеркала с паролем.","The first command edits pyproject.toml when run in your project. Run the second for password-protected mirrors.","在项目内运行第一条命令才会修改 pyproject.toml。需要密码时再运行第二条。"),
			Target::Environment=>self.t("Переменные прокси для текущего сеанса PowerShell или sh. Учитываются клиентами с поддержкой этих переменных.","Proxy variables for the current PowerShell or sh session, for clients that support them.","为支持代理变量的客户端生成当前 PowerShell 或 sh 会话的设置。"),
			Target::Debian|Target::Ubuntu|Target::Dnf|Target::Apk=>self.t("Сохраните компоненты и параметры проверки подписей из действующих репозиториев. Для APK нужен доступ без пароля.","Retain components and signature checks from your existing repositories. APK requires passwordless access.","保留现有软件源组件和签名校验。APK 需要免密访问。"),
			Target::Helm=>self.t("Имя из mirror.sources.helm. Helm читает пароль из стандартного ввода.","Enter a mirror.sources.helm name. Helm reads the password from stdin.","输入 mirror.sources.helm 名称。Helm 从标准输入读取密码。"),
			_=>self.t("Подготовка файлов без подключения к серверу. Проверьте адрес с целевого узла перед применением.","Files are generated offline. Check reachability from the target host before applying.","离线生成文件。应用前请在目标主机检查地址是否可达。"),
		};
		let mut card = p.panel().child(title(name)).child(p.note(hint));
		let mirror = target != Target::Environment;
		if mirror {
			card = card.child(field(
				self.t("Зеркало HTTPS", "HTTPS mirror", "HTTPS 镜像"),
				&fields.mirror,
			));
		}
		if target.credentials() {
			card = card.child(field(
				self.t("Пароль reader", "Reader password", "reader 密码"),
				&fields.password,
			));
		}
		if target.proxy() {
			card = self.proxy_fields(card, fields, true);
		}
		let arg = match target {
			Target::Helm | Target::Argo => {
				Some(self.t("Источник Helm", "Helm source", "Helm 软件源"))
			}
			Target::Debian => {
				Some(self.t("Выпуск (trixie)", "Release (trixie)", "发行版 (trixie)"))
			}
			Target::Ubuntu => Some(self.t("Выпуск (noble)", "Release (noble)", "发行版 (noble)")),
			Target::Apk => Some(self.t("Версия (3.24)", "Version (3.24)", "版本 (3.24)")),
			_ => None,
		};
		if let Some(label) = arg {
			card = card.child(field(label, &panel.parameter));
		}
		let local = self.source_buttons(fields, Tool::Npm, mirror, target.proxy(), cx);
		let build = button(
			cx,
			"generate-template",
			self.t("Подготовить", "Generate", "生成"),
			"file-text",
			move |this, _, cx| {
				let form = this.clients.source.form(cx);
				let param = this.clients.parameter.read(cx).value();
				match target.generate(&form, &param) {
					Ok(output) => this.clients.output = output,
					Err(e) => this.message = e.to_string(),
				}
			},
		);
		page.child(tabs).child(
			card.child(local)
				.child(row().child(space()).child(build.primary())),
		)
	}
	pub(super) fn export_template(&mut self, index: usize, save: bool, cx: &mut Context<Self>) {
		let Some(item) = self.clients.output.get(index) else {
			return;
		};
		if save {
			let file = item.path.rsplit('/').next().unwrap();
			let Some(path) = rfd::FileDialog::new().set_file_name(file).save_file() else {
				return;
			};
			self.message = match item.save(&path) {
				Ok(()) => self.t("Файл сохранён", "File saved", "文件已保存").into(),
				Err(e) => e.to_string(),
			};
		} else {
			cx.write_to_clipboard(ClipboardItem::new_string(item.content.clone()));
			self.message = self
				.t(
					"Скопировано в буфер обмена",
					"Copied to clipboard",
					"已复制",
				)
				.into();
		}
	}
}
