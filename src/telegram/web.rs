use super::{Action, Bot, Dialog, Page, nonce};
use crate::engine::{WebAccess, WebKey, telegram_web_access};
use anyhow::{Context, Result};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

const STEP: usize = 6;
const LIFETIME: Duration = Duration::from_secs(90);

#[derive(Debug, PartialEq, Eq)]
struct Input {
	generation: u64,
	index: usize,
	name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Key {
	id: String,
	name: String,
}

#[derive(Debug, PartialEq, Eq)]
enum Operation {
	Enabled(Key, bool),
	Share(Key),
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Request {
	input: Input,
	operation: Operation,
}

enum Choice {
	List(usize),
	Details(String),
	Run(Operation),
}

pub(super) struct Menu {
	input: Input,
	at: Instant,
	token: String,
	choices: Vec<Choice>,
}

fn stale() -> Page {
	Page::new("Запрос устарел или вход недоступен. Выберите вход заново.").back("config-web")
}

impl Input {
	fn back(&self) -> String {
		format!("config-web-{:x}-{}", self.generation, self.index)
	}

	async fn access<T: Send + 'static>(
		&self,
		bot: &Bot,
		run: impl FnOnce(WebAccess) -> Result<T> + Send + 'static,
	) -> Result<T> {
		let control = bot.control.clone().context("missing control")?;
		let generation = self.generation;
		let name = self.name.clone();
		tokio::task::spawn_blocking(move || {
			// Блокировка общая с заменой профиля. Проверка поколения и операция
			// относятся к одному действующему входу даже при автооткате.
			let _guard = control.cache_guard()?;
			let view = control
				.current()
				.filter(|v| v.generation == generation)
				.context("stale config")?;
			let access = telegram_web_access(&view.document)?
				.into_iter()
				.find(|a| a.name == name)
				.context("missing input")?;
			run(access)
		})
		.await?
	}

	async fn list(self, bot: &Bot, dialog: &mut Dialog, start: usize) -> Result<Page> {
		let Ok(keys) = self.access(bot, |a| a.list()).await else {
			return Ok(Page::new(
				"Не удалось прочитать доступы. Проверьте действующий вход Telegram WEB.",
			)
			.back("config-web"));
		};
		let start = if start < keys.len() { start } else { 0 };
		let mut page = Page::new(format!(
			"Telegram WEB · {}\nДоступы · {}",
			self.name,
			keys.len()
		));
		page.text.push_str(
			"\nОтключение действует до перезапуска. Для постоянного отзыва удалите ключ из YAML.",
		);
		let mut menu = Menu::new(self)?;
		for key in keys.iter().skip(start).take(STEP) {
			let label = format!("{} {}", if key.enabled { "🟢" } else { "⚪" }, key.name);
			page.text
				.push_str(&format!("\n\n{label}\n{}", key.summary()));
			menu.add(&mut page, &label, Choice::Details(key.id.clone()));
		}
		page = page.paged(start, keys.len(), STEP, |offset| {
			menu.button(Choice::List(offset))
		});
		dialog.web = Some(menu);
		Ok(page.back("config-web"))
	}

	fn details(self, dialog: &mut Dialog, item: WebKey, online: bool) -> Result<Page> {
		let mut page = Page::new(format!(
			"Telegram WEB · {}\n{} · {}\n{}",
			self.name,
			item.name,
			if item.enabled {
				"включён"
			} else {
				"отключён"
			},
			item.summary()
		));
		let back = self.back();
		let mut menu = Menu::new(self)?;
		let key = Key {
			id: item.id,
			name: item.name,
		};
		if item.enabled {
			menu.add(
				&mut page,
				"Ссылка и QR-код",
				Choice::Run(Operation::Share(key.clone())),
			);
		}
		if online {
			menu.add(
				&mut page,
				if item.enabled {
					"Отключить"
				} else {
					"Включить"
				},
				Choice::Run(Operation::Enabled(key, !item.enabled)),
			);
		}
		dialog.web = Some(menu);
		Ok(page.back(&back))
	}

	fn confirm(self, dialog: &mut Dialog, operation: Operation) -> Result<Page> {
		dialog.confirm(Action::Web(Request {
			input: self,
			operation,
		}))
	}
}

impl Menu {
	fn new(input: Input) -> Result<Self> {
		Ok(Self {
			input,
			at: Instant::now(),
			token: format!("web-{}", nonce()?),
			choices: vec![],
		})
	}

	// В кнопках нет имён, идентификаторов ключей и секретов. Набор действий
	// существует только до следующего нажатия в том же личном чате.
	fn button(&mut self, choice: Choice) -> String {
		let callback = format!("{}-{}", self.token, self.choices.len());
		self.choices.push(choice);
		callback
	}

	fn add(&mut self, page: &mut Page, label: &str, choice: Choice) {
		page.rows
			.push(vec![(label.to_owned(), self.button(choice))]);
	}

	async fn click(mut self, bot: &Bot, dialog: &mut Dialog, cmd: &str) -> Result<Page> {
		let Some((token, index)) = cmd.rsplit_once('-') else {
			return Ok(stale());
		};
		let Some(index) = index
			.parse::<usize>()
			.ok()
			.filter(|&i| i < self.choices.len())
		else {
			return Ok(stale());
		};
		if self.token != token
			|| self.at.elapsed() >= LIFETIME
			|| bot.generation != Some(self.input.generation)
		{
			return Ok(stale());
		}
		match self.choices.swap_remove(index) {
			Choice::List(start) => self.input.list(bot, dialog, start).await,
			Choice::Details(id) => {
				let Ok((Some(item), online)) = self
					.input
					.access(bot, move |a| {
						Ok((a.list()?.into_iter().find(|k| k.id == id), a.online()))
					})
					.await
				else {
					return Ok(stale());
				};
				self.input.details(dialog, item, online)
			}
			Choice::Run(operation) => self.input.confirm(dialog, operation),
		}
	}
}

impl Request {
	pub(super) fn back(&self) -> String {
		self.input.back()
	}

	pub(super) fn confirm(&self) -> String {
		let question = match &self.operation {
			Operation::Enabled(key, true) => format!(
				"Включить доступ «{}»? Текущая ссылка снова будет действовать. Настройка в YAML не изменится.",
				key.name
			),
			Operation::Enabled(key, false) => format!(
				"Отключить доступ «{}» до перезапуска? Активные соединения закроются. Чтобы отозвать доступ постоянно, удалите ключ из YAML.",
				key.name
			),
			Operation::Share(key) => format!(
				"Отправить ссылку и QR-код для ключа «{}» в этот чат? Они содержат секрет, дают доступ к прокси и останутся в Telegram.",
				key.name
			),
		};
		format!("Telegram WEB · {}\n{question}", self.input.name)
	}

	pub(super) async fn submit(self, bot: &Bot, dialog: &mut Dialog, chat: i64) -> Result<Page> {
		let input = self.input;
		let back = input.back();
		let key = match self.operation {
			Operation::Enabled(key, enabled) => {
				let Ok(item) = input
					.access(bot, move |a| {
						anyhow::ensure!(a.online(), "inactive listener");
						a.set_enabled(&key.id, enabled)
					})
					.await
				else {
					return Ok(stale());
				};
				return input.details(dialog, item, true);
			}
			Operation::Share(key) => key,
		};
		let Ok(link) = input.access(bot, move |a| a.link(&key.id)).await else {
			return Ok(stale());
		};
		let Ok(png) = crate::qr::png(&link).map(Zeroizing::new) else {
			return Ok(Page::new("Не удалось создать QR-код Telegram WEB.").back(&back));
		};
		let caption = format!(
			"{}\nTelegram WEB · {} · {}\nСсылка и QR-код дают доступ к прокси. Не передавайте их посторонним.",
			bot.header(),
			input.name,
			key.name
		);
		let text = if bot
			.api
			.upload(chat, "telegram-web.png", &caption, &png, Some(&link))
			.await
			.is_ok()
		{
			"QR-код отправлен. Ссылка для копирования находится в подписи к файлу."
		} else {
			"Не удалось отправить ссылку и QR-код Telegram WEB."
		};
		Ok(Page::new(text).back(&back))
	}
}

impl Bot {
	pub(super) async fn web_page(
		&self,
		dialog: &mut Dialog,
		interaction: Option<Menu>,
		cmd: &str,
	) -> Result<Page> {
		if cmd.starts_with("web-") {
			return match interaction {
				Some(menu) => menu.click(self, dialog, cmd).await,
				_ => Ok(stale()),
			};
		}
		let Some(view) = self.control.as_ref().and_then(|c| c.current()) else {
			return Ok(
				Page::new("Службы остановлены. Управление доступами недоступно.").back("config"),
			);
		};
		let Some(info) = view
			.info
			.as_ref()
			.filter(|info| !info.web_inputs.is_empty())
		else {
			return Ok(
				Page::new("В действующей конфигурации нет входов Telegram WEB.").back("config"),
			);
		};
		let prefix = format!("config-web-{:x}-", view.generation);
		let names = &info.web_inputs;
		let start = if cmd == "config-web" {
			0
		} else if let Some(key) = cmd.strip_prefix(&prefix) {
			if let Ok(index) = key.parse::<usize>()
				&& let Some(name) = names.get(index)
			{
				let input = Input {
					generation: view.generation,
					index,
					name: name.clone(),
				};
				return input.list(self, dialog, 0).await;
			}
			let Some(start) = key
				.strip_prefix('p')
				.and_then(|k| k.parse().ok())
				.filter(|&i| i < names.len())
			else {
				return Ok(stale());
			};
			start
		} else {
			return Ok(stale());
		};
		let mut page =
			Page::new("Выберите действующий вход Telegram WEB для управления доступами.");
		for (i, name) in names.iter().enumerate().skip(start).take(STEP) {
			page.rows.push(vec![(name.clone(), format!("{prefix}{i}"))]);
		}
		if names.len() > STEP {
			page = page.paged(start, names.len(), STEP, |i| format!("{prefix}p{i}"));
		}
		Ok(page.back("config"))
	}
}
