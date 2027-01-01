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
			Self::Base => "стартовый",
			Self::Temporary => "временный",
			Self::Draft => "черновой",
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
	Page::new(error.and_then(preflight::meeting_error).unwrap_or(
		"Проверка не прошла. Проверьте поля, учётные данные, пути и доступность файлов.",
	))
	.row([("Настройки", "config")])
	.back("draft-open")
}
fn import_prompt(text: &str) -> Page {
	Page::new(text).row([("Отмена", "config")]).back("config")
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
	Page::new("Список выходов устарел. Откройте его заново.")
		.row([("QR-код", "draft-qr")])
		.back("draft-open")
}

fn web_unavailable() -> Page {
	Page::new(
		"Вход Telegram WEB недоступен или конфигурация изменилась. Откройте настройки заново.",
	)
	.back("config")
}

fn choose_exit(dialog: &mut Dialog, cmd: &str) -> Result<Page> {
	const STEP: usize = 4;
	let Some((revision, items)) = exits(dialog) else {
		return Ok(Page::new(
			"В вашем черновике нет выходов. В настройках создайте черновик с upstreams или выберите «Из стартовой», затем нажмите «QR-код».",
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
	let mut page = Page::new("Выберите выход из вашего черновика для переноса через QR-код.");
	for (i, item) in items.iter().enumerate().skip(start).take(STEP) {
		if let Ok(connection) = crate::profile::export(item) {
			page.rows.push(vec![(
				format!("{} · {}", i + 1, connection.label),
				format!("{prefix}{i}"),
			)]);
		} else {
			page.text.push_str(&format!(
				"\nВыход {} недоступен для переноса. Проверьте тип, параметры и ссылки на файлы.",
				i + 1
			));
		}
	}
	if items.len() > STEP {
		page = page.paged(start, items.len(), STEP, |offset| {
			format!("{prefix}p{offset}")
		});
	}
	Ok(page.row([("Настройки", "config")]).back("draft-open"))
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
			Some(Some(view)) if view.temporary => "⚠️ Работает временная конфигурация\n",
			Some(None) => "⛔ Службы остановлены. Доступно управление через бота\n",
			_ => "",
		};
		let mut label = format!("{warning}{}", self.info.label);
		if let Some(trial) = self.control.as_ref().and_then(|c| c.trial()) {
			let remaining = trial
				.until
				.saturating_duration_since(tokio::time::Instant::now())
				.as_secs();
			label.push_str(&format!("\nАвтооткат через {remaining} с"));
		}
		label
	}
	pub(super) fn config_menu(&self, dialog: &Dialog) -> Page {
		let Some(control) = &self.control else {
			return Page::new(self.info.summary.clone()).back("menu");
		};
		let active = control.current();
		let mut page = Page::new(active.as_ref().map_or_else(
			|| "Не удалось запустить службы".into(),
			|v| v.info.as_ref().unwrap_or(&self.info).summary.clone(),
		))
		.row([("Создать", "draft-new"), ("Импорт YAML", "draft-import")])
		.row([("UUID и ключи", "config-keys")]);
		if active
			.as_ref()
			.and_then(|v| v.info.as_ref())
			.is_some_and(|info| !info.web_inputs.is_empty())
		{
			page = page.row([("Telegram WEB · ссылка и QR", "config-web")]);
		}
		if dialog.wizard.is_some() {
			page = page.row([
				("Мой черновик", "draft-open"),
				("Удалить черновик", "draft-clear"),
			]);
		}
		let has_base = control.base().is_some();
		if has_base {
			page = page.row([
				("Из стартовой", "draft-base"),
				("Скачать стартовую", "config-base"),
			]);
		}
		if active.as_ref().is_some_and(|v| v.temporary) {
			page = page.row([
				("Из временной", "draft-temp"),
				("Скачать временную", "config-temp"),
			]);
		}
		if has_base && active.is_none_or(|v| v.temporary) {
			page = page.row([("Вернуть стартовую", "config-restore")]);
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
				import_prompt(
					"Отправьте полный YAML текстом или файлом до 1 МиБ. Он заменит только ваш черновик. Переменные окружения не раскрываются. Сообщение сохранится в Telegram.",
				)
			}
			"config-keys" => dialog.confirm(Action::Generate)?,
			_ if cmd.starts_with("config-web") => self.choose_web(dialog, cmd)?,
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
					"Исходный черновик тоже прошёл проверку для отдельного запуска."
				} else {
					"Для отдельного запуска исправьте настройки Telegram в черновике."
				};
				Page::new(format!("Временная конфигурация прошла проверку со стартовой секцией telegram. {separate} Порты и соединения с удалёнными серверами ещё не проверены.\n\n{}",info.summary))
					.row([("Doctor", "draft-doctor"), ("Применить", "draft-apply")])
					.row([("Скачать YAML", "draft-download"), ("Настройки", "config")])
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
				return Some(import_prompt(
					"Ожидается YAML-объект до 1 МиБ. Проверьте файл и повторите отправку.",
				));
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
		let mut caption = format!(
			"{}\n{} YAML · содержит секреты",
			self.header(),
			source.label()
		);
		if crate::engine::validate(value).is_err() {
			caption.push_str("\n⚠️ Для отдельного запуска нужна правка. Проверьте блок telegram, выходы, ссылки на файлы и команду retr check.");
		}
		if yaml.contains("${") {
			caption.push_str(
				"\nПри запуске из файла Retriever подставляет переменные окружения в выражения ${NAME}.",
			);
		}
		self.api
			.upload(id, source.name(), &caption, yaml.as_bytes(), None)
			.await
	}

	fn choose_web(&self, dialog: &mut Dialog, cmd: &str) -> Result<Page> {
		let Some(view) = self.control.as_ref().and_then(|control| control.current()) else {
			return Ok(web_unavailable());
		};
		let Some(info) = view
			.info
			.as_ref()
			.filter(|info| !info.web_inputs.is_empty())
		else {
			return Ok(web_unavailable());
		};
		let prefix = format!("config-web-{:x}-", view.generation);
		let names = &info.web_inputs;
		let start = if cmd == "config-web" {
			0
		} else if let Some(key) = cmd.strip_prefix(&prefix) {
			if let Ok(index) = key.parse::<usize>()
				&& let Some(name) = names.get(index)
			{
				return dialog.confirm(Action::WebLink {
					generation: view.generation,
					name: name.clone(),
				});
			}
			let Some(start) = key
				.strip_prefix('p')
				.and_then(|k| k.parse().ok())
				.filter(|&i| i < names.len())
			else {
				return Ok(web_unavailable());
			};
			start
		} else {
			return Ok(web_unavailable());
		};
		const STEP: usize = 8;
		let mut page = Page::new(
			"Выберите действующий вход Telegram WEB. Ссылка и QR-код содержат секрет прокси.",
		);
		for (i, name) in names.iter().enumerate().skip(start).take(STEP) {
			page.rows.push(vec![(name.clone(), format!("{prefix}{i}"))]);
		}
		if names.len() > STEP {
			page = page.paged(start, names.len(), STEP, |i| format!("{prefix}p{i}"));
		}
		Ok(page.back("config"))
	}

	pub(super) async fn send_web_link(&self, chat: i64, generation: u64, name: &str) -> Page {
		let Some(view) = self
			.control
			.as_ref()
			.and_then(|control| control.current())
			.filter(|v| v.generation == generation)
		else {
			return web_unavailable();
		};
		let Some((_, link)) = crate::engine::telegram_web_links(&view.document)
			.ok()
			.and_then(|links| links.into_iter().find(|(id, _)| id == name))
		else {
			return web_unavailable();
		};
		let Ok(png) = crate::qr::png(&link).map(Zeroizing::new) else {
			return Page::new("Не удалось создать QR-код Telegram WEB.").back("config-web");
		};
		let caption = format!(
			"{}\nTelegram WEB · {name}\nСсылка и QR-код дают доступ к прокси. Не передавайте их посторонним.",
			self.header()
		);
		if self
			.api
			.upload(chat, "telegram-web.png", &caption, &png, Some(&link))
			.await
			.is_ok()
		{
			Page::new("QR-код отправлен. Ссылка для копирования находится в подписи к файлу.")
		} else {
			Page::new("Не удалось отправить ссылку и QR-код Telegram WEB.")
		}
		.back("config-web")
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
			return Page::new("Не удалось создать QR-код. Подключение может быть слишком большим.")
				.back("draft-qr");
		};
		let caption = format!(
			"{}\nВыход {} · QR-код содержит данные доступа",
			self.header(),
			index + 1
		);
		if self
			.api
			.upload(id, "retriever.png", &caption, &png, None)
			.await
			.is_ok()
		{
			Page::new("QR-код отправлен. Не передавайте файл посторонним.")
		} else {
			Page::new("Не удалось отправить QR-код.")
		}
		.back("draft-qr")
	}
	pub(super) async fn export_page(&self, source: Source, dialog: &Dialog, id: i64) -> Page {
		if self.export(source, dialog, id).await.is_ok() {
			Page::new("YAML отправлен без маскировки. Файловые ссылки остались путями.")
		} else {
			Page::new("Не удалось отправить YAML.")
		}
		.back(match source {
			Source::Draft => "draft-open",
			Source::Base | Source::Temporary => "config",
		})
	}
}
