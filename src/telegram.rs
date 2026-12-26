mod api;
mod editor;
mod preflight;
mod report;
#[cfg(test)]
mod tests;
mod wizard;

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

impl Config {
	fn doctor_url(&self) -> Result<url::Url> {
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
	fn rollback_timeout(&self) -> Duration {
		self.rollback_timeout.unwrap_or(Duration::from_secs(300))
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
	summary: String,
	mirror: Option<String>,
	certs: Vec<(&'static str, config::Tls)>,
	smart_domain: Option<String>,
	smart_address: Option<IpAddr>,
	smart_ipv6: Option<std::net::Ipv6Addr>,
}

impl Info {
	pub fn new(settings: &config::Config) -> Result<Self> {
		let cfg = settings
			.telegram
			.as_ref()
			.context("missing telegram settings")?;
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
		let cfg = settings
			.telegram
			.as_ref()
			.context("missing telegram settings")?;
		let ip = cfg
			.server_ip
			.or_else(|| settings.smart_dns.as_ref().and_then(|s| s.public_ip));
		let label = format!(
			"🐕 {} · {}",
			cfg.instance_name.as_deref().unwrap_or("Retriever"),
			ip.map_or_else(|| "IP не задан".into(), |v| v.to_string())
		);
		let mut certs = Vec::new();
		let mut listeners = Vec::new();
		for (name, listener) in [
			("SOCKS5", &settings.socks),
			("HTTP", &settings.http),
			("Метрики", &settings.metrics),
		] {
			if let Some(l) = listener {
				let label = if name == "HTTP" && !matches!(l.tls, config::Tls::Off) {
					if l.site.is_some() {
						"HTTPS + сайт"
					} else {
						"HTTPS"
					}
				} else {
					name
				};
				listeners.push(format!("{label} · {}", l.listen));
				if !matches!(l.tls, config::Tls::Off) {
					certs.push((name, l.tls.clone()));
				}
			}
		}
		if let Some(v) = &settings.vless {
			listeners.push(format!("{} · {}", v.label(), v.listen));
			if !matches!(v.tls, config::Tls::Off) {
				certs.push(("VLESS", v.tls.clone()));
			}
		}
		if let Some(s) = &settings.server {
			listeners.push(format!("SSH · {}", s.listen));
		}
		if let Some(s) = &settings.smart_dns {
			listeners.push(s.summary());
			if !matches!(s.tls, config::Tls::Off) {
				certs.push(("SmartDNS", s.tls.clone()));
			}
		}
		let mirror = settings.mirror.as_ref().map(|m| {
			listeners.push(format!("Зеркало · {}", m.listen));
			if !matches!(m.tls, config::Tls::Off) {
				certs.push(("Зеркало", m.tls.clone()));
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
		if !settings.tunnels.is_empty() {
			listeners.push(format!("TCP-туннели · {}", settings.tunnels.len()));
		}
		listeners.push(format!(
			"Telegram · {} · уведомления {}",
			if cfg.transport == Transport::Direct {
				"direct"
			} else {
				"upstreams"
			},
			if cfg.notifications {
				"вкл."
			} else {
				"выкл."
			}
		));
		Ok(Self {
			direct: None,
			label,
			summary: listeners.join("\n"),
			mirror,
			certs,
			smart_domain: settings.smart_dns.as_ref().map(|s| s.domain.clone()),
			smart_address: settings.smart_dns.as_ref().and_then(|s| s.public_ip),
			smart_ipv6: settings.smart_dns.as_ref().and_then(|s| s.public_ipv6),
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
	session: String,
}

struct Page {
	text: String,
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
		self.row([("🏠 Меню", "menu")])
	}
}

fn nonce() -> Result<String> {
	let mut bytes = [0; 12];
	SystemRandom::new()
		.fill(&mut bytes)
		.map_err(|_| anyhow::anyhow!("random number generator unavailable"))?;
	Ok(base16ct::lower::encode_string(&bytes))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Action {
	Purge,
	Reconnect(usize),
	Generate,
	Restore,
	Undo(u64),
	Export(editor::Source),
}

struct Confirmation {
	key: String,
	action: Action,
	at: Instant,
}

#[derive(Default)]
struct Dialog {
	probe: Option<preflight::Job>,
	pending: Option<Confirmation>,
	last_host: Option<String>,
	wizard: Option<wizard::Wizard>,
	importing: bool,
	editing: bool,
	context: Option<Instant>,
}

impl Dialog {
	fn confirm(&mut self, action: Action) -> Result<Page> {
		let key = format!("ok-{}", nonce()?);
		self.pending = Some(Confirmation {
			key: key.clone(),
			action,
			at: Instant::now(),
		});
		let question = match action {
			Action::Restore=>"Вернуть стартовую конфигурацию? Активные соединения закроются, счётчики служб обнулятся.".to_owned(),
			Action::Undo(_)=>"Завершить пробный запуск и вернуть предыдущую конфигурацию? Активные соединения закроются.".to_owned(),
			Action::Generate=>"Создать новый UUID, пару ключей REALITY и shortId? Они будут отправлены в этот чат и останутся в Telegram. Черновик и службы не изменятся.".to_owned(),
			Action::Export(source) => format!(
				"Отправить {} YAML со всеми секретами, включая пароли, токены и встроенные ключи? Файл останется в Telegram.",
				source.label()
			),
			Action::Purge => "Удалить все завершённые объекты кеша зеркала?".to_owned(),
			Action::Reconnect(i) => format!(
				"Переподключить SSH-выход №{}? Текущие соединения могут прерваться.",
				i + 1
			),
		};
		Ok(Page::new(question).row([("Подтвердить", &key), ("Отмена", "menu")]))
	}
	fn take(&mut self, key: &str) -> Option<Action> {
		let pending = self.pending.take()?;
		(pending.key == key && pending.at.elapsed() < Duration::from_secs(90))
			.then_some(pending.action)
	}
}

impl Bot {
	async fn execute(self: &Arc<Self>, action: Action, dialog: &Dialog, id: i64) -> Result<()> {
		let text = match action {
			Action::Export(source) => {
				return self
					.send(id, self.export_page(source, dialog, id).await)
					.await;
			}
			Action::Generate => {
				let id_value = crate::credentials::uuid()?;
				let pair = crate::credentials::reality()?;
				return self
					.send(
						id,
						Page::new(format!(
							"Значения не применены. Закрытый ключ нужен только серверу.\n\nVLESS_UUID={}\n{}",
							id_value.as_str(),
							pair.as_str()
						))
						.row([("Конфигурации", "config")]),
					)
					.await;
			}
			Action::Restore => {
				return self
					.switch(id, dialog.context, crate::runtime::Command::Restore)
					.await;
			}
			Action::Undo(serial) => {
				return self
					.switch(id, dialog.context, crate::runtime::Command::Undo(serial))
					.await;
			}
			Action::Purge => {
				let Ok(_access) = self.control.as_ref().map(|c| c.cache_guard()).transpose() else {
					return self
						.send(
							id,
							Page::new("Службы переключаются. Повторите очистку позднее.").home(),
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
			Action::Reconnect(i) => match self.net.reconnect_ssh(i) {
				Ok(()) => format!("Для SSH-выхода №{} запрошено переподключение", i + 1),
				Err(_) => "Не удалось переподключить SSH-выход".to_owned(),
			},
		};
		self.send(id, Page::new(text).home()).await
	}

	async fn page(&self, dialog: &mut Dialog, cmd: &str, button: bool) -> Result<Page> {
		dialog.pending = None;
		if button
			&& (cmd.starts_with("draft-") || cmd.starts_with("w-") || cmd.starts_with("config-"))
		{
			return self.edit(dialog, cmd);
		}
		if self.control.as_ref().is_some_and(|c| c.current().is_none()) {
			return Ok(self.config_menu(dialog));
		}
		let page = match cmd {
			"start" | "help" | "menu" | "status" => self.menu(),
			"stats" => self.stats().await,
			"config" | "cancel" => self.config_menu(dialog),
			"mirror" => self.mirror(),
			"dns" => self.dns(),
			"smartdns" => self.smart(),
			"tls" => Page::new(self.certificates().await.0).home(),
			"upstreams" => self.exits(),
			"clear-dns" if button => {
				self.net.clear_dns_cache();
				Page::new("Кеш DNS очищен").home()
			}
			"sources" => self.sources(0),
			_ if button && cmd.starts_with("sources-") => self.sources(cmd[8..].parse()?),
			"purge" if button && self.cache.is_some() => dialog.confirm(Action::Purge)?,
			_ if button && cmd.starts_with("ssh-") => {
				let i = cmd[4..].parse::<usize>()?;
				ensure!(
					self.net
						.upstream_stats()
						.nth(i)
						.is_some_and(|(_, _, p)| p.is_some()),
					"invalid exit"
				);
				dialog.confirm(Action::Reconnect(i))?
			}
			"diagnose" | "why" => {
				dialog.last_host = None;
				Page::new("Отправьте домен или ссылку. Проверяется только имя хоста, соединение TLS и HEAD / на порту 443 с этого сервера.").home()
			}
			"again" if button && dialog.last_host.is_some() => {
				self.diagnose(dialog.last_host.as_deref().unwrap()).await
			}
			_ if !button => match report::domain(
				cmd.strip_prefix("why ")
					.or_else(|| cmd.strip_prefix("diagnose "))
					.unwrap_or(cmd)
					.trim(),
			) {
				Some(host) => {
					let result = self.diagnose(&host).await;
					dialog.last_host = Some(host);
					result
				}
				None => Page::new("Нужен домен или ссылка HTTP(S) без учётных данных.").home(),
			},
			_ => self.menu(),
		};
		Ok(page)
	}

	async fn send(&self, admin: i64, page: Page) -> Result<()> {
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
			.take(2000)
			.collect::<String>();
		self.api
			.call(
				"sendMessage",
				json!({
					"chat_id":admin, "text":text, "link_preview_options":{"is_disabled":true},
					"reply_markup":{"inline_keyboard":buttons}
				}),
			)
			.await?;
		Ok(())
	}

	// Перечитывание списков и GeoIP имеет отдельные сетевые таймауты.
	// Пока оно идёт, long polling и обработка команд продолжаются.
	async fn refresh(self: &Arc<Self>, id: i64, rules: Arc<Rules>) -> Result<()> {
		let Ok(guard) = self.refreshing.clone().try_lock_owned() else {
			return self
				.send(id, Page::new("Обновление уже выполняется").home())
				.await;
		};
		self.send(
			id,
			Page::new("Обновление запущено. Результат придёт отдельным сообщением.").home(),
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
		let version = self
			.control
			.as_ref()
			.and_then(|c| c.current())
			.map(|v| v.started);
		if dialog.context != version {
			dialog.context = version;
			dialog.pending = None;
			dialog.probe = None;
		}
		let cmd = if let Some(key) = key {
			key
		} else {
			if let Some(page) = current.editor_input(dialog, message).await {
				return current.send(id, page).await;
			}
			let Some(text) = message["text"].as_str() else {
				return Ok(());
			};
			let text = text.trim();
			text.strip_prefix('/').unwrap_or(text)
		};
		dialog.importing = false;
		dialog.editing = false;
		if callback.is_some()
			&& cmd == "refresh"
			&& let Some(rules) = &current.rules
		{
			dialog.pending = None;
			return current.refresh(id, rules.clone()).await;
		}
		if callback.is_some() {
			if cmd.starts_with("ok-") {
				if let Some(timed) = dialog.approved(cmd) {
					return current.apply_draft(id, dialog, timed).await;
				}
				return match dialog.take(cmd) {
					Some(action) => current.execute(action, dialog, id).await,
					None => {
						current
							.send(id, Page::new("Запрос подтверждения истёк").home())
							.await
					}
				};
			}
			if let Some(serial) = cmd.strip_prefix("config-keep-") {
				dialog.pending = None;
				return current
					.switch(
						id,
						dialog.context,
						crate::runtime::Command::Keep(serial.parse()?),
					)
					.await;
			}
			if matches!(cmd, "draft-doctor" | "draft-apply") {
				dialog.pending = None;
				return current.start_probe(id, dialog, cmd == "draft-apply").await;
			}
		}
		if cmd.starts_with("draft-")
			|| cmd.starts_with("w-")
			|| cmd.starts_with("config-")
			|| matches!(cmd, "cancel" | "menu" | "config")
		{
			dialog.probe = None;
		}
		let page = current.page(dialog, cmd, callback.is_some()).await?;
		self.send(id, page).await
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
		control: Some(control),
		refreshing: Arc::default(),
		api: Arc::new(Client::new(Zeroizing::new(cfg.token), net.clone())?),
		admins: cfg.admins,
		info,
		net,
		cache: None,
		rules: None,
		started: Instant::now(),
		session: nonce()?,
	});
	tokio::select! {
		_ = bot.poll(cfg.notifications)=>(),
		_ = bot.timer_notifications()=>(),
		_ = bot.watch(), if cfg.notifications=>(),
	}
	Ok(())
}
