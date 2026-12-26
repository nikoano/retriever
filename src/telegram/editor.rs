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
fn back(text: &str) -> Page {
	Page::new(text).row([("Конфигурации", "config")]).home()
}
pub(super) fn draft(dialog: &Dialog) -> Option<&noyalib::Value> {
	dialog.wizard.as_ref().map(Wizard::value)
}
fn standalone(value: &noyalib::Value) -> Result<()> {
	let mut cfg = config::parse(value)?;
	if cfg.telegram.is_some() {
		Info::new(&cfg)?;
	}
	crate::prepare(&mut cfg)?;
	Ok(())
}
pub(super) fn invalid() -> Page {
	Page::new("Проверка не прошла. Проверьте поля, учётные данные, пути и доступность файлов.")
		.row([("Изменить", "draft-open"), ("Конфигурации", "config")])
}
fn open(dialog: &mut Dialog, value: noyalib::Value) -> Page {
	let wizard = Wizard::new(value);
	let page = wizard.page();
	dialog.wizard = Some(wizard);
	page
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
			info: view.info.clone(),
			net: view.net.clone(),
			cache: view.cache.clone(),
			rules: view.rules.clone(),
			started: view.started,
			..self.as_ref().clone()
		})
	}
	pub(super) fn header(&self) -> String {
		let warning = match self.control.as_ref().map(|c| c.current()) {
			Some(Some(view)) if view.temporary => "⚠️ Работает временная конфигурация из бота\n",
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
			return Page::new(self.info.summary.clone()).home();
		};
		let active = control.current();
		let mut page = Page::new(active.as_ref().map_or_else(
			|| "Не удалось запустить службы".into(),
			|v| v.info.summary.clone(),
		))
		.row([("Создать", "draft-new"), ("Импорт YAML", "draft-import")])
		.row([("UUID и ключи", "config-keys")]);
		if dialog.wizard.is_some() {
			page = page.row([
				("Мой черновик", "draft-open"),
				("Удалить черновик", "draft-clear"),
			]);
		}
		page = page.row([
			("Из стартовой", "draft-base"),
			("Скачать стартовую", "config-base"),
		]);
		if active.as_ref().is_some_and(|v| v.temporary) {
			page = page.row([
				("Из временной", "draft-temp"),
				("Скачать временную", "config-temp"),
			]);
		}
		if active.is_none_or(|v| v.temporary) {
			page = page.row([("Вернуть стартовую", "config-restore")]);
		}
		self.trial_buttons(page).home()
	}
	pub(super) fn edit(&self, dialog: &mut Dialog, cmd: &str) -> Result<Page> {
		let Some(control) = &self.control else {
			return Ok(self.menu());
		};
		let active = control.current().filter(|v| v.temporary);
		let page = match cmd {
			"draft-new" => open(dialog, noyalib::Value::Mapping(Default::default())),
			"draft-base" => open(dialog, control.base.as_ref().clone()),
			"draft-temp" if active.is_some() => {
				open(dialog, active.unwrap().document.as_ref().clone())
			}
			"draft-clear" => {
				dialog.wizard = None;
				self.config_menu(dialog)
			}
			"draft-import" => {
				dialog.importing = true;
				back(
					"Отправьте полный YAML текстом или файлом до 1 МиБ. Он заменит только ваш черновик. Переменные окружения не раскрываются. Сообщение сохранится в Telegram.",
				)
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
			"config-base" => dialog.confirm(Action::Export(Source::Base))?,
			"config-temp" if active.is_some() => {
				dialog.confirm(Action::Export(Source::Temporary))?
			}
			"config-restore" => dialog.confirm(Action::Restore)?,
			"draft-download" if draft(dialog).is_some() => {
				dialog.confirm(Action::Export(Source::Draft))?
			}
			"draft-check" if draft(dialog).is_some() => {
				let value = draft(dialog).unwrap();
				let Ok(info) = control.check(value) else {
					return Ok(invalid());
				};
				let separate = if standalone(value).is_ok() {
					"Исходный черновик тоже прошёл проверку для отдельного запуска."
				} else {
					"Для отдельного запуска исправьте настройки Telegram в черновике."
				};
				Page::new(format!("Временная конфигурация прошла проверку со стартовой секцией telegram. {separate} Порты и соединения с удалёнными серверами ещё не проверены.\n\n{}",info.summary))
						.row([("Doctor","draft-doctor"),("Применить","draft-apply")]).row([("Скачать YAML","draft-download")])
						.row([("Изменить","draft-open"),("Конфигурации","config")])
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
		if text.is_some_and(|s| {
			matches!(
				s.trim(),
				"/start" | "/help" | "/menu" | "/config" | "/cancel"
			)
		}) {
			return None;
		}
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
				return Some(back(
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
		let value = match source {
			Source::Base => control.base.as_ref(),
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
		if standalone(value).is_err() {
			caption.push_str("\n⚠️ Для отдельного запуска нужна правка. Проверьте блок telegram, выходы, ссылки на файлы и команду retr check.");
		}
		if yaml.contains("${") {
			caption.push_str(
				"\nПри запуске из файла Retriever подставляет переменные окружения в выражения ${NAME}.",
			);
		}
		self.api.upload(id, source.name(), &caption, &yaml).await
	}
	pub(super) async fn export_page(&self, source: Source, dialog: &Dialog, id: i64) -> Page {
		if self.export(source, dialog, id).await.is_ok() {
			back("YAML отправлен без маскировки. Файловые ссылки остались путями.")
		} else {
			back("Не удалось отправить YAML.")
		}
	}
}
