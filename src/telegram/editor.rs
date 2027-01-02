use super::*;
use wizard::Wizard;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Source {
	Base,
	Temporary,
	Draft,
}
impl Source {
	pub(super) fn label(self) -> &'static str {
		match self {
			Self::Base => t("стартовый", "startup", "启动配置"),
			Self::Temporary => t("временный", "temporary", "临时配置"),
			Self::Draft => t("черновой", "draft", "草稿"),
		}
	}
	fn name(self) -> &'static str {
		match self {
			Self::Base => "retriever.yaml",
			Self::Temporary => "retriever-temporary.yaml",
			Self::Draft => "retriever-draft.yaml",
		}
	}
}
pub(super) fn draft(dialog: &Dialog) -> Option<&noyalib::Value> {
	dialog.wizard.as_ref().map(Wizard::value)
}
pub(super) fn invalid(error: Option<&anyhow::Error>) -> Page {
	use crate::runtime::{Failure, Outcome};
	let text = error
		.and_then(preflight::meeting_error)
		.map(str::to_owned)
		.unwrap_or_else(|| {
			let cause = error.map_or(Failure::Config, |e| Failure::classify(e, Failure::Config));
			Outcome::Invalid(cause).to_string()
		});
	Page::new(text)
		.row([(t("Настройки", "Settings", "设置"), "config")])
		.back("draft-open")
}
fn import_prompt(text: &str) -> Page {
	Page::new(text)
		.row([(t("Отмена", "Cancel", "取消"), "config")])
		.back("config")
}
fn open(dialog: &mut Dialog, value: noyalib::Value) -> Page {
	let wizard = Wizard::new(value);
	let page = wizard.page();
	dialog.wizard = Some(wizard);
	page
}

fn exits(dialog: &Dialog) -> Option<(u64, &[noyalib::Value])> {
	let wizard = dialog.wizard.as_ref()?;
	let items = wizard.value().get("upstreams")?.as_sequence()?;
	(!items.is_empty()).then_some((wizard.revision(), items))
}

fn stale_qr() -> Page {
	Page::new(t(
		"Список выходов устарел. Откройте его заново.",
		"The upstream list is out of date. Reopen it.",
		"出口列表已过期。请重新打开。",
	))
	.row([(t("QR-код", "QR code", "二维码"), "draft-qr")])
	.back("draft-open")
}

fn choose_exit(dialog: &mut Dialog, cmd: &str) -> Result<Page> {
	const STEP: usize = 4;
	let Some((revision, items)) = exits(dialog) else {
		return Ok(Page::new(
			t(
				"В вашем черновике нет выходов. В настройках создайте черновик с upstreams или выберите «Из стартовой», затем нажмите «QR-код».",
				"Your draft has no upstreams. In Settings, create a draft with upstreams or choose “From startup”, then tap “QR code”.",
				"草稿中没有出口。请在设置中创建含 upstreams 的草稿或选择“从启动配置创建”，然后点击“二维码”。"
			),
		).back("config"));
	};
	let prefix = format!("draft-qr-{revision:x}-");
	let start = if cmd == "draft-qr" {
		0
	} else if let Some(key) = cmd.strip_prefix(&prefix) {
		if let Ok(index) = key.parse::<usize>()
			&& let Some(item) = items.get(index)
			&& let Ok(connection) = crate::profile::export(item)
		{
			return dialog.confirm(Action::Share {
				revision,
				index,
				label: format!("{} · {}", index + 1, connection.label),
			});
		}
		let Some(offset) = key
			.strip_prefix('p')
			.and_then(|v| v.parse().ok())
			.filter(|&v| v < items.len())
		else {
			return Ok(stale_qr());
		};
		offset
	} else {
		return Ok(stale_qr());
	};
	let mut page = Page::new(t(
		"Выберите выход из вашего черновика для переноса через QR-код.",
		"Select a draft upstream to share by QR code.",
		"请选择草稿中的出口以通过二维码分享。",
	));
	for (i, item) in items.iter().enumerate().skip(start).take(STEP) {
		if let Ok(connection) = crate::profile::export(item) {
			page.rows.push(vec![(
				format!("{} · {}", i + 1, connection.label),
				format!("{prefix}{i}"),
			)]);
		} else {
			page.text.push_str(&tr!(
				"\nВыход {} недоступен для переноса. Проверьте тип, параметры и ссылки на файлы.",
				"\nCannot share upstream {}. Check the type, settings and file references.",
				"\n无法分享出口 {}。请检查类型、设置和文件引用。",
				i + 1
			));
		}
	}
	if items.len() > STEP {
		page = page.paged(start, items.len(), STEP, |offset| {
			format!("{prefix}p{offset}")
		});
	}
	Ok(page
		.row([(t("Настройки", "Settings", "设置"), "config")])
		.back("draft-open"))
}

impl Bot {
	pub(super) fn snapshot(self: &Arc<Self>) -> Arc<Self> {
		let Some(control) = &self.control else {
			return self.clone();
		};
		let Some(view) = control.current() else {
			return self.clone();
		};
		Arc::new(Self {
			info: view.info.clone().unwrap_or_else(|| self.info.clone()),
			net: view.net.clone(),
			cache: view.cache.clone(),
			rules: view.rules.clone(),
			started: view.started,
			generation: Some(view.generation),
			..self.as_ref().clone()
		})
	}
	pub(super) fn header(&self) -> String {
		let warning = match self.control.as_ref().map(|c| c.current()) {
			Some(Some(view)) if view.temporary => t(
				"⚠️ Работает временная конфигурация\n",
				"⚠️ Temporary configuration active\n",
				"⚠️ 正在使用临时配置\n",
			),
			Some(None) => t(
				"⛔ Службы остановлены. Доступно управление через бота\n",
				"⛔ Services stopped. Bot controls are still available\n",
				"⛔ 服务已停止，仍可使用机器人管理\n",
			),
			_ => "",
		};
		let mut label = format!("{warning}{}", self.info.description().label);
		if let Some(trial) = self.control.as_ref().and_then(|c| c.trial()) {
			let remaining = trial
				.until
				.saturating_duration_since(tokio::time::Instant::now())
				.as_secs();
			label.push_str(&tr!(
				"\nАвтооткат через {remaining} с",
				"\nAutomatic rollback in {remaining} s",
				"\n将在 {remaining} 秒后自动回滚"
			));
		}
		label
	}
	pub(super) fn config_menu(&self, dialog: &Dialog) -> Page {
		let Some(control) = &self.control else {
			return Page::new(self.info.summary()).back("menu");
		};
		let active = control.current();
		let mut page = Page::new(active.as_ref().map_or_else(
			|| {
				t(
					"Не удалось запустить службы",
					"Could not start services",
					"无法启动服务",
				)
			},
			|v| v.info.as_ref().unwrap_or(&self.info).summary(),
		))
		.row([
			(t("Создать", "Create", "创建"), "draft-new"),
			(t("Импорт YAML", "Import YAML", "导入 YAML"), "draft-import"),
		])
		.row([(
			t("UUID и ключи", "UUID and keys", "UUID 和密钥"),
			"config-keys",
		)]);
		if active
			.as_ref()
			.and_then(|v| v.info.as_ref())
			.is_some_and(|info| !info.web_inputs.is_empty())
		{
			page = page.row([(
				t(
					"Telegram WEB · доступы",
					"Telegram WEB · Access",
					"Telegram WEB · 访问权限",
				),
				"config-web",
			)]);
		}
		if dialog.wizard.is_some() {
			page = page.row([
				(t("Мой черновик", "My draft", "我的草稿"), "draft-open"),
				(
					t("Удалить черновик", "Delete draft", "删除草稿"),
					"draft-clear",
				),
			]);
		}
		let has_base = control.base().is_some();
		if has_base {
			page = page.row([
				(
					t("Из стартовой", "From startup", "从启动配置创建"),
					"draft-base",
				),
				(
					t("Скачать стартовую", "Download startup", "下载启动配置"),
					"config-base",
				),
			]);
		}
		if active.as_ref().is_some_and(|v| v.temporary) {
			page = page.row([
				(
					t("Из временной", "From temporary", "从临时配置创建"),
					"draft-temp",
				),
				(
					t("Скачать временную", "Download temporary", "下载临时配置"),
					"config-temp",
				),
			]);
		}
		if has_base && active.is_none_or(|v| v.temporary) {
			page = page.row([(
				t("Вернуть стартовую", "Restore startup", "恢复启动配置"),
				"config-restore",
			)]);
		}
		self.trial_buttons(page).back("menu")
	}
	pub(super) fn edit(&self, dialog: &mut Dialog, cmd: &str) -> Result<Page> {
		let Some(control) = &self.control else {
			return Ok(self.menu());
		};
		let active = control.current().filter(|v| v.temporary);
		let base = control.base();
		let page = match cmd {
			"draft-new" => open(dialog, noyalib::Value::Mapping(Default::default())),
			"draft-base" if let Some(base) = base => open(dialog, base.as_ref().clone()),
			"draft-temp" if active.is_some() => {
				open(dialog, active.unwrap().document.as_ref().clone())
			}
			"draft-clear" => {
				dialog.wizard = None;
				self.config_menu(dialog)
			}
			"draft-import" => {
				dialog.importing = true;
				import_prompt(t(
					"Отправьте полный YAML текстом или файлом до 1 МиБ. Он заменит только ваш черновик. Переменные окружения не раскрываются. Сообщение сохранится в Telegram.",
					"Send the full YAML as text or a file up to 1 MiB. It replaces only your draft. Environment variables stay unexpanded. The message will remain in Telegram.",
					"请发送完整的 YAML 文本或文件，最大 1 MiB。仅替换你的草稿，环境变量不会展开。消息将保留在 Telegram 中。",
				))
			}
			"config-keys" => dialog.confirm(Action::Generate)?,
			_ if cmd.starts_with("config-undo-") => {
				let id = cmd["config-undo-".len()..].parse()?;
				if control.trial().is_some_and(|t| t.id == id) {
					dialog.confirm(Action::Undo(id))?
				} else {
					self.config_menu(dialog)
				}
			}
			"config-base" if base.is_some() => dialog.confirm(Action::Export(Source::Base))?,
			"config-temp" if active.is_some() => {
				dialog.confirm(Action::Export(Source::Temporary))?
			}
			"config-restore" if base.is_some() => dialog.confirm(Action::Restore)?,
			"draft-download" if draft(dialog).is_some() => {
				dialog.confirm(Action::Export(Source::Draft))?
			}
			_ if cmd.starts_with("draft-qr") => choose_exit(dialog, cmd)?,
			"draft-check" if draft(dialog).is_some() => {
				let value = draft(dialog).unwrap();
				let info = match control.check(value) {
					Ok(info) => info,
					Err(error) => return Ok(invalid(Some(&error))),
				};
				let separate = if crate::engine::validate(value).is_ok() {
					t(
						"Исходный черновик тоже прошёл проверку для отдельного запуска.",
						"The original draft also passed validation for standalone use.",
						"原始草稿也通过了独立启动验证。",
					)
				} else {
					t(
						"Для отдельного запуска исправьте настройки Telegram в черновике.",
						"Fix the Telegram settings in the draft before starting it separately.",
						"独立启动前请修正草稿中的 Telegram 设置。",
					)
				};
				Page::new(tr!(
					"Временная конфигурация прошла проверку со стартовой секцией telegram. {separate} Порты и соединения с удалёнными серверами ещё не проверены.\n\n{}",
					"The temporary configuration passed validation with the startup telegram section. {separate} Ports and connections to remote servers have not been tested yet.\n\n{}",
					"临时配置已使用启动时的 telegram 配置段通过验证。{separate} 端口及到远程服务器的连接尚未测试。\n\n{}",
					info.summary()
				))
					.row([("Doctor", "draft-doctor"), (t("Применить", "Apply", "应用"), "draft-apply")])
					.row([(t("Скачать YAML", "Download YAML", "下载 YAML"), "draft-download"), (t("Настройки", "Settings", "设置"), "config")])
					.back("draft-open")
			}
			_ if (cmd.starts_with("w-") || cmd == "draft-open") && dialog.wizard.is_some() => {
				let wizard = dialog.wizard.as_mut().unwrap();
				let page = if cmd == "draft-open" {
					wizard.page()
				} else {
					wizard.button(cmd)
				};
				dialog.editing = wizard.waiting();
				page
			}
			_ => self.config_menu(dialog),
		};
		Ok(page)
	}

	pub(super) async fn editor_input(&self, dialog: &mut Dialog, message: &Value) -> Option<Page> {
		let text = message["text"].as_str();
		if dialog.importing {
			dialog.pending = None;
			let file = &message["document"];
			let input = if let Some(text) = text {
				Some(Zeroizing::new(text.to_owned()))
			} else if let Some(id) = file["file_id"].as_str()
				&& file["file_size"].as_u64().unwrap_or(0) <= wizard::MAX_BYTES as u64
			{
				self.api.download(id).await.ok()
			} else {
				None
			};
			let value = input
				.as_ref()
				.and_then(|input| wizard::parse(input).ok())
				.filter(|v| v.is_mapping());
			let Some(value) = value else {
				return Some(import_prompt(t(
					"Ожидается YAML-объект до 1 МиБ. Проверьте файл и повторите отправку.",
					"Expected a YAML object up to 1 MiB. Check the file and send it again.",
					"需要不超过 1 MiB 的 YAML 对象。请检查文件并重新发送。",
				)));
			};
			dialog.importing = false;
			return Some(open(dialog, value));
		}
		if dialog.editing
			&& let Some(wizard) = &mut dialog.wizard
			&& wizard.waiting()
		{
			dialog.pending = None;
			let page = wizard.input(text?);
			dialog.editing = wizard.waiting();
			return Some(page);
		}
		None
	}

	async fn export(&self, source: Source, dialog: &Dialog, id: i64) -> Result<()> {
		let control = self.control.as_ref().context("missing control")?;
		let active = control.current().filter(|v| v.temporary);
		let base = control.base();
		let value = match source {
			Source::Base => base.as_deref().context("missing base config")?,
			Source::Temporary => active
				.as_ref()
				.context("no temporary config")?
				.document
				.as_ref(),
			Source::Draft => draft(dialog).context("no draft")?,
		};
		let yaml = Zeroizing::new(noyalib::to_string(value)?);
		ensure!(
			noyalib::from_str::<noyalib::Value>(&yaml)? == *value,
			"YAML conversion error"
		);
		let mut caption = tr!(
			"{}\n{} YAML · содержит секреты",
			"{}\n{} YAML · contains secrets",
			"{}\n{} YAML · 包含敏感信息",
			self.header(),
			source.label()
		);
		if crate::engine::validate(value).is_err() {
			caption.push_str(t(
				"\n⚠️ Для отдельного запуска нужна правка. Проверьте блок telegram, выходы, ссылки на файлы и команду retr check.",
				"\n⚠️ Edits are required for standalone use. Check telegram, upstreams and file references, then run retr check.",
				"\n⚠️ 独立启动前需要修改。请检查 telegram、出口及文件引用，再运行 retr check。"
			));
		}
		if yaml.contains("${") {
			caption.push_str(t(
				"\nПри запуске из файла Retriever подставляет переменные окружения в выражения ${NAME}.",
				"\nWhen loading a file, Retriever expands environment variables in expressions like ${NAME}.",
				"\n从文件启动时，Retriever 会将 ${NAME} 这样的表达式替换为环境变量值。",
			));
		}
		self.api
			.upload(id, source.name(), &caption, yaml.as_bytes(), None)
			.await
	}

	pub(super) async fn send_qr(
		&self,
		dialog: &Dialog,
		id: i64,
		revision: u64,
		index: usize,
	) -> Page {
		let Some((current, items)) = exits(dialog) else {
			return stale_qr();
		};
		if revision != current {
			return stale_qr();
		}
		let Some(item) = items.get(index) else {
			return stale_qr();
		};
		let Ok(connection) = crate::profile::export(item) else {
			return stale_qr();
		};
		let Ok(png) = crate::qr::png(&connection.link) else {
			return Page::new(t(
				"Не удалось создать QR-код. Подключение может быть слишком большим.",
				"Could not create the QR code. The connection data may be too large.",
				"无法创建二维码。连接数据可能过大。",
			))
			.back("draft-qr");
		};
		let caption = tr!(
			"{}\nВыход {} · QR-код содержит данные доступа",
			"{}\nUpstream {} · QR code contains access credentials",
			"{}\n出口 {} · 二维码包含访问凭据",
			self.header(),
			index + 1
		);
		if self
			.api
			.upload(id, "retriever.png", &caption, &png, None)
			.await
			.is_ok()
		{
			Page::new(t(
				"QR-код отправлен. Не передавайте файл посторонним.",
				"QR code sent. Keep the file private.",
				"二维码已发送。请勿将文件转发给他人。",
			))
		} else {
			Page::new(t(
				"Не удалось отправить QR-код.",
				"Could not send the QR code.",
				"无法发送二维码。",
			))
		}
		.back("draft-qr")
	}
	pub(super) async fn export_page(&self, source: Source, dialog: &Dialog, id: i64) -> Page {
		if self.export(source, dialog, id).await.is_ok() {
			Page::new(t(
				"YAML отправлен без маскировки. Файловые ссылки остались путями.",
				"Unredacted YAML sent. File references are still paths.",
				"已发送未经脱敏的 YAML。文件引用仍为路径。",
			))
		} else {
			Page::new(t(
				"Не удалось отправить YAML.",
				"Could not send the YAML file.",
				"无法发送 YAML 文件。",
			))
		}
		.back(match source {
			Source::Draft => "draft-open",
			Source::Base | Source::Temporary => "config",
		})
	}
}
