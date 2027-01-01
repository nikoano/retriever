use super::*;
use monitoring::bytes;
use retriever_core::engine::WebKey;

impl Desktop {
	pub(super) fn access_buttons(&self, cx: &Context<Self>) -> Div {
		let mut buttons = row().flex_wrap();
		for (index, input) in self.state.web_inputs.iter().enumerate() {
			let label = self.t(
				"Доступы Telegram WEB",
				"Telegram WEB access",
				"Telegram WEB 访问管理",
			);
			buttons = buttons.child(
				button(
					cx,
					("access", index),
					format!("{label} · {}", input.name),
					"globe",
					move |this, w, cx| {
						this.transfer.hide(cx);
						this.web = Some(index);
						w.focus(&this.focus, cx);
					},
				)
				.small()
				.disabled(self.state.busy || self.state.previewing || self.state.preview.is_some()),
			);
		}
		buttons
	}

	pub(super) fn web_link(
		&mut self,
		index: usize,
		id: &str,
		name: String,
		w: &mut Window,
		cx: &mut Context<Self>,
	) {
		// В списке и подтверждении нет секрета. В момент показа проверяем
		// актуальность сохранённого профиля и состояние конкретного ключа.
		if self.web == Some(index)
			&& self.controller.snapshot().revision == self.state.revision
			&& let Some(input) = self.state.web_inputs.get(index)
			&& let Ok(link) = input.link(id)
		{
			self.show_link(format!("Telegram WEB · {name}"), link, w, cx);
		} else {
			self.message = self
				.t(
					"Профиль или доступ изменился. Откройте список заново.",
					"The profile or key changed. Reopen the access list.",
					"配置或密钥已更改，请重新打开访问列表。",
				)
				.into();
		}
	}

	pub(super) fn web_access(&self, index: usize, cx: &Context<Self>) -> Div {
		let p = self.colors;
		let input = &self.state.web_inputs[index];
		let online = self.state.web_online(input);
		let header = row()
			.flex_wrap()
			.child(title(self.t(
				"Доступы Telegram WEB",
				"Telegram WEB access",
				"Telegram WEB 访问管理",
			)))
			.child(space())
			.child(
				button(
					cx,
					"access-close",
					self.t("Назад", "Back", "返回"),
					"arrow-left",
					|this, w, cx| {
						this.web = None;
						w.focus(&this.focus, cx);
					},
				)
				.ghost()
				.small(),
			);
		let note = if online {
			self.t("Отключение действует до перезапуска Retriever. Для постоянного отзыва удалите ключ из YAML и перезапустите Retriever.",
				"Disabling a key lasts until Retriever restarts. To revoke access permanently, remove the key from YAML and restart Retriever.",
				"禁用仅持续至 Retriever 重启。要永久撤销访问权限，请从 YAML 中删除密钥并重启 Retriever。")
		} else {
			self.t("Ссылки из сохранённого YAML. Статистика и отключение ключей доступны при запуске этого профиля.",
				"Links come from the saved YAML. Start this profile for statistics and key controls.",
				"链接来自已保存的 YAML。启动此配置后可查看统计信息和管理密钥。")
		};
		let status = if online {
			self.t("Работает", "Running", "运行中")
		} else {
			self.t("Из профиля", "Saved profile", "已保存配置")
		};
		let mut panel = p
			.panel()
			.child(header)
			.child(
				row()
					.flex_wrap()
					.child(p.tag(status, online))
					.child(format!("{} · {}", input.name, input.domain)),
			)
			.child(p.note(note));
		let Ok(keys) = input.list() else {
			return panel.child(
				p.note(self.t(
					"Не удалось прочитать список ключей",
					"Cannot read the access list",
					"无法读取访问列表",
				))
				.text_color(rgb(p.error)),
			);
		};
		for (i, key) in keys.into_iter().enumerate() {
			let mut controls = row().flex_wrap();
			let can_share = key.enabled;
			if online {
				let id = key.id.clone();
				let name = key.name.clone();
				let enable = !key.enabled;
				let toggle = if enable {
					self.t("Включить", "Enable", "启用")
				} else {
					self.t("Отключить", "Disable", "禁用")
				};
				controls = controls.child(
					button(cx, ("access-toggle", i), toggle, "", move |this, _, _| {
						this.confirm_web_toggle(index, &name, &id, enable);
					})
					.small()
					.disabled(self.state.busy),
				);
			}
			let info = self.key_info(&key, online);
			let name = key.name;
			let id = key.id;
			let share = self.t("Ссылка и QR", "Link and QR", "链接和二维码");
			controls = controls.child(
				button(
					cx,
					("access-link", i),
					share,
					"arrow-up",
					move |this, _, _| {
						this.confirm_web_link(index, &name, &id);
					},
				)
				.primary()
				.small()
				.disabled(self.state.busy || !can_share),
			);
			panel = panel.child(p.line().flex_wrap().child(info).child(controls));
		}
		panel
	}

	fn confirm_web_toggle(&mut self, index: usize, name: &str, id: &str, enable: bool) {
		let Some(input) = self.state.web_inputs.get(index) else {
			return;
		};
		let (question, warning) = if enable {
			(
				self.t("Включить доступ?", "Enable access?", "启用访问权限？"),
				self.t(
					"Существующая ссылка снова начнёт работать.",
					"The existing link will work again.",
					"现有链接将重新生效。",
				),
			)
		} else {
			(
				self.t("Отключить доступ?", "Disable access?", "禁用访问权限？"),
				self.t(
					"Текущие сеансы закроются. При перезапуске Retriever ключ снова включится. Для постоянного отзыва удалите его из YAML.",
					"Active sessions will close. The key will work again when Retriever restarts. Remove it from YAML to revoke access permanently.",
					"当前会话将关闭。 Retriever 重启后密钥将重新启用。如需永久撤销，请从 YAML 中删除此密钥。",
				),
			)
		};
		self.ask(
			question,
			format!("{} · {name}\n\n{warning}", input.domain),
			Pending::Run(Command::WebEnabled(index, id.to_owned(), enable)),
		);
	}

	fn confirm_web_link(&mut self, index: usize, name: &str, id: &str) {
		let Some(input) = self.state.web_inputs.get(index) else {
			return;
		};
		let warning = self.t(
			"Ссылка и QR-код содержат секрет Telegram WEB. Любой, кто их получит, сможет подключиться.",
			"The link and QR code contain the Telegram WEB secret. Anyone who receives them can connect.",
			"链接和二维码包含 Telegram WEB 密钥，任何获得密钥的人都可以连接。",
		);
		self.ask(
			self.t(
				"Показать данные доступа?",
				"Show credentials?",
				"显示访问凭据？",
			),
			format!("{} · {name}\n\n{warning}", input.domain),
			Pending::WebLink(index, id.to_owned(), name.to_owned()),
		);
	}

	fn key_info(&self, key: &WebKey, online: bool) -> Div {
		let p = self.colors;
		let mut heading = row().child(title(key.name.clone()).min_w_0());
		if !online {
			return heading.flex_1();
		}
		let status = if key.enabled {
			self.t("Включён", "Enabled", "已启用")
		} else {
			self.t("Отключён", "Disabled", "已禁用")
		};
		heading = heading.child(p.tag(status, key.enabled));
		let last = match key.last_used {
			None => self.t("нет", "never", "从未").to_owned(),
			Some(at) => {
				let now = std::time::SystemTime::now()
					.duration_since(std::time::UNIX_EPOCH)
					.unwrap_or_default()
					.as_secs();
				let seconds = now.saturating_sub(at);
				if seconds < 60 {
					self.t("только что", "just now", "刚刚").to_owned()
				} else {
					format!(
						"{} {}",
						seconds / 60,
						self.t("мин назад", "min ago", "分钟前")
					)
				}
			}
		};
		column().flex_1().gap(px(5.)).child(heading).child(
			row()
				.flex_wrap()
				.child(p.note(format!(
					"{} {}",
					self.t("Сеансы", "Sessions", "会话"),
					key.sessions
				)))
				.child(p.note(format!("IP {}", key.ips)))
				.child(p.note(format!(
					"↑ {}   ↓ {}",
					bytes(key.upload),
					bytes(key.download)
				)))
				.child(p.note(format!(
					"{} · {last}",
					self.t("Активность", "Last use", "上次使用")
				))),
		)
	}
}
