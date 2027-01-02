use super::*;
use gpui_kit::component::input::{Editor, InputEvent, Textarea, TextareaState};
use std::{
	io::{Read, Write},
	path::Path,
};

enum Control {
	Line(Entity<InputState>),
	Area(Entity<TextareaState>),
}

impl Control {
	fn value(&self, cx: &App) -> String {
		match self {
			Self::Line(v) => v.read(cx).value().to_string(),
			Self::Area(v) => v.read(cx).value().to_string(),
		}
	}
	fn set(&self, value: String, w: &mut Window, cx: &mut Context<Desktop>) {
		match self {
			Self::Line(v) => v.update(cx, |field, cx| field.set_value(value, w, cx)),
			Self::Area(v) => v.update(cx, |field, cx| field.set_value(value, w, cx)),
		}
	}
}

pub(super) struct Wizard {
	id: &'static str,
	title: &'static str,
	fields: Vec<(wizard::Field, Control)>,
	append: bool,
}

impl Wizard {
	fn values(&self, cx: &App) -> wizard::Values {
		self.fields
			.iter()
			.map(|(f, v)| (f.id.to_string(), v.value(cx)))
			.collect()
	}
}

pub(super) fn private_export(path: &Path, data: impl AsRef<[u8]>) -> std::io::Result<()> {
	let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
	file.write_all(data.as_ref())?;
	file.as_file().sync_all()?;
	file.persist(path)?;
	Ok(())
}

fn read_yaml(path: &Path) -> std::io::Result<String> {
	let file = std::fs::File::open(path)?;
	const LIMIT: u64 = 4 * 1024 * 1024;
	let mut body = String::new();
	file.take(LIMIT + 1).read_to_string(&mut body)?;
	if body.len() as u64 > LIMIT {
		return Err(std::io::Error::new(
			std::io::ErrorKind::InvalidData,
			"YAML > 4 MiB",
		));
	}
	Ok(body.trim_start_matches('\u{feff}').to_owned())
}

impl Desktop {
	pub(super) fn editor(
		value: &str,
		w: &mut Window,
		cx: &mut Context<Self>,
	) -> Entity<EditorState> {
		let editor = cx.new(|cx| {
			EditorState::new(w, cx)
				.language("yaml")
				.soft_wrap(false)
				.default_value(value.to_owned())
		});
		cx.observe(&editor, |_, _, cx| cx.notify()).detach();
		editor
	}

	pub(super) fn dirty(&self, cx: &App) -> bool {
		self.editor.read(cx).value().as_ref() != self.state.yaml
	}

	pub(super) fn save(&mut self, cx: &App) {
		self.accept_yaml(false, cx)
	}

	fn accept_yaml(&mut self, trial: bool, cx: &App) {
		let yaml = self.editor.read(cx).value().to_string();
		let external = if trial {
			wizard::external(&yaml)
		} else {
			wizard::external_profile(&yaml, &self.state.disabled)
		};
		let public = match external {
			Ok(addrs) => addrs,
			Err(e) => {
				self.message = e.to_string();
				return;
			}
		};
		let (title, text, action) = if trial {
			(
				self.t("Временный запуск", "Temporary run", "临时运行"),
				self.t(
					"Настройки будут действовать до перезапуска или отката. На диске останется прежний профиль.",
					"These settings are active until restart or rollback. The saved profile stays unchanged.",
					"临时配置有效至重启或回滚。已保存的配置不变。",
				),
				Command::Try(yaml),
			)
		} else {
			(self.t("Сохранить профиль?","Save profile?","保存配置文件？"),
				self.t("Конфигурация профиля будет заменена. Активные подключения на изменённых маршрутах могут прерваться.",
					"This replaces the saved configuration. Changes to live routes may interrupt connections.",
					"将替换已保存的配置。正在使用的路由如有变动，连接可能中断。"),Command::Save(yaml))
		};
		let detach = !trial && self.state.subscription.is_some();
		let text = if detach {
			let note = self.t(
				"Ручное сохранение отключит подписку для этого профиля.",
				"Saving manually will unsubscribe this profile.",
				"手动保存将取消此配置文件的订阅。",
			);
			format!("{text}\n\n{note}")
		} else {
			text.to_owned()
		};
		if !public.is_empty() {
			let warning=self.t("Эти порты могут быть доступны другим устройствам. Проверьте авторизацию и сетевые ограничения.",
				"Other devices may access these ports. Check authentication and network restrictions.",
				"其他设备可能访问这些端口。请检查身份验证和网络限制。");
			let list = public
				.iter()
				.take(6)
				.cloned()
				.collect::<Vec<_>>()
				.join(", ");
			let remaining = if public.len() > 6 {
				format!("  +{}", public.len() - 6)
			} else {
				String::new()
			};
			self.ask(
				title,
				format!("{text}\n\n{warning}\n{list}{remaining}"),
				Pending::Run(action),
			);
		} else if detach
			|| trial
			|| self.state.running
			|| !self.state.yaml.is_empty() && self.dirty(cx)
		{
			self.ask(title, text, Pending::Run(action));
		} else {
			self.send(action);
		}
	}

	pub(super) fn open_file(&mut self, w: &mut Window, cx: &mut Context<Self>) {
		if self.dirty(cx) {
			self.ask(
				self.t("Открыть файл?", "Open file?", "打开文件？"),
				self.t(
					"Файл заменит несохранённый черновик.",
					"This replaces the unsaved draft.",
					"将替换未保存的草稿。",
				),
				Pending::Import,
			);
		} else {
			self.import_yaml(w, cx)
		}
	}
	pub(super) fn import_yaml(&mut self, w: &mut Window, cx: &mut Context<Self>) {
		let Some(path) = rfd::FileDialog::new()
			.add_filter("YAML", &["yaml", "yml"])
			.pick_file()
		else {
			return;
		};
		match read_yaml(&path) {
			Ok(text) => {
				self.editor = Self::editor(&text, w, cx);
				self.go(Page::Yaml, w, cx);
				self.message = self
					.t(
						"Файл загружен в редактор. Проверьте конфигурацию перед сохранением.",
						"File opened. Check the configuration before saving.",
						"文件已打开。请在保存前检查配置。",
					)
					.into();
			}
			Err(e) => self.message = e.to_string(),
		}
	}
	fn confirm_export(&mut self) {
		self.ask(self.t("Экспортировать сохранённый профиль?","Export saved profile?","导出已保存的配置？"),
			self.t("YAML сохранится в открытом виде, включая пароли, токены и встроенные ключи. Ключи из внешних файлов останутся ссылками.",
			"The exported YAML will contain plaintext passwords, tokens and inline keys. External key files remain references.",
			"导出的 YAML 包含明文密码、令牌和内嵌密钥。外部密钥文件将保留为路径。"),Pending::Export);
	}
	pub(super) fn export_yaml(&mut self) {
		let Some(path) = rfd::FileDialog::new()
			.add_filter("YAML", &["yaml", "yml"])
			.set_file_name("retriever.yaml")
			.save_file()
		else {
			return;
		};
		self.message = match private_export(&path, &self.state.yaml) {
			Ok(()) => format!(
				"{} · {}",
				self.t("Профиль сохранён", "Profile exported", "已导出配置"),
				path.display()
			),
			Err(e) => e.to_string(),
		};
	}
	pub(super) fn yaml(&self, w: &Window, cx: &Context<Self>) -> Div {
		let p = self.colors;
		let text = self.editor.read(cx).value();
		let locked = self.state.busy || text.trim().is_empty();
		let dirty = self.dirty(cx);
		let h = (f32::from(w.bounds().size.height) - 330.).max(230.);
		p.panel()
			.child(row().flex_wrap().child(title(self.state.profile.clone()).flex_1().truncate())
				.when(dirty,|s|s.child(p.tag(self.t("Черновик","Draft","草稿"),true)))
				.child(button(cx,"yaml-import",self.t("Импорт","Import","导入"),"folder-open",Self::open_file))
				.child(button(cx,"yaml-export",self.t("Экспорт профиля","Export profile","导出配置"),"arrow-up",|this,_,_|this.confirm_export()).disabled(self.state.yaml.is_empty())))
			.child(Editor::new(&self.editor).h(px(h)).aria_label("YAML"))
			.child(row().flex_wrap()
				.child(button(cx,"yaml-cancel",self.t("Сбросить","Discard","放弃更改"),"undo-2",|this,_,_|{
					this.ask(this.t("Удалить черновик?","Discard draft?","放弃草稿？"),
						this.t("В редактор вернётся сохранённая конфигурация.","The saved configuration will be restored in the editor.","编辑器将恢复已保存的配置。"),Pending::Discard);
				}).disabled(!dirty || self.state.busy))
				.child(space())
				.child(button(cx,"yaml-check",self.t("Проверить","Validate","检查"),"circle-check",|this,_,cx|{
					this.send(Command::Check(this.editor.read(cx).value().to_string()));
				}).disabled(locked))
				.child(button(cx,"yaml-try",self.t("Пробный запуск","Try in memory","试运行"),"play",|this,_,cx|{
					this.accept_yaml(true,cx)
				}).disabled(locked || self.state.options.vpn)
				.when(self.state.options.vpn, |b| b.tooltip(self.t(
					"Пробный запуск недоступен в режиме VPN",
					"Trial runs are unavailable in VPN mode",
					"VPN 模式下无法试运行",
				))))
				.child(button(cx,"yaml-save",self.t("Сохранить","Save","保存"),"check",|this,_,cx|this.save(cx)).primary().disabled(locked)))
			.child(p.note(self.t("Проверка не запускает службы. Чтобы сохранить изменения и продолжить, используйте кнопку «Сохранить».",
				"Validate checks the configuration without starting services. Save writes changes to the profile.",
				"检查配置时不会启动服务。点击保存可将更改写入配置文件。")))
	}

	pub(super) fn leave_profile(&mut self, heading: &str, action: Command, cx: &App) {
		if self.dirty(cx) || self.state.running {
			let warning = if self.dirty(cx) {
				self.t(
					"Черновик YAML останется в памяти до выхода. Активные подключения могут прерваться.",
					"The YAML draft stays in memory until you quit. Active connections may close.",
					"YAML 草稿将保留在内存中，直到退出程序。活跃连接可能中断。",
				)
			} else {
				self.t(
					"Активные подключения могут прерваться.",
					"Active connections may be interrupted.",
					"活跃连接可能中断。",
				)
			};
			self.ask(heading, warning, Pending::Run(action));
		} else {
			self.send(action);
		}
	}

	pub(super) fn profiles(&self, cx: &Context<Self>) -> Div {
		if let Some(index) = self.web {
			return self.web_access(index, cx);
		}
		let p = self.colors;
		let mut list = p.panel().child(title(self.t(
			"Сохранённые профили",
			"Saved profiles",
			"已保存的配置文件",
		)));
		for (i, name) in self.state.profiles.iter().cloned().enumerate() {
			let current = name == self.state.profile;
			let mut line = p
				.line()
				.child(icon("folder").size(px(16.)).text_color(rgb(p.hint)))
				.child(div().flex_1().truncate().child(name.clone()));
			if current {
				line = line
					.child(p.tag(self.t("Выбран", "Selected", "当前"), true))
					.child(
						button(cx, "open-editor", "YAML", "file-text", |this, w, cx| {
							this.go(Page::Yaml, w, cx)
						})
						.small(),
					)
					.child(
						tool(
							cx,
							"export",
							self.t("Экспорт", "Export", "导出"),
							"arrow-up",
							|this, _, _| this.confirm_export(),
						)
						.disabled(self.state.yaml.is_empty()),
					)
					.child(
						button(
							cx,
							"delete",
							self.t("Удалить", "Delete", "删除"),
							"",
							|this, _, _| {
								this.ask(
									format!(
										"{} · {}",
										this.t(
											"Удалить профиль?",
											"Delete profile?",
											"删除配置文件？"
										),
										this.state.profile
									),
									this.t(
										"Конфигурация и черновик будут удалены. Соединения закроются.",
										"This removes the configuration and its draft and closes active connections.",
										"配置和草稿将被删除，连接将关闭。",
									),
									Pending::Run(Command::Delete),
								);
							},
						)
						.small()
						.disabled(self.state.busy),
					);
			} else {
				line = line.child(
					button(
						cx,
						("profile", i),
						self.t("Выбрать", "Select", "选择"),
						"arrow-right",
						move |this, _, cx| {
							this.leave_profile(
								this.t("Сменить профиль?", "Switch profiles?", "切换配置文件？"),
								Command::Select(name.clone()),
								cx,
							);
						},
					)
					.small()
					.disabled(self.state.busy),
				);
			}
			list = list.child(line);
			if current && !self.state.web_inputs.is_empty() {
				list = list.child(self.access_buttons(cx));
			}
		}
		if let Some(host) = &self.state.subscription {
			list = list.child(self.subscription(host, cx));
		}
		column()
			.gap(px(14.))
			.child(list)
			.child(self.transfer_panel(cx))
			.child(
				p.panel()
					.child(title(self.t(
						"Новый профиль",
						"New profile",
						"新建配置文件",
					)))
					.child(p.note(self.t("Название профиля", "Profile name", "配置文件名称")))
					.child(Input::new(&self.name))
					.child(
						row()
							.flex_wrap()
							.child(
								button(
									cx,
									"create",
									self.t("Создать", "Create", "创建"),
									"plus",
									|this, _, cx| {
										let name = this.name.read(cx).value().to_string();
										this.leave_profile(
											this.t(
												"Создать и выбрать профиль?",
												"Create and switch?",
												"创建并切换配置文件？",
											),
											Command::Create(name),
											cx,
										);
									},
								)
								.disabled(self.state.busy)
								.primary(),
							)
							.child(
								button(
									cx,
									"duplicate",
									self.t(
										"Дублировать текущий",
										"Duplicate current",
										"复制当前配置",
									),
									"copy",
									|this, _, cx| {
										let name = this.name.read(cx).value().to_string();
										this.leave_profile(
											this.t(
												"Открыть копию профиля?",
												"Switch to copy?",
												"切换到副本？",
											),
											Command::Duplicate(name),
											cx,
										);
									},
								)
								.disabled(self.state.busy),
							),
					),
			)
	}

	fn choose(
		&mut self,
		id: &'static str,
		label: &'static str,
		w: &mut Window,
		cx: &mut Context<Self>,
	) {
		let append = !self.editor.read(cx).value().trim().is_empty();
		let fields = wizard::fields(id, &self.preferences.options.language)
			.into_iter()
			.map(|field| {
				let initial = if append && field.id == "route" {
					"existing"
				} else {
					&field.default
				};
				let value = if wizard::multiline(field.id) {
					Control::Area(preferences::lines_input(field.placeholder, initial, w, cx))
				} else {
					let input = input(field.placeholder, initial, w, cx);
					if wizard::is_file(field.id) {
						cx.subscribe_in(&input, w, |this, source, event: &InputEvent, _, cx| {
							if matches!(event, InputEvent::Change)
								&& let Err(e) = wizard::check_path(&source.read(cx).value())
							{
								this.message = e.to_string();
								cx.notify();
							}
						})
						.detach();
					}
					Control::Line(input)
				};
				(field, value)
			})
			.collect();
		self.wizard = Some(Wizard {
			id,
			title: label,
			fields,
			append,
		});
	}

	pub(super) fn build(&mut self, w: &mut Window, cx: &mut Context<Self>) {
		let Some(form) = self.wizard.as_ref() else {
			return;
		};
		let values = form.values(cx);
		if wizard::auto_host(&values) {
			self.fetch_key(w, cx, Some(values));
			return;
		}
		self.finish(values, w, cx);
	}

	fn finish(&mut self, values: wizard::Values, w: &mut Window, cx: &mut Context<Self>) {
		let Some(form) = self.wizard.as_ref() else {
			return;
		};
		let current = self.editor.read(cx).value();
		let draft = if form.append {
			wizard::build_profile(form.id, &values, &current, &self.state.disabled)
		} else {
			wizard::build(form.id, &values, "")
		};
		match draft {
			Ok(yaml) => {
				self.editor = Self::editor(&yaml, w, cx);
				self.wizard = None;
				self.go(Page::Yaml, w, cx);
				self.message = self
					.t(
						"Конфигурация готова. Проверьте её и сохраните или запустите временно.",
						"Configuration ready. Validate it, then save or try it in memory.",
						"配置已生成。请先检查，再保存或试运行。",
					)
					.into();
			}
			Err(e) => self.message = e.to_string(),
		}
	}

	fn host(&self, cx: &App) -> Option<(String, u16)> {
		let form = self.wizard.as_ref()?;
		let read = |id: &str| {
			form.fields
				.iter()
				.find(|(f, _)| f.id == id)
				.map(|(_, v)| v.value(cx).trim().to_owned())
		};
		if read("trustMode")? != "first"
			&& (read("trustMode")? != "pin" || !read("serverHostKey")?.is_empty())
		{
			return None;
		}
		Some((
			read("host")?.trim_matches(['[', ']']).into(),
			read("port")?.parse().ok()?,
		))
	}

	pub(super) fn trust(
		&mut self,
		host: &str,
		port: u16,
		key: String,
		w: &mut Window,
		cx: &mut Context<Self>,
	) {
		if self.host(cx) == Some((host.into(), port))
			&& let Some(form) = self.wizard.as_ref()
			&& let Some((_, input)) = form.fields.iter().find(|(f, _)| f.id == "serverHostKey")
		{
			input.set(key, w, cx);
		}
	}

	fn inspect(&mut self, w: &mut Window, cx: &mut Context<Self>) {
		self.fetch_key(w, cx, None);
	}

	fn fetch_key(
		&mut self,
		w: &mut Window,
		cx: &mut Context<Self>,
		snapshot: Option<wizard::Values>,
	) {
		let Some((host, port)) = self
			.host(cx)
			.filter(|(host, port)| !host.is_empty() && *port != 0)
		else {
			self.message=self.t(
				"Укажите хост и порт. Сверка предназначена для первого подключения с пустыми полями knownHosts и serverHostKey.",
				"Enter a host and port. Leave knownHosts and serverHostKey empty for the first connection.",
				"请输入主机和端口。首次连接时将 knownHosts 和 serverHostKey 留空。"
			).into();
			return;
		};
		let original = self.wizard.as_ref().map(|f| f.append);
		let address = host.clone();
		let request =
			tokio::spawn(async move { retriever_core::engine::inspect_host(&address, port).await });
		self.message = self
			.t(
				"Запрашиваю ключ сервера…",
				"Requesting the server key…",
				"正在获取服务器密钥…",
			)
			.into();
		cx.spawn_in(w, async move |view, cx| {
			let response = request.await;
			let _ = cx.update(|w, cx| view.update(cx, |this, cx| {
				if this.page != Page::Setup || this.question.is_some() || this.host(cx)!=Some((host.clone(),port)){return;}
				this.message.clear();
				match response {
					Ok(Ok((digest,key))) => {
						if let Some(mut values) = snapshot {
							if this.wizard.as_ref().is_some_and(|f|Some(f.append)==original && f.values(cx)==values) {
								values.insert("serverHostKey".into(),key);
								this.finish(values,w,cx);
							}
						} else {
							let tip=this.t(
								"Сверьте отпечаток с владельцем сервера по независимому каналу. После подтверждения ключ будет добавлен в этот профиль.",
								"Check the fingerprint independently with the server owner. Confirm to pin this key in this profile.",
								"请通过独立渠道与管理员核对指纹，确认后密钥将固定在此配置中。"
							);
							this.ask(format!("{host}:{port}"),format!("{digest}\n{tip}"),Pending::Trust(host,port,key));
						}
					}
					Ok(Err(e))=>this.message=e.to_string(),
					Err(e)=>this.message=e.to_string(),
				}
				cx.notify();
			}));
		}).detach();
	}
	fn read_ssh(&mut self, w: &mut Window, cx: &mut Context<Self>) {
		let Some(form) = self.wizard.as_ref() else {
			return;
		};
		let Some((_, host)) = form.fields.iter().find(|(f, _)| f.id == "host") else {
			return;
		};
		match wizard::import(&host.value(cx)) {
			Ok(values) => {
				for (field, entity) in &form.fields {
					let value = match field.id {
						"host" | "port" | "username" | "privateKey" => {
							values.get(field.id).map(String::as_str).unwrap_or_default()
						}
						"keyMode" => "file",
						"trustMode" => "first",
						"privateKeyContent" | "knownHostsContent" => "",
						"privateKeyPassphrase" | "serverHostKey" | "knownHosts" => "",
						_ => continue,
					};
					entity.set(value.to_owned(), w, cx);
				}
				self.message = self
					.t(
						"Сверьте хост, пользователя, порт и ключ. Остальные директивы SSH не импортируются.",
						"Check the host, user, port and key. Other SSH directives are not imported.",
						"请确认主机、用户、端口和密钥。其他 SSH 指令未导入。",
					)
					.into();
			}
			Err(e) => self.message = e.to_string(),
		}
	}
	fn form(&self, form: &Wizard, cx: &Context<Self>) -> Div {
		let p = self.colors;
		let mut card = p.panel().child(
			row().child(title(form.title)).child(space()).child(
				button(
					cx,
					"return",
					self.t("Назад", "Back", "返回"),
					"arrow-left",
					|this, _, _| this.wizard = None,
				)
				.ghost(),
			),
		);
		if !self.editor.read(cx).value().trim().is_empty() {
			card = card.child(
				row()
					.flex_wrap()
					.child(p.note(self.t("Конфигурация", "Configuration", "配置")))
					.child(
						button(
							cx,
							"append",
							self.t("Дополнить черновик", "Extend draft", "添加到草稿"),
							"plus",
							|this, _, _| {
								if let Some(form) = &mut this.wizard {
									form.append = true
								}
							},
						)
						.small()
						.when(form.append, |b| b.primary()),
					)
					.child(
						button(
							cx,
							"replace",
							self.t("Создать заново", "Start fresh", "重新创建"),
							"",
							|this, _, _| {
								if let Some(form) = &mut this.wizard {
									form.append = false
								}
							},
						)
						.small()
						.when(!form.append, |b| b.primary()),
					),
			);
		}
		let read = |id: &str| {
			form.fields
				.iter()
				.find(|(f, _)| f.id == id)
				.map(|(_, v)| v.value(cx))
				.unwrap_or_default()
		};
		if form.id == "telegramWeb" {
			card=card.gap(px(10.)).child(p.note(self.t(
				"Для генерации ключа оставьте секрет пустым. Дополнительные ключи задаются в YAML. После сохранения ссылки и QR доступны в «Профили → Доступы Telegram WEB».",
				"Leave the secret blank to generate a key. Add more keys in YAML. After saving, open Profiles → Telegram WEB access for links and QR codes.",
				"密钥留空即可自动生成。在 YAML 中添加更多密钥。保存后在「配置文件 → Telegram WEB 访问管理」查看链接和二维码。",
			)));
		}
		if form.id == "telegram" {
			card = card.child(p.note(self.t(
				"Указанные администраторы смогут управлять службами и получать конфигурацию с секретами.",
				"These admins can control services and receive the configuration with its secrets.",
				"这些管理员可以控制服务并获取包含敏感信息的配置。",
			)));
		}
		for (i, (field, value)) in form.fields.iter().enumerate() {
			if !wizard::visible(field.id, read) {
				continue;
			}
			if form.append
				&& (field.id == "via" || field.id == "name" && read("reuse") == "existing")
			{
				let names = self
					.state
					.stats
					.upstreams
					.iter()
					.map(|u| u.name.as_str())
					.collect::<Vec<_>>()
					.join(", ");
				if !names.is_empty() {
					card = card.child(p.note(format!(
						"{} · {names}",
						self.t("Выходы профиля", "Saved upstreams", "已有出口")
					)));
				}
			}
			let mut entry = row().child(div().w(px(204.)).child(field.label));
			let lang =
				retriever_core::language::Language::parse(&self.preferences.options.language)
					.unwrap_or_default();
			let hint = lang.sync_scope(|| wizard::hint(field.id));
			if !hint.is_empty() && (field.id != "trustMode" || read("trustMode") == "first") {
				card = card.child(p.note(hint));
			}
			let Control::Line(value) = value else {
				if let Control::Area(area) = value {
					card = card.child(
						entry.child(
							div()
								.flex_1()
								.child(Textarea::new(area).aria_label(field.label).h(px(106.))),
						),
					);
					card = card.child(p.note(self.t(
						"Текст сохранится в YAML без шифрования.",
						"Text will be saved in plain YAML.",
						"文本将以明文保存到 YAML。",
					)));
				}
				continue;
			};
			if wizard::is_address(field.id) {
				let mut options = row().flex_wrap().flex_1();
				for (j, ip) in ["127.0.0.1", "0.0.0.0", ""].into_iter().enumerate() {
					let current = value.read(cx).value();
					let manual = !matches!(current.as_ref(), "127.0.0.1" | "0.0.0.0");
					let selected = if ip.is_empty() {
						manual
					} else {
						current.as_ref() == ip
					};
					let control = value.clone();
					let label = if ip.is_empty() {
						self.t("Ручной ввод", "Manual input", "手动输入")
					} else {
						ip
					};
					options = options.child(
						button(
							cx,
							format!("address-{i}-{j}"),
							label,
							"",
							move |_, w, cx| {
								if !selected {
									control.update(cx, |field, cx| field.set_value(ip, w, cx));
								}
								if ip.is_empty() {
									control.update(cx, |field, cx| field.focus(w, cx));
								}
							},
						)
						.small()
						.when(selected, |b| b.primary()),
					);
				}
				card = card.child(entry.child(options));
				if !matches!(value.read(cx).value().as_ref(), "127.0.0.1" | "0.0.0.0") {
					card = card.child(Input::new(value).aria_label(field.label));
				}
				continue;
			}
			if field.choices.is_empty() {
				entry = entry.child(
					div()
						.flex_1()
						.child(Input::new(value).aria_label(field.label)),
				);
				if field.id == "serverHostKey" {
					entry = entry.child(button(
						cx,
						"fingerprint",
						self.t("Сверить отпечаток", "Verify fingerprint", "核对指纹"),
						"circle-check",
						Self::inspect,
					));
				}
				if field.id == "host" {
					entry = entry.child(
						button(
							cx,
							"ssh-import",
							self.t("Импорт Host", "Import host", "导入主机"),
							"folder-open",
							Self::read_ssh,
						)
						.tooltip(self.t(
							"Введите имя Host из ~/.ssh/config",
							"Enter a Host alias from ~/.ssh/config",
							"请输入 ~/.ssh/config 中的主机别名",
						)),
					);
				}
				if wizard::is_file(field.id) || field.id == "directory" {
					let directory = field.id == "directory";
					let value = value.clone();
					entry = entry.child(tool(
						cx,
						("path", i),
						if directory {
							self.t("Выбрать каталог", "Choose directory", "选择目录")
						} else {
							self.t("Выбрать файл", "Choose file", "选择文件")
						},
						"folder-open",
						move |_, w, cx| {
							let dialog = rfd::FileDialog::new();
							if let Some(path) = if directory {
								dialog.pick_folder()
							} else {
								dialog.pick_file()
							} {
								value.update(cx, |field, cx| {
									field.set_value(path.display().to_string(), w, cx)
								});
							}
						},
					));
				}
			} else {
				let mut choices = row().flex_wrap().flex_1();
				for (j, choice) in field.choices.iter().copied().enumerate() {
					let selected = value.read(cx).value().as_ref() == choice;
					let field = value.clone();
					choices = choices.child(
						button(
							cx,
							format!("choice-{i}-{j}"),
							match choice {
								"auto" => self.t(
									"Автоматически (ACME)",
									"Automatic (ACME)",
									"自动 (ACME)",
								),
								"manual" => self.t("Свои файлы", "Certificate files", "证书文件"),
								"theme" => self.t("Встроенный", "Built-in", "内置"),
								"directory" => {
									self.t("Свой каталог", "Custom directory", "自定义目录")
								}
								"direct" => self.t("Напрямую", "Direct", "直连"),
								"ssh" => self.t("Новый SSH", "New SSH", "新建 SSH"),
								"existing" if form.id == "telegramWeb" => {
									self.t("Из профиля", "From profile", "已有出口")
								}
								"default" => self.t("По умолчанию", "Defaults", "默认"),
								"custom" => self.t("Задать вручную", "Custom", "自定义"),
								"https-lanes" => self.t(
									"HTTPS · раздельные потоки",
									"HTTPS · per stream",
									"HTTPS · 独立流",
								),
								"https" if form.id == "telegramWeb" => self.t(
									"HTTPS · общая очередь",
									"HTTPS · shared queue",
									"HTTPS · 共享队列",
								),
								"ceramics" => self.t("Керамика", "Ceramics", "陶瓷"),
								"timber" => self.t("Древесина", "Timber", "木材"),
								"aggregates" => self.t("Песок и щебень", "Aggregates", "砂石"),
								"native-plants" => self.t("Растения", "Plants", "园艺"),
								"architectural-photo" => {
									self.t("Фотография", "Photography", "摄影")
								}
								"new" => self.t("Новый", "New", "新建"),
								"existing" => self.t("Существующий", "Existing", "现有"),
								"file" | "text" | "agent" | "first" | "pin" | "hostsFile"
								| "hostsText" => lang.sync_scope(|| wizard::choice(choice)),
								"vless" => "VLESS TLS",
								"socks5" => "SOCKS5",
								"mixed" => "SOCKS5 + HTTP",
								"http" => "HTTP",
								"https" => "HTTPS",
								_ => choice,
							},
							"",
							move |_, w, cx| {
								field.update(cx, |field, cx| field.set_value(choice, w, cx));
							},
						)
						.small()
						.when(selected, |b| b.primary()),
					);
				}
				entry = entry.child(choices);
			}
			card = card.child(entry);
		}
		card.child(
			row().justify_end().child(
				button(
					cx,
					"build",
					self.t("Открыть в редакторе", "Review YAML", "打开编辑器"),
					"arrow-right",
					|this, w, cx| {
						if this.dirty(cx) && this.wizard.as_ref().is_some_and(|f| !f.append) {
							this.ask(
								this.t("Заменить черновик?", "Replace draft?", "替换草稿？"),
								this.t(
									"Несохранённый YAML будет заменён.",
									"This replaces the unsaved YAML.",
									"未保存的 YAML 将被替换。",
								),
								Pending::Build,
							);
						} else {
							this.build(w, cx)
						}
					},
				)
				.primary()
				.disabled(self.state.busy),
			),
		)
	}

	pub(super) fn setup(&self, cx: &Context<Self>) -> Div {
		if let Some(form) = &self.wizard {
			return self.form(form, cx);
		}
		let p = self.colors;
		let empty = self.state.yaml.is_empty();
		let mut screen = column().gap(px(13.)).child(
			row()
				.flex_wrap()
				.child(
					column()
						.flex_1()
						.gap(px(3.))
						.child(
							title(if empty {
								self.t("Что настроить?", "What do you need?", "需要设置什么？")
							} else {
								self.t("Добавить подключение", "Add a connection", "添加连接")
							})
							.text_size(px(20.)),
						)
						.child(p.note(self.t(
							"Мастер подготовит YAML для проверки.",
							"Review the resulting YAML before saving.",
							"保存前可检查生成的 YAML。",
						))),
				)
				.child(button(
					cx,
					"import",
					self.t("Импорт YAML", "Import YAML", "导入 YAML"),
					"folder-open",
					Self::open_file,
				)),
		);
		for (r, presets) in wizard::presets(&self.preferences.options.language)
			.chunks(2)
			.enumerate()
		{
			let mut cards = row().items_stretch().gap(px(13.));
			for (col, preset) in presets.iter().enumerate() {
				let glyph = match preset.id {
					"mirror" | "registry" => "inbox",
					"dns" | "smartDns" | "smartdns" | "telegramWeb" => "globe",
					"ssh" | "server" | "reverse" => "hard-drive",
					"telegram" => "bot",
					"tunnel" | "forward" => "arrow-right",
					_ => "network",
				};
				let id = preset.id;
				let text = preset.title;
				cards = cards.child(
					p.panel()
						.flex_1()
						.gap(px(8.))
						.id(("preset", r * 2 + col))
						.role(Role::Button)
						.aria_label(text)
						.aria_description(preset.description)
						.cursor_pointer()
						.hover(move |s| s.border_color(rgb(p.accent)))
						.on_click(cx.listener(move |this, _, w, cx| {
							this.choose(id, text, w, cx);
							cx.notify()
						}))
						.child(
							row()
								.child(icon(glyph).size(px(18.)).text_color(rgb(p.accent)))
								.child(title(text).flex_1())
								.child(icon("chevron-right").size(px(16.)).text_color(rgb(p.hint))),
						)
						.child(p.note(preset.description)),
				);
			}
			if presets.len() == 1 {
				cards = cards.child(space());
			}
			screen = screen.child(cards);
		}
		screen
	}
}

#[cfg(test)]
mod tests {
	use super::{private_export, read_yaml};

	#[test]
	fn yaml_highlighting_survives_edits_in_all_languages() {
		use gpui_kit::component::{
			highlighter::{HighlightTheme, SyntaxHighlighter},
			input::Rope,
		};
		let mut editor = SyntaxHighlighter::new("yaml");
		for text in ["# Выход", "# Upstream", "# 上游"] {
			let yaml = format!("{text}\nupstreams:\n  - type: direct\n");
			assert!(editor.update(None, &Rope::from(yaml.as_str()), None));
			let tree = editor.tree().expect("YAML grammar");
			assert!(!tree.root_node().has_error());
			assert_eq!(tree.root_node().end_byte(), yaml.len());
			for theme in [
				HighlightTheme::default_dark(),
				HighlightTheme::default_light(),
			] {
				let styles = editor.styles(&(0..yaml.len()), theme.as_ref());
				assert!(styles.len() > 1);
				assert!(
					styles
						.iter()
						.all(|(range, _)| yaml.get(range.clone()).is_some())
				);
			}
		}
	}

	#[test]
	fn private_export_preserves_binary_images() {
		let dir = tempfile::tempdir().unwrap();
		let path = dir.path().join("connection.png");
		let bytes = b"\x89PNG\r\n\x1a\n\x00\xff";
		private_export(&path, bytes).unwrap();
		assert_eq!(std::fs::read(path).unwrap(), bytes);
	}

	#[test]
	fn exported_profile_round_trip_and_utf8_bom() {
		let dir = tempfile::tempdir().unwrap();
		let path = dir.path().join("test.yaml");
		let text = "socks: {listen: '127.0.0.1:1080'}\n";
		private_export(&path, text).unwrap();
		assert_eq!(read_yaml(&path).unwrap(), text);
		#[cfg(unix)]
		{
			use std::os::unix::fs::PermissionsExt;
			assert_eq!(
				std::fs::metadata(&path).unwrap().permissions().mode() & 0o077,
				0
			);
		}
		private_export(&path, format!("\u{feff}{text}")).unwrap();
		assert_eq!(read_yaml(&path).unwrap(), text);
	}
}
