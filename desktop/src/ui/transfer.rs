use super::*;
use crate::subscription::ImportMode;
use retriever_core::{profile, qr};
use zeroize::Zeroizing;

struct Choice {
	label: String,
	link: Zeroizing<String>,
}

fn share_choices(yaml: &str) -> anyhow::Result<Vec<Choice>> {
	let mut choices = Vec::new();
	// Отдаём только входы из сохранённой конфигурации. Не подставляем окружение в экспорт.
	if let Ok(doc) = noyalib::from_str(yaml)
		&& let Ok(web) = retriever_core::engine::telegram_web_links(&doc)
	{
		choices.extend(web.into_iter().map(|(name, link)| Choice {
			label: format!("Telegram WEB · {name}"),
			link,
		}));
	}
	choices.extend(profile::exports(yaml)?.into_iter().map(|c| Choice {
		label: c.label,
		link: Zeroizing::new(c.link),
	}));
	Ok(choices)
}

enum Loaded {
	Link(String),
	Choices(Vec<Choice>),
}

pub(super) struct Transfer {
	source: Entity<InputState>,
	name: Entity<InputState>,
	reading: bool,
	choices: Vec<Choice>,
	shown: Option<(Choice, Option<Arc<Image>>)>,
}

impl Transfer {
	pub(super) fn new(w: &mut Window, cx: &mut Context<Desktop>) -> Self {
		Self {
			source: input(
				"retriever:// · vless:// · socks5:// · https://",
				"",
				true,
				w,
				cx,
			),
			name: input("", "", false, w, cx),
			reading: false,
			choices: vec![],
			shown: None,
		}
	}

	pub(super) fn showing(&self) -> bool {
		self.shown.is_some()
	}

	pub(super) fn hide(&mut self, cx: &mut App) {
		self.choices.clear();
		if let Some((_, Some(image))) = self.shown.take() {
			ImageSource::Image(image).remove_asset(cx);
		}
	}
}

// Путь и параметры подписки могут содержать токен. Показываем только адрес сервера.
fn subscription_origin(source: &str) -> Option<String> {
	Some(
		crate::subscription::url(source)
			.ok()?
			.origin()
			.ascii_serialization(),
	)
}

impl Desktop {
	pub(super) fn cancel_transfer(&mut self, w: &mut Window, cx: &mut Context<Self>) {
		self.transfer.hide(cx);
		self.transfer = Transfer::new(w, cx);
		w.focus(&self.focus, cx);
		self.send(Command::CancelPreview);
	}

	fn preview_link(&mut self, value: &str) {
		let source = value.trim();
		if profile::is_meeting_url(source) {
			self.message = self
				.t(
					"Ссылку на встречу укажите в turnRelay.meetingLink профиля.",
					"Set turnRelay.meetingLink in the profile to the meeting link.",
					"请在配置文件的 turnRelay.meetingLink 中填写会议链接。",
				)
				.into();
		} else if let Some(origin) = subscription_origin(source) {
			let text = self.t(
				"Retriever обратится к серверу напрямую для проверки конфигурации. Продолжайте, только если доверяете источнику.",
				"Retriever will contact this server directly to check the configuration. Continue only if you trust the source.",
				"Retriever 将直接连接此服务器以检查配置。请仅在信任此来源时继续。",
			);
			self.ask(
				self.t("Загрузить подписку?", "Fetch subscription?", "获取订阅？"),
				format!("{origin}\n\n{text}"),
				Pending::Run(Command::Preview(source.into())),
			);
		} else if ["retriever://", "vless://", "socks5://"]
			.iter()
			.any(|s| source.starts_with(s))
		{
			self.send(Command::Preview(source.into()));
		} else {
			self.message = self
				.t(
					"Нужна ссылка retriever://, vless://, socks5:// или HTTPS-адрес подписки.",
					"Enter a retriever://, vless://, socks5:// link or an HTTPS subscription URL.",
					"请输入 retriever://、vless://、socks5:// 链接或 HTTPS 订阅地址。",
				)
				.into();
		}
	}

	fn load_transfer(&mut self, w: &mut Window, cx: &mut Context<Self>, from_png: bool) {
		let request = if from_png {
			let Some(path) = rfd::FileDialog::new()
				.add_filter("PNG", &["png"])
				.pick_file()
			else {
				return;
			};
			tokio::task::spawn_blocking(move || {
				crate::subscription::read_qr(&path).map(Loaded::Link)
			})
		} else {
			let state = self.state.clone();
			tokio::task::spawn_blocking(move || share_choices(&state.yaml).map(Loaded::Choices))
		};
		let source = self.transfer.source.entity_id();
		let revision = self.state.revision;
		self.transfer.reading = true;
		w.focus(&self.focus, cx);
		cx.spawn_in(w, async move |view, cx| {
			let response = request.await;
			let _ = cx.update(|_, cx| view.update(cx, |this, cx| {
				if this.transfer.source.entity_id() != source {
					return;
				}
				this.transfer.reading = false;
				cx.notify();
				if this.question.is_some() || this.state.revision != revision || this.state.preview.is_some() {
					return;
				}
				match response {
					Ok(Ok(Loaded::Link(link))) => this.preview_link(&link),
					Ok(Ok(Loaded::Choices(choices))) if !choices.is_empty() => this.transfer.choices = choices,
					_ if from_png => this.message = this.t(
						"Не удалось прочитать QR-код из PNG.",
						"Could not read the QR code from this PNG.",
						"无法从 PNG 读取二维码。",
					).into(),
					_ => this.message = this.t(
						"В сохранённом профиле нет доступных подключений. Проверьте конфигурацию, ссылки на файлы и переменные окружения.",
						"No shareable connections in the saved profile. Check the configuration, file references and environment variables.",
						"已保存的配置文件中没有可分享的连接。请检查配置、文件路径和环境变量。",
					).into(),
				}
			}));
		}).detach();
	}

	fn choose_connection(&self, cx: &Context<Self>) -> Div {
		let p = self.colors;
		let mut panel = p.panel().child(row()
			.child(title(self.t("Подключения профиля", "Profile connections", "配置中的连接")))
			.child(space())
			.child(button(cx, "cancel-share", self.t("Отмена", "Cancel", "取消"), "", |this, _, cx| this.transfer.hide(cx))))
			.child(p.note(self.t(
				"Ссылки Telegram WEB открываются в Telegram. Ссылки выходов предназначены для импорта в Retriever.",
				"Open Telegram WEB links in Telegram. Import upstream links in Retriever.",
				"Telegram WEB 链接在 Telegram 中打开。出口链接可导入 Retriever。",
			)));
		for (index, item) in self.transfer.choices.iter().enumerate() {
			panel = panel.child(p.line()
				.child(div().flex_1().child(item.label.clone()))
				.child(button(cx, ("share", index), self.t("Ссылка и QR", "Link and QR", "链接和二维码"), "arrow-up", move |this, _, _| {
					let Some(item) = this.transfer.choices.get(index) else { return };
					let warning = if item.link.starts_with("tg://webproxy?") {
                        this.t("Ссылка и QR-код содержат секрет прокси Telegram WEB. Любой, кто их получит, сможет подключиться.",
                        "The link and QR code contain the Telegram WEB proxy secret. Anyone who receives them can connect.",
                        "链接和二维码包含 Telegram WEB 代理密钥，任何获得密钥的人都可以连接。")
                    } else {this.t(
						"Ссылка и QR-код могут содержать пароль, UUID, закрытый ключ SSH или TURN и ссылку на встречу в открытом виде. Любой, кто их получит, сможет использовать подключение.",
						"The link and QR code may contain a plaintext password, UUID, SSH or TURN private key and meeting link. Anyone who obtains them can use the connection.",
						"链接和二维码可能包含明文密码、UUID、SSH 或 TURN 私钥和会议链接。任何获取这些信息的人都可以使用此连接。",
					)};
					this.ask(this.t("Показать данные доступа?", "Show credentials?", "显示访问凭据？"),
						format!("{}\n\n{warning}", item.label), Pending::Share(index));
				}).small().disabled(self.state.busy)));
		}
		panel
	}

	pub(super) fn show_share(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
		if let Some(item) = std::mem::take(&mut self.transfer.choices)
			.into_iter()
			.nth(index)
		{
			let image = qr::png(&item.link)
				.ok()
				.map(|bytes| Arc::new(Image::from_bytes(ImageFormat::Png, bytes)));
			self.transfer.shown = Some((item, image));
			w.focus(&self.focus, cx);
		}
	}

	pub(super) fn shared_connection(&self, cx: &Context<Self>) -> Option<Div> {
		let (item, image) = self.transfer.shown.as_ref()?;
		let p = self.colors;
		let mut panel = p
			.panel()
			.w(px(530.))
			.items_center()
			.child(title(item.label.clone()));
		let mut actions = row().flex_wrap().justify_center();
		if let Some(image) = image {
			panel = panel.child(img(image.clone()).size(px(360.)));
			actions = actions.child(button(
				cx,
				"save-qr",
				self.t("Сохранить PNG", "Save PNG", "保存 PNG"),
				"arrow-down",
				|this, _, cx| {
					let Some((_, Some(image))) = &this.transfer.shown else {
						return;
					};
					let Some(path) = rfd::FileDialog::new()
						.add_filter("PNG", &["png"])
						.set_file_name("retriever.png")
						.save_file()
					else {
						return;
					};
					this.message = if configuration::private_export(&path, &image.bytes).is_ok() {
						this.t("QR-код сохранён", "QR code saved", "二维码已保存")
					} else {
						this.t(
							"Не удалось сохранить PNG",
							"Could not save PNG",
							"无法保存 PNG",
						)
					}
					.into();
					this.transfer.hide(cx);
				},
			));
		} else {
			panel = panel.child(p.note(self.t(
				"Не удалось создать QR-код. Для длинных ключей скопируйте ссылку.",
				"Could not create a QR code. For long keys, copy the link.",
				"无法生成二维码。对于较长的密钥，请复制链接。",
			)));
		}
		actions = actions
			.child(button(
				cx,
				"copy-link",
				self.t("Копировать ссылку", "Copy link", "复制链接"),
				"copy",
				|this, _, cx| {
					let Some((item, _)) = &this.transfer.shown else {
						return;
					};
					cx.write_to_clipboard(ClipboardItem::new_string(item.link.to_string()));
					this.transfer.hide(cx);
					this.message = this
						.t(
							"Ссылка скопирована. После переноса очистите буфер обмена и его историю.",
							"Link copied. Clear your clipboard and its history after transferring.",
							"链接已复制。传输后请清空剪贴板及其历史记录。",
						)
						.into();
				},
			))
			.child(
				button(
					cx,
					"hide-qr",
					self.t("Закрыть", "Close", "关闭"),
					"",
					|this, _, cx| this.transfer.hide(cx),
				)
				.primary(),
			);
		Some(panel.child(actions))
	}

	pub(super) fn subscription(&self, host: &str, cx: &Context<Self>) -> Div {
		let locked = self.state.busy || self.state.previewing;
		column()
			.gap(px(8.))
			.child(self.colors.note(format!(
				"{} · {host}",
				self.t("Подписка", "Subscription", "订阅")
			)))
			.child(
				row()
					.flex_wrap()
					.child(
						button(
							cx,
							"refresh-subscription",
							self.t("Обновить сейчас", "Refresh now", "立即更新"),
							"refresh-cw",
							|this, _, _| {
								this.send(Command::RefreshSubscription(this.state.profile.clone()));
							},
						)
						.small()
						.disabled(locked),
					)
					.child(
						button(
							cx,
							"unsubscribe",
							self.t("Отписаться", "Unsubscribe", "取消订阅"),
							"",
							|this, w, cx| {
								w.focus(&this.focus, cx);
								this.ask(
									this.t("Отключить подписку?", "Unsubscribe?", "取消订阅？"),
									this.t(
										"Профиль сохранится с текущими настройками. Автообновление прекратится.",
										"Keep this profile with its current settings and stop automatic refreshes.",
										"保留此配置文件的当前设置并停止自动更新。",
									),
									Pending::Run(Command::Unsubscribe(this.state.profile.clone())),
								);
							},
						)
						.small()
						.disabled(locked),
					),
			)
	}

	pub(super) fn transfer_panel(&self, cx: &Context<Self>) -> Div {
		let p = self.colors;
		if !self.transfer.choices.is_empty() {
			return self.choose_connection(cx);
		}
		let mut bar = row()
			.child(title(self.t(
				"Перенос подключений",
				"Transfer connections",
				"传输连接",
			)))
			.child(space());
		let busy = self.state.busy || self.transfer.reading;
		if self.state.previewing || self.state.preview.is_some() {
			bar = bar.child(button(
				cx,
				"cancel-preview",
				self.t("Отмена", "Cancel", "取消"),
				"",
				Self::cancel_transfer,
			));
			let mut panel = p.panel().child(bar);
			let Some(preview) = &self.state.preview else {
				return panel.child(p.note(self.t(
					"Проверка конфигурации…",
					"Checking configuration…",
					"正在检查配置…",
				)));
			};
			if let Some(host) = &preview.source {
				panel = panel.child(div().text_color(rgb(p.accent)).child(host.clone()));
				if preview.modes.contains(&ImportMode::Regular) {
					panel = panel.child(p.note(self.t(
						"Для подключений без приглашения Retriever запрашивает подписку напрямую при выборе профиля, при запуске и каждые 6 часов, пока профиль выбран. Перед заменой он проверяет подключение через registry-1.docker.io. Соединения могут прерваться.",
						"For connections without a meeting link, Retriever fetches the subscription directly on selection, at startup and every 6 hours while selected. It checks changes via registry-1.docker.io before applying them. Active connections may close.",
						"对于没有会议链接的连接，Retriever 在选择配置文件时、应用启动时及选中期间每 6 小时直接获取订阅。应用更改前会通过 registry-1.docker.io 检查连接。更新可能中断连接。",
					)));
				}
			}
			panel = panel.child(p.note(self.t(
				"Выберите выход для нового профиля. Вход SOCKS5 + HTTP на 127.0.0.1:7890. Профиль не запустится автоматически. Доступность сервера не проверялась.",
				"Choose an upstream for a new profile with SOCKS5 + HTTP on 127.0.0.1:7890. The profile will remain inactive. Server reachability has not been tested.",
				"选择新配置文件的出口。SOCKS5 和 HTTP 共用 127.0.0.1:7890。配置文件不会自动启动。尚未检测服务器是否可达。",
			))).child(p.note(self.t(
				"Название нового профиля (по умолчанию — тип и адрес)",
				"New profile name (defaults to protocol and address)",
				"新配置文件名称（默认为协议和地址）",
			))).child(Input::new(&self.transfer.name));
			let id = preview.id;
			for (i, label) in preview.labels.iter().enumerate() {
				let mut details = column().flex_1().gap(px(5.)).child(label.clone());
				if preview.modes[i] == ImportMode::MeetingUnavailable {
					details = details.child(p.note(self.t(
						"Профиль можно сохранить. Подключение недоступно, в этой сборке нет адаптера площадки.",
						"You can save the profile. This build cannot connect because it lacks an adapter for this platform.",
						"可以保存此配置文件。当前版本缺少该平台的适配器，无法连接。",
					)).text_color(rgb(p.error)));
				}
				if preview.source.is_some() && preview.modes[i] != ImportMode::Regular {
					details = details.child(p.note(self.t(
						"Приглашение сохранится без подписки. Для замены повторите импорт и выберите подключение вручную.",
						"The invitation will be saved without a subscription. To replace it, import again and select the connection manually.",
						"邀请链接将单独保存，不会订阅。要更换链接，请重新导入并手动选择连接。",
					)));
				}
				panel = panel.child(
					p.line().child(details).child(
						button(
							cx,
							("add-profile", i),
							self.t("Добавить", "Add", "添加"),
							"plus",
							move |this, w, cx| {
								let name = this.transfer.name.read(cx).value();
								let Some(current) = &this.state.preview else {
									return;
								};
								if id != current.id {
									return;
								}
								let name = if name.trim().is_empty() {
									current.labels[i].chars().take(64).collect()
								} else {
									name.trim().to_owned()
								};
								w.focus(&this.focus, cx);
								this.send(Command::Import(id, i, name));
							},
						)
						.primary()
						.small()
						.disabled(busy || self.state.previewing),
					),
				);
			}
			return panel;
		}
		p.panel()
			.child(
				bar.child(
					button(
						cx,
						"share-saved",
						self.t("Поделиться", "Share", "分享"),
						"arrow-up",
						|this, w, cx| {
							this.load_transfer(w, cx, false);
						},
					)
					.disabled(busy || self.state.yaml.is_empty()),
				),
			)
			.child(p.note(self.t(
				"Ссылка на подключение или HTTPS-адрес подписки",
				"Connection link or HTTPS subscription URL",
				"连接链接或 HTTPS 订阅地址",
			)))
			.child(Input::new(&self.transfer.source).disabled(busy))
			.child(
				row()
					.flex_wrap()
					.child(
						button(
							cx,
							"preview-link",
							self.t("Проверить", "Preview", "预览"),
							"circle-check",
							|this, w, cx| {
								w.focus(&this.focus, cx);
								this.preview_link(&this.transfer.source.read(cx).value());
							},
						)
						.primary()
						.disabled(busy),
					)
					.child(
						button(
							cx,
							"import-qr",
							self.t("QR из PNG", "Open QR from PNG", "从 PNG 读取二维码"),
							"folder-open",
							|this, w, cx| {
								this.load_transfer(w, cx, true);
							},
						)
						.disabled(busy),
					),
			)
	}
}

#[cfg(test)]
mod tests {
	use super::subscription_origin;

	#[test]
	fn telegram_web_share_only_exposes_the_selected_inbound() -> anyhow::Result<()> {
		let secret = "dd000102030405060708090a0b0c0d0e0f";
		let yaml=format!("listeners:
- name: web
  type: telegramWeb
  listen: 127.0.0.1:8443
  domain: PROXY.example.org
  secret: {secret}
  site: {{theme: ceramics}}
  tls: {{mode: auto}}
upstreams: [{{type: socks5, address: 'service.example.org:1080', auth: {{username: sample, password: upstream-password}}}}]");
		let choices = super::share_choices(&yaml)?;
		assert_eq!(choices.len(), 2);
		let item = &choices[0];
		assert_eq!(item.label, "Telegram WEB · web");
		assert!(
			item.link.as_str() == format!("tg://webproxy?server=proxy.example.org&secret={secret}")
		);
		assert!(!choices[1].link.contains(secret));
		let dir = tempfile::tempdir()?;
		let png = dir.path().join("link.png");
		std::fs::write(&png, super::qr::png(&item.link)?)?;
		assert!(crate::subscription::read_qr(&png)? == *item.link);
		let unavailable = super::share_choices(&yaml.replace(secret, "${TG_WEB_SECRET}"))?;
		assert_eq!(unavailable.len(), 1);
		assert_eq!(unavailable[0].label, choices[1].label);
		Ok(())
	}

	#[test]
	fn subscription_confirmation_displays_only_the_server() {
		assert_eq!(
			subscription_origin("https://example.net:8443/private-token?a=secret").as_deref(),
			Some("https://example.net:8443")
		);
		assert!(subscription_origin("https://user:pw@example.net").is_none());
		assert!(subscription_origin("https://example.net/sub#token").is_none());
		assert!(subscription_origin("socks5://example.net:1234").is_none());
		assert!(subscription_origin("http://example.net/sub").is_none());
		for link in [
			"https://vk.com/call/join/secret",
			"https://vk.ru/call/join/secret?token=hidden",
			"https://telemost.yandex.ru/j/secret",
			"https://telemost.yandex.com/j/secret#hidden",
		] {
			assert!(subscription_origin(link).is_none());
			let error = crate::subscription::url(link).unwrap_err();
			assert!(
				error.to_string().contains("meetingLink")
					&& !format!("{error:#}").contains("secret")
			);
		}
	}
}
