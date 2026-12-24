use super::*;
use crate::clients::hub::{Connection, Snapshot, choice};
use gpui_kit::component::input::InputEvent;
use retriever_core::catalog::Kind;

pub(super) struct HubPanel {
	pub open: bool,
	url: Entity<InputState>,
	token: Entity<InputState>,
	ca: Entity<InputState>,
	current: Option<Snapshot>,
	previous: Option<Snapshot>,
	loading: bool,
}

impl HubPanel {
	pub fn new(state: &State, w: &mut Window, cx: &mut Context<Desktop>) -> Self {
		let previous = state.clients.hub.clone();
		let fields = previous
			.as_ref()
			.map(|s| &s.connection)
			.cloned()
			.unwrap_or_default();
		let url = input("https://hub.example.org:9200", &fields.url, false, w, cx);
		let token = input("", &fields.token, true, w, cx);
		let ca = input("PEM", &fields.ca_file, false, w, cx);
		for entry in [&url, &token, &ca] {
			let clear = entry == &url;
			cx.subscribe_in(entry, w, move |this, _, event: &InputEvent, w, cx| {
				if matches!(event, InputEvent::Change) {
					let hub = &mut this.clients.hub;
					hub.current = None;
					if clear {
						hub.token.update(cx, |field, cx| field.set_value("", w, cx));
					}
					cx.notify()
				}
			})
			.detach();
		}
		Self {
			open: false,
			url,
			token,
			ca,
			previous,
			current: None,
			loading: false,
		}
	}

	fn connection(&self, cx: &App) -> Connection {
		Connection {
			url: self.url.read(cx).value().trim().into(),
			token: self.token.read(cx).value().to_string(),
			ca_file: self.ca.read(cx).value().trim().into(),
		}
	}
}

impl Desktop {
	fn fetch_services(&mut self, w: &mut Window, cx: &mut Context<Self>) {
		let hub = &mut self.clients.hub;
		if hub.loading {
			return;
		}
		hub.loading = true;
		let connection = hub.connection(cx);
		if let Some(last) = hub.current.take() {
			hub.previous = Some(last);
		}
		let requested = connection.clone();
		let input = hub.url.clone();
		let task = tokio::spawn(async move { requested.fetch().await });
		cx.spawn_in(w, async move |view, cx| {
			let response = task.await;
			let _ = cx.update(|_, cx| {
				view.update(cx, |this, cx| {
					let hub = &mut this.clients.hub;
					if input != hub.url {
						return;
					}
					hub.loading = false;
					if connection == hub.connection(cx) {
						match response {
							Ok(Ok(snapshot)) => hub.current = Some(snapshot),
							Ok(Err(e)) => this.message = e.to_string(),
							Err(_) => {
								this.message = this
									.t("Ошибка запроса к Hub", "Hub request failed", "Hub 请求失败")
									.into()
							}
						}
					}
					cx.notify();
				})
			});
		})
		.detach();
	}

	pub(super) fn service_catalog(&self, cx: &Context<Self>) -> Div {
		let p = self.colors;
		let hub = &self.clients.hub;
		let locked = hub.loading || self.state.busy;
		let help = self.t(
			"Укажите токен чтения каталога. Agent не требуется. Запрос отправляется только по кнопке. Выбирайте полученные адреса в клиентах и шаблонах.",
			"Enter a catalog reader token. No Agent is required. Fetch on demand, then choose addresses in Clients and Templates.",
			"输入目录读取令牌，无需 Agent。按需获取地址，然后在客户端和模板中选择。",
		);
		let browse = button(
			cx,
			"hub-browse",
			self.t("Обзор", "Browse", "浏览"),
			"folder-open",
			|this, w, cx| {
				if let Some(path) = rfd::FileDialog::new().pick_file() {
					let hub = &mut this.clients.hub;
					hub.current = None;
					hub.ca.update(cx, |field, cx| {
						field.set_value(path.display().to_string(), w, cx)
					});
				}
			},
		);
		let mut card = p
			.panel()
			.child(title(self.t("Каталог Hub", "Hub catalog", "Hub 目录")))
			.child(p.note(help))
			.child(field(self.t("Адрес Hub", "Hub URL", "Hub 地址"), &hub.url))
			.child(field(
				self.t("Токен каталога", "Catalog token", "目录令牌"),
				&hub.token,
			))
			.child(
				field(
					self.t(
						"Свой CA (необяз.)",
						"Custom CA (optional)",
						"自定义 CA（可选）",
					),
					&hub.ca,
				)
				.child(browse.small().disabled(locked)),
			);
		let refresh = if hub.loading {
			self.t("Загрузка…", "Loading…", "加载中…")
		} else {
			self.t("Обновить список", "Refresh list", "刷新列表")
		};
		let save = button(
			cx,
			"hub-save",
			self.t("Запомнить Hub", "Save Hub", "保存 Hub"),
			"check",
			|this, _, _| {
				if let Some(snapshot) = this.clients.hub.current.clone() {
					let hint = this.t(
					"Адрес, токен, путь к CA и список для сравнения сохранятся в зашифрованных настройках Desktop.",
					"Desktop will encrypt the address, token, CA path and comparison snapshot in its settings.",
					"将在桌面端设置中加密保存地址、令牌、CA 路径和对比快照。",
				);
					this.ask(
						this.t("Запомнить Hub?", "Save Hub?", "保存 Hub？"),
						hint,
						Pending::Run(Command::Catalog(Some(snapshot))),
					);
				}
			},
		);
		let forget = button(
			cx,
			"hub-forget",
			self.t("Забыть Hub", "Forget Hub", "忘记 Hub"),
			"",
			|this, w, cx| {
				if this.state.clients.hub.is_some() {
					let hint = this.t(
						"Подключение и список будут удалены из Desktop. Настройки инструментов останутся на месте.",
						"Remove the saved Hub and catalog from Desktop. Tool settings will stay in place.",
						"从桌面端删除保存的 Hub 和目录。工具设置保持不变。",
					);
					this.ask(
						this.t("Забыть Hub?", "Forget Hub?", "忘记 Hub？"),
						hint,
						Pending::Run(Command::Catalog(None)),
					);
				} else {
					this.clients.clear_hub(&this.state, w, cx);
				}
			},
		);
		let actions = row()
			.flex_wrap()
			.child(
				button(cx, "hub-fetch", refresh, "refresh-cw", Self::fetch_services)
					.primary()
					.disabled(locked),
			)
			.child(save.disabled(locked || hub.current.is_none()))
			.child(space())
			.child(forget.disabled(locked));
		card = card.child(actions);
		let Some(current) = &hub.current else {
			return card;
		};
		let previous = hub
			.previous
			.as_ref()
			.filter(|s| s.connection == current.connection);
		if current.catalog.services.is_empty() {
			card = card.child(p.note(self.t(
				"Нет доступных сервисов",
				"No available services",
				"无可用服务",
			)));
		}
		for service in &current.catalog.services {
			let mut info = column()
				.flex_1()
				.child(service.name.clone())
				.child(p.note(service.url.clone()));
			if let Some(previous) = previous {
				match previous.service(&service.name) {
					None => info = info.child(p.tag(self.t("Добавлен", "Added", "已添加"), true)),
					Some(old) if old != service => {
						info = info.child(p.note(format!(
							"{} · {}",
							self.t("Было", "Previous", "原地址"),
							old.url
						)));
					}
					_ => {}
				}
			}
			let role = match service.kind {
				Kind::Mirror => self.t("Зеркало", "Mirror", "镜像服务"),
				Kind::Proxy => self.t("Прокси", "Proxy", "代理"),
			};
			card = card.child(p.line().child(info).child(p.tag(role, true)));
		}
		if let Some(previous) = previous {
			for service in &previous.catalog.services {
				if current.service(&service.name).is_none() {
					card = card.child(p.line().child(service.name.clone()).child(space()).child(
						p.tag(
							self.t("Больше недоступен", "No longer available", "不再可用"),
							false,
						),
					));
				}
			}
		}
		let hint=self.t(
			"При выборе нового адреса введите пароль сервиса заново. Обновление каталога не меняет файлы.",
			"Re-enter service credentials after selecting a new address. Refreshing the list leaves files untouched.",
			"选择新地址后请重新输入服务凭据。刷新目录不会修改文件。",
		);
		card.child(p.note(hint))
	}

	pub(super) fn catalog_buttons(
		&self,
		mut buttons: Div,
		fields: &Fields,
		tool: Tool,
		mirror: bool,
		proxy: bool,
		cx: &Context<Self>,
	) -> Div {
		let Some(current) = &self.clients.hub.current else {
			return buttons;
		};
		for (idx, service) in current.catalog.services.iter().enumerate() {
			let Some(url) = choice(
				service,
				tool,
				mirror,
				proxy,
				self.clients.template.is_some(),
			) else {
				continue;
			};
			let (target, password, user) = if service.kind == Kind::Mirror {
				(fields.mirror.clone(), fields.password.clone(), None)
			} else {
				(
					fields.proxy.clone(),
					fields.proxy_password.clone(),
					Some(fields.proxy_user.clone()),
				)
			};
			let label = format!("Hub · {} · {url}", service.name);
			buttons = buttons.child(
				button(cx, ("hub-service", idx), label, "", move |_, w, cx| {
					password.update(cx, |f, cx| f.set_value("", w, cx));
					if let Some(user) = &user {
						user.update(cx, |f, cx| f.set_value("", w, cx));
					}
					target.update(cx, |f, cx| f.set_value(url.clone(), w, cx));
				})
				.small(),
			);
		}
		buttons
	}
}
