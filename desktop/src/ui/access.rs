use super::*;
use monitoring::bytes;
use retriever_core::engine::WebKey;

pub(super) struct Link {
	revision: u64,
	index: usize,
	id: String,
	name: String,
}

impl Link {
	pub(super) fn current(&self, state: &State) -> bool {
		self.revision == state.revision
			&& state.web_exportable(self.index, &self.name)
			&& state.web_inputs.get(self.index).is_some_and(|input| {
				input.list().is_ok_and(|keys| {
					keys.iter()
						.any(|key| key.enabled && key.id == self.id && key.name == self.name)
				})
			})
	}
}

impl Desktop {
	pub(super) fn web_status<'a>(&self, text: &'a str) -> &'a str {
		use crate::controller::{WEB_CHANGED, WEB_DISABLED, WEB_ENABLED, WEB_OFFLINE};
		match text {
			WEB_ENABLED => self.t(
				WEB_ENABLED,
				"Telegram WEB access enabled",
				"Telegram WEB 访问已启用",
			),
			WEB_DISABLED => self.t(
				WEB_DISABLED,
				"Telegram WEB access disabled until Retriever restarts",
				"Telegram WEB 访问已禁用，重启 Retriever 后恢复",
			),
			WEB_CHANGED => self.t(
				WEB_CHANGED,
				"Telegram WEB access changed. Check the key list.",
				"Telegram WEB 访问已更改，请检查密钥列表。",
			),
			WEB_OFFLINE => self.t(
				WEB_OFFLINE,
				"Start the saved Telegram WEB profile first.",
				"请先启动已保存的 Telegram WEB 配置。",
			),
			_ => text,
		}
	}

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

	pub(super) fn web_link(&mut self, key: Link, w: &mut Window, cx: &mut Context<Self>) {
		// В списке и подтверждении нет секрета. В момент показа проверяем
		// актуальность сохранённого профиля и состояние конкретного ключа.
		let state = self.controller.snapshot();
		if self.web == Some(key.index)
			&& key.current(&state)
			&& let Ok(link) = state.web_inputs[key.index].link(&key.id)
		{
			self.show_link(
				format!("Telegram WEB · {}", key.name),
				link,
				Some(key),
				w,
				cx,
			);
		} else {
			self.access_changed();
		}
	}

	pub(super) fn access_changed(&mut self) {
		self.message = self
			.t(
				"Профиль или доступ изменился. Откройте список заново.",
				"The profile or key changed. Reopen the access list.",
				"配置或密钥已更改，请重新打开访问列表。",
			)
			.into();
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
			let literal = self.state.web_exportable(index, &key.name);
			let can_share = key.enabled && literal;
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
			let mut info = self.key_info(&key, online);
			if !literal {
				info = column()
					.flex_1()
					.gap(px(4.))
					.child(info)
					.child(p.note(self.t(
						"Для ссылки нужны домен и секрет из YAML без переменных.",
						"Links require a literal domain and secret in YAML.",
						"生成链接时，YAML 中的域名和密钥须为字面值，不能引用环境变量。",
					)));
			}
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
			Pending::WebLink(Link {
				revision: self.state.revision,
				index,
				id: id.to_owned(),
				name: name.to_owned(),
			}),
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

#[cfg(test)]
mod tests {
	use super::{Link, State};
	use retriever_core::engine;
	use std::collections::HashSet;

	#[test]
	fn displayed_link_is_bound_to_profile_revision_key_and_export_permission() -> anyhow::Result<()>
	{
		let doc = engine::document(
			"listeners:
- name: tg
  type: telegramWeb
  listen: 127.0.0.1:28444
  domain: proxy.example.org
  keys: [{name: laptop, secret: dd000102030405060708090a0b0c0d0e0f}]
  site: {theme: ceramics}
  tls: {mode: auto}
upstreams: [{type: direct}]",
		)?;
		let mut state = State {
			web_inputs: engine::telegram_web_access(&doc)?.into(),
			web_exports: vec![HashSet::from(["laptop".to_owned()])].into(),
			..State::default()
		};
		let key = state.web_inputs[0].list()?.remove(0);
		let mut link = Link {
			revision: state.revision,
			index: 0,
			name: key.name,
			id: key.id,
		};
		assert!(link.current(&state));
		state.revision += 1;
		assert!(!link.current(&state));
		link.revision = state.revision;
		let old_id = std::mem::take(&mut link.id);
		assert!(!link.current(&state));
		link.id = old_id;
		state.web_exports = Default::default();
		assert!(!link.current(&state));
		Ok(())
	}
}
