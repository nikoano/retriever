mod api;
mod editor;
mod instances;
pub(crate) mod preflight;
pub(crate) mod remote;
pub(crate) mod report;
pub(crate) use report::expiration;
#[cfg(test)]
mod tests;
mod web;
pub(crate) mod wizard;

use crate::{
	cache::Cache,
	config::{self, Upstream},
	net::Network,
	smart_dns::rules::Rules,
};
use anyhow::{Context, Result, ensure};
use api::{Client, Rpc};
use ring::rand::{SecureRandom, SystemRandom};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
	collections::HashMap,
	net::IpAddr,
	sync::Arc,
	time::{Duration, Instant},
};
use tokio::time::{sleep, timeout};
use zeroize::Zeroizing;

#[derive(Default, Deserialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Transport {
	#[default]
	Upstreams,
	Direct,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Config {
	pub(crate) via: Option<Vec<String>>,
	token: String,
	#[serde(deserialize_with = "admin_ids")]
	admins: Vec<i64>,
	instance_name: Option<String>,
	server_ip: Option<IpAddr>,
	#[serde(default)]
	transport: Transport,
	#[serde(default)]
	notifications: bool,
	doctor_url: Option<String>,
	#[serde(default, with = "awhile::serde")]
	rollback_timeout: Option<Duration>,
}

// После подстановки переменной окружения значение в YAML остаётся строкой.
fn admin_ids<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Vec<i64>, D::Error> {
	#[derive(Deserialize)]
	#[serde(untagged)]
	enum Id {
		Number(i64),
		Text(String),
	}
	Vec::<Id>::deserialize(deserializer)?
		.into_iter()
		.map(|value| match value {
			Id::Number(n) => Ok(n),
			Id::Text(text) => text
				.parse()
				.map_err(|_| serde::de::Error::custom("invalid Telegram user ID")),
		})
		.collect()
}

pub(crate) const DEFAULT_ROLLBACK: Duration = Duration::from_secs(300);

impl Config {
	pub(crate) fn doctor_url(&self) -> Result<url::Url> {
		let url = url::Url::parse(
			self.doctor_url
				.as_deref()
				.unwrap_or(crate::net::doctor::DEFAULT_URL),
		)?;
		crate::net::doctor::validate(&url)?;
		ensure!(
			url.query().is_none(),
			"telegram.doctorUrl must not include a query"
		);
		Ok(url)
	}
	pub(crate) fn rollback_timeout(&self) -> Duration {
		self.rollback_timeout.unwrap_or(DEFAULT_ROLLBACK)
	}
	pub fn validate(&self) -> Result<()> {
		ensure!(
			self.token.len() <= 256
				&& self
					.token
					.split_once(':')
					.is_some_and(|(id, key)| !id.is_empty()
						&& id.bytes().all(|c| c.is_ascii_digit())
						&& !key.is_empty()
						&& key
							.bytes()
							.all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))),
			"invalid telegram.token"
		);
		ensure!(
			!self.admins.is_empty() && self.admins.iter().all(|&id| id > 0),
			"telegram.admins requires positive Telegram user IDs"
		);
		self.doctor_url()?;
		let delay = self.rollback_timeout();
		ensure!(
			delay >= Duration::from_secs(1) && Instant::now().checked_add(delay).is_some(),
			"invalid telegram.rollbackTimeout"
		);
		if let Some(name) = &self.instance_name {
			ensure!(
				!name.trim().is_empty()
					&& name.chars().count() <= 64
					&& !name.chars().any(char::is_control),
				"invalid telegram.instanceName"
			);
		}
		Ok(())
	}
}

#[derive(Clone)]
pub struct Info {
	pub(crate) direct: Option<Arc<Network>>,
	label: String,
	pub(crate) summary: String,
	pub(crate) notice: String,
	pub(crate) mirror: Option<String>,
	certs: Vec<(String, config::Tls)>,
	smart_domain: Option<String>,
	smart_address: Option<IpAddr>,
	smart_ipv6: Option<std::net::Ipv6Addr>,
	pub(crate) web_inputs: Vec<String>,
}

impl Info {
	pub fn new(settings: &config::Config) -> Result<Self> {
		let cfg = settings
			.telegram
			.as_ref()
			.context("missing telegram settings")?;
		if cfg.via.is_some() {
			ensure!(
				cfg.transport == Transport::Upstreams,
				"telegram.via conflicts with direct transport"
			);
			config::resolve(&settings.names, cfg.via.as_deref())?;
		}
		let direct = match cfg.transport {
			Transport::Direct => Some(Network::new(
				vec![Upstream::Direct],
				false,
				true,
				false,
				&settings.dns,
			)?),
			Transport::Upstreams => {
				ensure!(
					!settings.upstreams.is_empty(),
					"telegram.transport upstreams requires configured exits"
				);
				None
			}
		};
		let mut info = Self::describe(settings)?;
		info.direct = direct;
		Ok(info)
	}
	pub(crate) fn describe(settings: &config::Config) -> Result<Self> {
		let cfg = settings.telegram.as_ref();
		let ip = cfg
			.and_then(|c| c.server_ip)
			.or_else(|| settings.smart_dns.as_ref().and_then(|s| s.public_ip));
		let label = format!(
			"🐕 {} · {}",
			cfg.and_then(|c| c.instance_name.as_deref())
				.unwrap_or("Retriever"),
			ip.map_or_else(|| "IP не задан".into(), |v| v.to_string())
		);
		let certs = settings.certificates();
		let mut listeners = Vec::new();
		let mut web_inputs = Vec::new();
		let mut notice = String::new();
		let via = |r: &config::Route| {
			if r.via.is_empty() {
				String::new()
			} else {
				format!(
					" → {}",
					r.via
						.iter()
						.map(|i| settings.names[*i].as_str())
						.collect::<Vec<_>>()
						.join(" → ")
				)
			}
		};
		for b in &settings.listeners {
			let site = matches!(&b.kind, config::Input::TelegramWeb(_))
				|| matches!(&b.kind, config::Input::Http(l) if l.site.is_some());
			if site && !notice.contains("Сайт") {
				notice.push_str("\nСайт будет доступен публично. Проверьте содержимое статики.");
			}
			let auth = match &b.kind {
				config::Input::Socks(l, _) | config::Input::Mixed(l) | config::Input::Http(l) => {
					if l.auth.is_some() {
						" · с паролем"
					} else {
						if !l.listen.ip().is_loopback() && !notice.contains("SOCKS5") {
							notice.push_str("\n⚠️ Внешний SOCKS5 без пароля.");
						}
						" · без пароля"
					}
				}
				config::Input::TelegramWeb(_) => {
					web_inputs.push(b.route.name.clone());
					" · HTTPS · именные доступы"
				}
				_ => "",
			};
			listeners.push(format!(
				"{} · {} · {}{auth}{}",
				b.route.name,
				b.kind.label(),
				b.kind.listen(),
				via(&b.route)
			));
		}
		if let Some(m) = &settings.metrics {
			listeners.push(format!("Метрики · {}", m.listen));
		}
		if let Some(d) = &settings.dashboard {
			let access = if d.password_required() {
				"с паролем"
			} else {
				if !d.listen.ip().is_loopback() {
					notice.push_str("\n⚠️ Панель статистики открыта на внешнем адресе без пароля.");
				}
				"без пароля"
			};
			listeners.push(format!("Статистика · {} · {access}", d.listen));
		}
		if let Some(s) = &settings.smart_dns {
			listeners.push(format!(
				"{}{}",
				s.summary(),
				via(settings.dns_route.as_ref().unwrap())
			));
		}
		if let Some(hub) = &settings.management.hub {
			listeners.push(format!("Hub · {}", hub.listen));
		}
		if let Some(agent) = &settings.management.agent {
			let role = agent.role.as_str();
			listeners.push(format!("Agent · {role} · отправка статистики"));
			notice.push_str(
				"\n⚠️ Agent будет отправлять статистику на Hub. Проверьте адрес и маршрут в management.agent.",
			);
			if agent.role != crate::management::Role::Monitor {
				notice.push_str(&format!(
					"\n⚠️ Администраторам Hub разрешены удалённые действия с правами {role}."
				));
			}
		}
		let mirror = settings.mirror.as_ref().map(|m| {
			listeners.push(format!(
				"Зеркало · {}{}",
				m.addresses(),
				via(settings.mirror_route.as_ref().unwrap())
			));
			let writable=m.writable();
			if writable>0{
				notice.push_str(&format!("\n⚠️ Публикация в репозитории с учётными данными клиента включена. Источников с записью · {writable}."));
			}
			format!(
				"{}\nАвторизация {}",
				m.public_url,
				if m.auth.enabled {
					"включена"
				} else {
					"выключена"
				}
			)
		});
		if let Some(cfg) = cfg {
			listeners.push(format!(
				"Telegram · {} · уведомления {}",
				if let Some(via) = &cfg.via {
					via.join(" → ")
				} else if cfg.transport == Transport::Direct {
					"direct".into()
				} else {
					"upstreams".into()
				},
				if cfg.notifications {
					"вкл."
				} else {
					"выкл."
				}
			));
		}
		Ok(Self {
			direct: None,
			label,
			summary: listeners.join("\n"),
			notice,
			mirror,
			certs,
			smart_domain: settings.smart_dns.as_ref().map(|s| s.domain.clone()),
			smart_address: settings.smart_dns.as_ref().and_then(|s| s.public_ip),
			smart_ipv6: settings.smart_dns.as_ref().and_then(|s| s.public_ipv6),
			web_inputs,
		})
	}
}

#[derive(Clone)]
struct Bot {
	probe: Arc<dyn preflight::Doctor>,
	doctor_url: url::Url,
	rollback_timeout: Duration,
	control: Option<crate::runtime::Control>,
	refreshing: Arc<tokio::sync::Mutex<()>>,
	api: Arc<dyn Rpc>,
	admins: Vec<i64>,
	info: Info,
	net: Arc<Network>,
	cache: Option<std::sync::Weak<Cache>>,
	rules: Option<Arc<Rules>>,
	started: Instant,
	generation: Option<u64>,
	session: String,
}

#[derive(Clone, Copy)]
struct Panel {
	chat: i64,
	message: Option<i64>,
}

const MESSAGE_CHARS: usize = 2000;

pub(crate) struct Page {
	pub(crate) text: String,
	rows: Vec<Vec<(String, String)>>,
}

impl Page {
	fn new(text: impl Into<String>) -> Self {
		Self {
			text: text.into(),
			rows: Vec::new(),
		}
	}
	fn row<const N: usize>(mut self, buttons: [(&'static str, &str); N]) -> Self {
		self.rows.push(
			buttons
				.into_iter()
				.map(|(label, cmd)| (label.to_owned(), cmd.to_owned()))
				.collect(),
		);
		self
	}
	fn home(self) -> Self {
		self.row([("🏠 Главное меню", "menu")])
	}
	fn back(self, parent: &str) -> Self {
		self.row([("Назад", parent), ("🏠 Главное меню", "menu")])
	}
}

fn nonce() -> Result<String> {
	let mut bytes = [0; 12];
	SystemRandom::new()
		.fill(&mut bytes)
		.map_err(|_| anyhow::anyhow!("random number generator unavailable"))?;
	Ok(base16ct::lower::encode_string(&bytes))
}

#[derive(PartialEq, Eq, Debug)]
enum Action {
	Remote {
		target: remote::Target,
		operation: crate::management::Operation,
	},
	Purge,
	Reconnect {
		index: usize,
		name: String,
	},
	Generate,
	Restore,
	Undo(u64),
	Export(editor::Source),
	Share {
		revision: u64,
		index: usize,
		label: String,
	},
	Web(web::Request),
}

struct Confirmation {
	key: String,
	action: Action,
	at: Instant,
}

#[derive(Default)]
struct Dialog {
	input_message: Option<i64>,
	remote: Option<remote::Interaction>,
	web: Option<web::Menu>,
	probe: Option<preflight::Job>,
	pending: Option<Confirmation>,
	last_host: Option<(i64, String)>,
	wizard: Option<wizard::Wizard>,
	importing: bool,
	editing: bool,
	context: Option<u64>,
}

impl Dialog {
	fn confirm(&mut self, action: Action) -> Result<Page> {
		let key = format!("ok-{}", nonce()?);
		let question = match &action {
			Action::Remote { target, operation } => target.confirm(operation),
			Action::Restore=>"Вернуть стартовую конфигурацию? Соединения на изменённых маршрутах закроются.".to_owned(),
			Action::Undo(_)=>"Завершить пробный запуск и вернуть предыдущую конфигурацию? Соединения на изменённых маршрутах закроются.".to_owned(),
			Action::Generate=>"Создать новый UUID, пару ключей REALITY и shortId? Они будут отправлены в этот чат и останутся в Telegram. Черновик и службы не изменятся.".to_owned(),
			Action::Export(source) => format!(
				"Отправить {} YAML со всеми секретами, включая пароли, токены и встроенные ключи? Файл останется в Telegram.",
				source.label()
			),
			Action::Share { label, .. } => format!(
				"Отправить QR-код выхода «{label}» из черновика? Код даёт доступ к подключению и может содержать пароль, UUID, закрытый ключ SSH или TURN и ссылку на встречу. В копии стартовой конфигурации переменные уже раскрыты. Файл останется в Telegram."
			),
			Action::Web(request) => request.confirm(),
			Action::Purge => "Удалить все завершённые объекты кеша зеркала?".to_owned(),
			Action::Reconnect { name, .. } => format!(
				"Переподключить SSH-выход «{name}»? Текущие соединения могут прерваться."
			),
		};
		let parent = match &action {
			Action::Remote { target, .. } => target.refresh(),
			Action::Share { .. } => "draft-qr".into(),
			Action::Web(request) => request.back(),
			Action::Export(editor::Source::Draft) => "draft-open".into(),
			Action::Purge => "mirror".into(),
			Action::Reconnect { .. } => "upstreams".into(),
			_ => "config".into(),
		};
		self.pending = Some(Confirmation {
			key: key.clone(),
			action,
			at: Instant::now(),
		});
		Ok(Page::new(question)
			.row([("Подтвердить", &key), ("Отмена", &parent)])
			.back(&parent))
	}
	fn take(&mut self, key: &str) -> Option<Action> {
		let pending = self.pending.take()?;
		(pending.key == key && pending.at.elapsed() < Duration::from_secs(90))
			.then_some(pending.action)
	}
}

impl Bot {
	async fn execute(
		self: &Arc<Self>,
		action: Action,
		dialog: &mut Dialog,
		panel: Panel,
	) -> Result<()> {
		let id = panel.chat;
		let purge = matches!(action, Action::Purge);
		let text = match action {
			Action::Remote { target, operation } => {
				return self.reply(panel, target.submit(self, operation)).await;
			}
			Action::Export(source) => {
				return self
					.reply(panel, self.export_page(source, dialog, id).await)
					.await;
			}
			Action::Share {
				revision, index, ..
			} => {
				let page = self.send_qr(dialog, id, revision, index).await;
				return self.reply(panel, page).await;
			}
			Action::Web(request) => {
				let page = request.submit(self, dialog, id).await?;
				return self.reply(panel, page).await;
			}
			Action::Generate => {
				let id_value = crate::credentials::uuid()?;
				let pair = crate::credentials::reality()?;
				return self
					.reply(
						panel,
						Page::new(format!(
							"Значения не применены. Закрытый ключ нужен только серверу.\n\nVLESS_UUID={}\n{}",
							id_value.as_str(),
							pair.as_str()
						))
						.back("config"),
					)
					.await;
			}
			Action::Restore => {
				return self
					.switch(panel, dialog.context, crate::runtime::Command::Restore)
					.await;
			}
			Action::Undo(serial) => {
				return self
					.switch(panel, dialog.context, crate::runtime::Command::Undo(serial))
					.await;
			}
			Action::Purge => {
				let Ok(_access) = self.control.as_ref().map(|c| c.cache_guard()).transpose() else {
					return self
						.reply(
							panel,
							Page::new("Службы переключаются. Повторите очистку позднее.")
								.back("mirror"),
						)
						.await;
				};
				match self.cache.as_ref().and_then(std::sync::Weak::upgrade) {
					Some(cache) => match cache.clear().await {
						Ok(count) => format!("Удалено объектов из кеша · {count}"),
						Err(_) => "Не удалось полностью очистить кеш".to_owned(),
					},
					None => "Кеш выключен".to_owned(),
				}
			}
			Action::Reconnect { index, name } => match self.net.reconnect_ssh(index) {
				Ok(()) => format!("Для SSH-выхода «{name}» запрошено переподключение"),
				Err(_) => "Не удалось переподключить SSH-выход".to_owned(),
			},
		};
		self.reply(
			panel,
			Page::new(text).back(if purge { "mirror" } else { "upstreams" }),
		)
		.await
	}

	async fn page(&self, dialog: &mut Dialog, cmd: &str) -> Result<Page> {
		dialog.pending = None;
		if cmd == "menu" {
			return Ok(self.menu());
		}
		if cmd.starts_with("draft-") || cmd.starts_with("w-") || cmd.starts_with("config-") {
			return self.edit(dialog, cmd);
		}
		if self.control.as_ref().is_some_and(|c| c.current().is_none()) {
			return Ok(self.config_menu(dialog));
		}
		let page = match cmd {
			"stats" => self.stats().await,
			"instances" => self.instances(""),
			_ if cmd.starts_with("i-") => self.instances(&cmd[2..]),
			"config" => self.config_menu(dialog),
			"mirror" => self.mirror(),
			"dns" => self.dns(),
			"smartdns" => self.smart(),
			"tls" => Page::new(self.certificates().await.0).back("menu"),
			"listeners" => self.ports(true, 0, false),
			"upstreams" => self.ports(false, 0, false),
			_ if cmd.starts_with("listeners-") => self.ports(true, cmd[10..].parse()?, false),
			_ if cmd.starts_with("upstreams-") => self.ports(false, cmd[10..].parse()?, false),
			_ if let Some(offset) = cmd.strip_prefix("stats-in-") => {
				self.ports(true, offset.parse()?, true)
			}
			_ if let Some(offset) = cmd.strip_prefix("stats-out-") => {
				self.ports(false, offset.parse()?, true)
			}
			"clear-dns" => {
				self.net.clear_dns_cache();
				Page::new("Кеш DNS очищен").back("dns")
			}
			"sources" => self.sources(0),
			_ if cmd.starts_with("sources-") => self.sources(cmd[8..].parse()?),
			"purge" if self.cache.is_some() => dialog.confirm(Action::Purge)?,
			_ if cmd.starts_with("ssh-") => {
				if let Some((revision, index)) = cmd[4..].split_once('-')
					&& let Ok(revision) = u64::from_str_radix(revision, 16)
					&& Some(revision) == self.generation
					&& let Ok(index) = usize::from_str_radix(index, 16)
					&& self
						.net
						.upstream_stats()
						.nth(index)
						.is_some_and(|(_, _, p)| p.is_some())
				{
					dialog.confirm(Action::Reconnect {
						index,
						name: self.net.upstream_name(index).to_owned(),
					})?
				} else {
					Page::new("Список выходов устарел.")
						.row([("Обновить", "upstreams")])
						.home()
				}
			}
			"diagnose" | "smart-diagnose" => {
				dialog.last_host = None;
				let parent = if cmd == "smart-diagnose" {
					"smartdns"
				} else {
					"menu"
				};
				Page::new("Отправьте домен или ссылку. Проверяется только имя хоста, соединение TLS и HEAD / на порту 443 с этого сервера.")
					.row([("Отмена",parent)]).back(parent)
			}
			_ => self.menu(),
		};
		Ok(page)
	}

	async fn send(&self, admin: i64, page: Page) -> Result<()> {
		self.reply(
			Panel {
				chat: admin,
				message: None,
			},
			page,
		)
		.await
	}

	async fn reply(&self, panel: Panel, page: Page) -> Result<()> {
		self.show(panel, page).await.map(|_| ())
	}

	async fn prompt(&self, panel: Panel, page: Page, dialog: &mut Dialog) -> Result<()> {
		match self.show(panel, page).await {
			Ok(id) => {
				dialog.input_message = Some(id);
				Ok(())
			}
			Err(error) => {
				// Без видимой кнопки отмены даже /menu могло бы стать значением поля.
				dialog.input_message = None;
				dialog.importing = false;
				dialog.editing = false;
				dialog.remote = None;
				dialog.web = None;
				if let Some(wizard) = &mut dialog.wizard {
					wizard.cancel_input();
				}
				Err(error)
			}
		}
	}

	async fn show(&self, panel: Panel, page: Page) -> Result<i64> {
		let buttons: Vec<Vec<_>> = page
			.rows
			.iter()
			.map(|row| {
				row.iter()
					.map(|(label, key)| {
						json!({
							"text": label, "callback_data": format!("{}-{key}",self.session)
						})
					})
					.collect()
			})
			.collect();
		let text = format!("{}\n\n{}", self.header(), page.text)
			.chars()
			.take(MESSAGE_CHARS)
			.collect::<String>();
		let mut data = json!({
			"chat_id":panel.chat, "text":text, "link_preview_options":{"is_disabled":true},
			"reply_markup":{"inline_keyboard":buttons}
		});
		let result = if let Some(message) = panel.message {
			data["message_id"] = json!(message);
			let result = self.api.call("editMessageText", data).await?;
			if result == true {
				return Ok(message);
			}
			result
		} else {
			self.api.call("sendMessage", data).await?
		};
		result["message_id"]
			.as_i64()
			.filter(|id| *id > 0)
			.context("missing Telegram message ID")
	}

	// Перечитывание списков и GeoIP имеет отдельные сетевые таймауты.
	// Пока оно идёт, long polling и обработка команд продолжаются.
	async fn refresh(self: &Arc<Self>, panel: Panel, rules: Arc<Rules>) -> Result<()> {
		let id = panel.chat;
		let Ok(guard) = self.refreshing.clone().try_lock_owned() else {
			return self
				.reply(
					panel,
					Page::new("Обновление уже выполняется").back("smartdns"),
				)
				.await;
		};
		self.reply(
			panel,
			Page::new("Обновление запущено. Результат придёт отдельным сообщением.")
				.back("smartdns"),
		)
		.await?;
		let bot = self.clone();
		tokio::spawn(async move {
			let result = tokio::select! {
				_ = bot.net.shutdown.stop.cancelled()=>return,
				result=rules.refresh()=>result,
			};
			drop(guard);
			let mut page = bot.smart();
			if result.is_err() {
				page.text
					.insert_str(0, "Обновить все источники не удалось.\n");
			}
			if bot.send(id, page).await.is_err() {
				tracing::warn!("could not send Telegram refresh status");
			}
		});
		Ok(())
	}

	async fn update(
		self: &Arc<Self>,
		update: &Value,
		dialogs: &mut HashMap<i64, Dialog>,
	) -> Result<()> {
		let callback = update.get("callback_query");
		let message = callback
			.unwrap_or(update)
			.get("message")
			.context("not a message")?;
		let from = &callback.unwrap_or(message)["from"];
		let Some(id) = from["id"].as_i64() else {
			return Ok(());
		};
		if from["is_bot"] != false
			|| !self.admins.contains(&id)
			|| message["chat"]["type"] != "private"
			|| message["chat"]["id"].as_i64() != Some(id)
		{
			return Ok(());
		}
		let key = if let Some(c) = callback {
			let Some(key) = c["data"]
				.as_str()
				.and_then(|v| v.strip_prefix(&self.session))
				.and_then(|v| v.strip_prefix('-'))
			else {
				return Ok(());
			};
			let query = c["id"].as_str().context("no callback ID")?;
			let _ = self
				.api
				.call("answerCallbackQuery", json!({"callback_query_id":query}))
				.await;
			Some(key)
		} else {
			None
		};
		let current = self.snapshot();
		let dialog = dialogs.entry(id).or_default();
		let version = current.generation;
		if dialog.context != version {
			dialog.context = version;
			dialog.pending = None;
			dialog.probe = None;
		}
		let Some(cmd) = key else {
			let panel = Panel {
				chat: id,
				message: dialog.input_message,
			};
			if let Some(page) = current.editor_input(dialog, message).await {
				if dialog.editing || dialog.importing {
					return current.prompt(panel, page, dialog).await;
				}
				dialog.input_message = None;
				return current.reply(panel, page).await;
			}
			let Some(text) = message["text"].as_str() else {
				return Ok(());
			};
			dialog.input_message = None;
			dialog.pending = None;
			if let Some(remote::Interaction::Domain(target, at)) = dialog.remote.take() {
				return current
					.reply(panel, current.remote_domain(target, at, text))
					.await;
			}
			dialog.web = None;
			let text = text.trim();
			if matches!(text, "/start" | "/menu") {
				dialog.probe = None;
				return current.send(id, current.menu()).await;
			}
			if let Some(host) = report::domain(text) {
				let result = current.diagnose(&host).await;
				let shown = current.show(panel, result).await?;
				dialog.last_host = Some((shown, host));
				return Ok(());
			}
			let help =
				Page::new("Выберите действие в меню или отправьте домен для диагностики.").home();
			return current.reply(panel, help).await;
		};
		let Some(message_id) = message["message_id"].as_i64().filter(|n| *n > 0) else {
			return Ok(());
		};
		let panel = Panel {
			chat: id,
			message: Some(message_id),
		};
		let remote = dialog.remote.take();
		let web = dialog.web.take();
		dialog.input_message = None;
		dialog.importing = false;
		dialog.editing = false;
		if !cmd.starts_with("w-")
			&& cmd != "draft-open"
			&& let Some(wizard) = &mut dialog.wizard
		{
			wizard.cancel_input();
		}
		if cmd.starts_with("config-web") || cmd.starts_with("web-") {
			dialog.pending = None;
			dialog.probe = None;
			let page = current.web_page(dialog, web, cmd).await?;
			return current.reply(panel, page).await;
		}
		if cmd.starts_with("agent-") || cmd.starts_with("r-") {
			dialog.pending = None;
			dialog.probe = None;
			let page = if let Some(select) = cmd.strip_prefix("agent-") {
				current.remote_menu(dialog, select)?
			} else {
				current.remote_click(dialog, remote, cmd)?
			};
			if matches!(dialog.remote, Some(remote::Interaction::Domain(..))) {
				return current.prompt(panel, page, dialog).await;
			}
			return current.reply(panel, page).await;
		}
		if cmd == "refresh"
			&& let Some(rules) = &current.rules
		{
			dialog.pending = None;
			return current.refresh(panel, rules.clone()).await;
		}
		if cmd.starts_with("ok-") {
			if let Some(timed) = dialog.approved(cmd) {
				return current.apply_draft(panel, dialog, timed).await;
			}
			return match dialog.take(cmd) {
				Some(action) => current.execute(action, dialog, panel).await,
				None => {
					current
						.reply(panel, Page::new("Запрос подтверждения истёк").home())
						.await
				}
			};
		}
		dialog.pending = None;
		if cmd.starts_with("draft-")
			|| cmd.starts_with("w-")
			|| cmd.starts_with("config-")
			|| matches!(cmd, "menu" | "config")
		{
			dialog.probe = None;
		}
		if let Some(serial) = cmd.strip_prefix("config-keep-") {
			return current
				.switch(
					panel,
					dialog.context,
					crate::runtime::Command::Keep(serial.parse()?),
				)
				.await;
		}
		if matches!(cmd, "draft-doctor" | "draft-apply") {
			return current
				.start_probe(panel, dialog, cmd == "draft-apply")
				.await;
		}
		if cmd == "again" {
			let Some((shown_id, host)) = dialog
				.last_host
				.as_mut()
				.filter(|(id, _)| *id == message_id)
			else {
				return current
					.reply(
						panel,
						Page::new("Проверка устарела. Отправьте домен заново.").back("diagnose"),
					)
					.await;
			};
			let shown = current.show(panel, current.diagnose(host).await).await?;
			*shown_id = shown;
			return Ok(());
		}
		let page = current.page(dialog, cmd).await?;
		if dialog.importing || dialog.editing || matches!(cmd, "diagnose" | "smart-diagnose") {
			return current.prompt(panel, page, dialog).await;
		}
		current.reply(panel, page).await
	}
}

pub async fn run(
	mut cfg: Config,
	net: Arc<Network>,
	info: Info,
	control: crate::runtime::Control,
) -> Result<()> {
	cfg.admins.sort_unstable();
	cfg.admins.dedup();
	let bot = Arc::new(Bot {
		probe: Arc::new(preflight::Https),
		doctor_url: cfg.doctor_url()?,
		rollback_timeout: cfg.rollback_timeout(),
		refreshing: control.refreshing.clone(),
		control: Some(control),
		api: Arc::new(Client::new(Zeroizing::new(cfg.token), net.clone())?),
		admins: cfg.admins,
		info,
		net,
		cache: None,
		rules: None,
		started: Instant::now(),
		generation: None,
		session: nonce()?,
	});
	tokio::select! {
		_ = bot.poll(cfg.notifications)=>(),
		_ = bot.timer_notifications()=>(),
		_ = bot.watch(), if cfg.notifications=>(),
	}
	Ok(())
}
