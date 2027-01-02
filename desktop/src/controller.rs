mod activation;

use activation::{Live, Network};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, sync::Arc};

pub const VPN_RECOVERY_NOTICE: &str =
	"Сеанс VPN завершился аварийно. Для удаления правил Retriever нажмите «Восстановить сеть»";
pub const WEB_ENABLED: &str = "Доступ Telegram WEB включён";
pub const WEB_DISABLED: &str = "Доступ Telegram WEB отключён до перезапуска Retriever";
pub const WEB_CHANGED: &str = "Доступ Telegram WEB изменился. Проверьте список ключей";
pub const WEB_OFFLINE: &str = "Сначала запустите сохранённый профиль Telegram WEB";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Options {
	pub language: String,
	pub autostart: bool,
	pub start_hidden: bool,
	pub auto_connect: bool,
	pub close_to_tray: bool,
	pub check_updates: bool,
	pub update_direct: bool,
	pub retriever_mirror: bool,
	pub update_mirror: String,
	pub update_proxy: String,
	pub vpn: bool,
	pub vpn_mode: retriever_core::tun::SplitMode,
	pub vpn_apps: String,
	pub vpn_targets: String,
	pub vpn_listener: String,
	pub vpn_routes: String,
	pub system_proxy: bool,
	pub system_dns: bool,
	pub adapter: String,
}

impl Options {
	fn locale(&self) -> Language {
		Language::parse(&self.language).unwrap_or_default()
	}
}

#[derive(Default, Clone)]
pub struct Listener {
	pub name: String,
	pub kind: String,
	pub listen: String,
	pub domain: Option<String>,
	pub via: Vec<String>,
	pub active: u64,
	pub total: u64,
	pub errors: u64,
	pub rx: u64,
	pub tx: u64,
	pub enabled: bool,
}
impl Listener {
	// Домен нужен и для проверки сертификата, и для выбора входа по SNI.
	pub fn https_address(&self) -> Option<String> {
		let domain = self.domain.as_ref()?;
		let addr = self.listen.parse::<std::net::SocketAddr>().ok()?;
		Some(format!("{domain}:{}", addr.port()))
	}
}
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Startup {
	#[default]
	Pending,
	Ready,
	Failed,
}

#[derive(Default, Clone)]
pub struct State {
	pub clients: Arc<crate::clients::Saved>,
	pub profiles: Vec<String>,
	pub preview: Option<Arc<Preview>>,
	pub previewing: bool,
	pub subscription: Option<String>,
	pub profile: String,
	pub wifi: String,
	pub mirror: Option<String>,
	pub yaml: String,
	pub disabled: Vec<String>,
	pub running: bool,
	pub vpn_active: bool,
	pub vpn_blocked: bool,
	pub busy: bool,
	pub updating: bool,
	pub recovery_pending: bool,
	pub startup: Startup,
	pub temporary: bool,
	pub listeners: Vec<Listener>,
	pub web_inputs: Arc<[engine::WebAccess]>,
	pub web_exports: Arc<[HashSet<String>]>,
	pub stats: Arc<engine::Snapshot>,
	pub certificates: Vec<engine::Certificate>,
	pub history: Arc<engine::History>,
	pub logs: Vec<String>,
	pub status: String,
	pub options: Options,
	pub available: Option<String>,
	pub error: bool,
	pub exit: bool,
	pub revision: u64,
	pub reset: u64,
	pub options_reset: u64,
}

pub enum Action {
	Catalog(Option<crate::clients::hub::Snapshot>),
	Clients(Box<crate::clients::Approved>),
	ClientPaths(crate::clients::Tool, String, String),
	Start,
	Stop,
	Toggle(String),
	Save(String),
	Try(String),
	Select(String),
	Create(String),
	Preview(String),
	CancelPreview,
	Import(u64, usize, String),
	RefreshSubscription(String),
	Unsubscribe(String),
	Duplicate(String),
	Delete,
	Reset,
	ClearCache,
	Doctor,
	Reconnect(usize),
	Address(usize),
	WebEnabled(usize, String, bool),
	Wifi(String),
	Options(Options),
	Check(String),
	ClearLog,
	CheckUpdates,
	Update,
	Quit,
	Restore,
	Keep,
}

use crate::{
	install,
	store::{Profile, Settings, Store},
	subscription::{Preview, Subscription},
	system, tray,
};
use anyhow::{Context, Result, bail, ensure};
use noyalib::Value;
use retriever_core::{
	engine::{self, Engine},
	language::{Language, t},
	tr,
};
use std::time::Duration;
use tokio::sync::{mpsc, watch};

#[derive(Clone)]
pub struct Controller {
	commands: mpsc::UnboundedSender<(u64, Action)>,
	state: watch::Receiver<Arc<State>>,
}

impl Controller {
	pub fn snapshot(&self) -> Arc<State> {
		self.state.borrow().clone()
	}
	pub fn send(&self, action: Action) {
		self.send_from(&self.snapshot(), action);
	}
	pub fn send_from(&self, state: &State, action: Action) {
		let _ = self.commands.send((state.revision, action));
	}

	pub fn start(
		store: Store,
		settings: Settings,
	) -> (Self, tokio::task::JoinHandle<Option<install::Prepared>>) {
		let mut state = State {
			busy: true,
			..Default::default()
		};
		state.profile(&settings);
		let (events, rx) = watch::channel(Arc::new(state.clone()));
		let (commands, queue) = mpsc::unbounded_channel();
		let controller = Self {
			commands,
			state: rx,
		};
		let worker = Worker {
			settings,
			store,
			state,
			events,
			#[cfg(any(windows, target_os = "linux"))]
			vpn: None,
			engine: None,
			generation: None,
			live: None,
			network: Network::default(),
			updates: Default::default(),
			transfers: Default::default(),
		};
		(controller, tokio::spawn(worker.run(queue)))
	}
}

impl State {
	pub fn web_online(&self, input: &engine::WebAccess) -> bool {
		self.running && !self.temporary && !self.disabled.contains(&input.name) && input.online()
	}

	pub fn web_exportable(&self, index: usize, name: &str) -> bool {
		self.web_exports
			.get(index)
			.is_some_and(|keys| keys.contains(name))
	}

	pub fn wifi_changed(&self, previous: &Self) -> bool {
		self.reset != previous.reset
			|| self.profile != previous.profile
			|| self.wifi != previous.wifi
	}

	pub fn options_changed(&self, previous: &Self) -> bool {
		self.options_reset != previous.options_reset || self.options != previous.options
	}

	fn profile(&mut self, settings: &Settings) {
		let p = settings.profile();
		if self.profile != p.name {
			self.preview = None;
			self.previewing = false;
		}
		self.profile = p.name.clone();
		self.subscription = p.subscription.as_ref().and_then(Subscription::origin);
		self.wifi = p.wifi.clone();
		self.profiles = settings.profiles.iter().map(|p| p.name.clone()).collect();
		self.yaml = p.yaml.clone();
		self.disabled = p.disabled.clone();
		self.options = settings.options.clone();
		self.clients = Arc::new(settings.clients.clone());
		self.revision += 1;
		let doc = engine::document(&self.yaml).ok();
		let mut layout = doc
			.as_ref()
			.and_then(|v| engine::describe_profile(v, &self.disabled).ok())
			.unwrap_or_default();
		self.web_inputs = std::mem::take(&mut layout.web_inputs).into();
		self.web_exports = doc
			.as_ref()
			.map(|doc| exportable_keys(&self.yaml, doc, &self.web_inputs))
			.unwrap_or_default();
		self.layout(layout);
	}
	fn layout(&mut self, layout: engine::Layout) {
		self.mirror = layout.mirror;
		self.listeners = layout
			.entries
			.into_iter()
			.map(|l| Listener {
				enabled: !self.disabled.contains(&l.name),
				name: l.name,
				kind: l.kind.into(),
				listen: l.listen,
				domain: l.domain,
				via: l.via,
				..Default::default()
			})
			.collect();
		self.stats = Arc::new(engine::Snapshot {
			upstreams: layout
				.exits
				.into_iter()
				.map(|(name, kind)| engine::ExitView {
					name,
					kind: kind.into(),
					status: "idle".into(),
					..Default::default()
				})
				.collect(),
			..Default::default()
		});
		self.certificates.clear();
	}
	fn log(&mut self, text: impl Into<String>, error: bool) {
		self.error = error;
		self.status = text.into();
		if self.logs.len() >= 300 {
			self.logs.remove(0);
		}
		self.logs.push(self.status.clone());
	}
}

// Подстановка меняет только значения. Сопоставляем записи до и после неё,
// чтобы переменные других ключей и служб не мешали выдаче ссылки.
fn exportable_keys(
	yaml: &str,
	doc: &Value,
	inputs: &[engine::WebAccess],
) -> Arc<[HashSet<String>]> {
	if inputs.is_empty() {
		return Arc::default();
	}
	let Ok(raw) = noyalib::from_str::<Value>(yaml) else {
		return Arc::default();
	};
	let (Some(templates), Some(listeners)) = (
		raw.get("listeners").and_then(Value::as_sequence),
		doc.get("listeners").and_then(Value::as_sequence),
	) else {
		return Arc::default();
	};
	inputs
		.iter()
		.map(|web| {
			let mut result = HashSet::new();
			if let Some((source, entry)) = templates.iter().zip(listeners).find(|(_, item)| {
				item.get("type").and_then(Value::as_str) == Some("telegramWeb")
					&& item.get("name").and_then(Value::as_str) == Some(web.name.as_str())
			}) && source.get("domain") == entry.get("domain")
				&& let Some(keys) = entry.get("keys").and_then(Value::as_sequence)
				&& let Some(seeds) = source.get("keys").and_then(Value::as_sequence)
			{
				for (seed, key) in seeds.iter().zip(keys) {
					if seed.get("secret") == key.get("secret")
						&& let Some(name) = key.get("name").and_then(Value::as_str)
					{
						result.insert(name.to_owned());
					}
				}
			}
			result
		})
		.collect()
}

// Профиль хранит исходный YAML. Отключённые входы удаляются только из копии для запуска.
fn active(profile: &Profile) -> Result<Option<Value>> {
	if profile.yaml.trim().is_empty() {
		return Ok(None);
	}
	engine::active_listeners(engine::document(&profile.yaml)?, &profile.disabled)
}

enum Update {
	Checked(Option<String>),
	Downloaded(install::Prepared),
}

#[derive(Default)]
struct Transfers {
	id: u64,
	previews: tokio::task::JoinSet<Result<Preview>>,
	reloads: tokio::task::JoinSet<Result<Option<String>>>,
}

struct Worker {
	transfers: Transfers,
	store: Store,
	settings: Settings,
	state: State,
	events: watch::Sender<Arc<State>>,
	#[cfg(any(windows, target_os = "linux"))]
	vpn: Option<crate::vpn::Session>,
	engine: Option<Engine>,
	generation: Option<u64>,
	live: Option<Live>,
	network: Network,
	updates: tokio::task::JoinSet<Result<Update>>,
}

impl Worker {
	fn publish(&self) {
		self.events.send_replace(Arc::new(self.state.clone()));
	}

	fn vpn_running(&self) -> bool {
		self.state.vpn_active || self.state.vpn_blocked
	}

	async fn start_vpn(&mut self, doc: &Value) -> Result<()> {
		ensure!(
			!self.state.running && !self.state.recovery_pending,
			t(
				"Сначала остановите службы и восстановите сеть",
				"Stop services and restore the network first",
				"请先停止服务并恢复网络"
			)
		);
		self.updates.shutdown().await;
		self.state.updating = false;
		self.transfers.reloads.shutdown().await;
		self.cancel_preview().await;
		#[cfg(any(windows, target_os = "linux"))]
		{
			match crate::vpn::Session::start(&self.store.dir, doc, &self.settings.options).await {
				Ok(session) => {
					self.vpn = Some(session);
					self.state.running = true;
					self.state.vpn_active = true;
					self.state.vpn_blocked = false;
					Ok(())
				}
				Err(error) => {
					let pending = crate::vpn::pending(&self.store.dir);
					self.state.vpn_blocked = pending;
					self.state.recovery_pending = pending;
					Err(error)
				}
			}
		}
		#[cfg(target_os = "macos")]
		{
			ensure!(
				crate::apple_vpn::supported(),
				t(
					"Установите сборку Retriever с подписанным расширением VPN",
					"Install a Retriever build with a signed VPN extension",
					"请安装包含已签名 VPN 扩展的 Retriever 版本"
				)
			);
			let payload = crate::apple_vpn::payload(doc, &self.settings.options)?;
			tokio::task::spawn_blocking(move || retriever_apple::start(payload)).await??;
			self.state.running = true;
			self.state.vpn_active = true;
			Ok(())
		}
	}

	#[cfg(any(windows, target_os = "linux"))]
	async fn stop_vpn(&mut self) -> Result<()> {
		let result = if let Some(session) = self.vpn.take() {
			session.stop(&self.store.dir).await
		} else {
			let dir = self.store.dir.clone();
			tokio::task::spawn_blocking(move || crate::vpn::restore(&dir)).await?
		};
		self.state.vpn_active = false;
		self.state.running = false;
		self.state.vpn_blocked = result.is_err();
		self.state.recovery_pending = result.is_err() || system::pending(&self.store.dir);
		result
	}

	#[cfg(target_os = "macos")]
	async fn stop_vpn(&mut self) -> Result<()> {
		tokio::task::spawn_blocking(retriever_apple::stop).await??;
		self.state.running = false;
		self.state.vpn_active = false;
		Ok(())
	}

	async fn recover_vpn(&mut self) {
		#[cfg(target_os = "macos")]
		if let Err(error) = tokio::task::spawn_blocking(retriever_apple::recover)
			.await
			.map_err(anyhow::Error::from)
			.and_then(|r| r)
		{
			self.state.log(error.to_string(), true);
			self.publish();
		}
		#[cfg(any(windows, target_os = "linux"))]
		if let Some(mut session) = self.vpn.take() {
			self.state.busy = true;
			self.state.vpn_active = false;
			self.state.vpn_blocked = true;
			self.publish();
			let result = session.resume().await;
			self.vpn = Some(session);
			self.state.busy = false;
			match result {
				Ok(()) => {
					self.state.vpn_active = true;
					self.state.vpn_blocked = false;
					self.state.log(
						t(
							"VPN восстановлен после изменения сети",
							"VPN restored after a network change",
							"网络更改后 VPN 已恢复",
						),
						false,
					);
				}
				Err(e) => self.state.log(
					tr!(
						"Не удалось восстановить VPN: {e:#}",
						"Could not restore VPN: {e:#}",
						"无法恢复 VPN：{e:#}"
					),
					true,
				),
			}
			self.publish();
		}
	}

	async fn startup(&mut self) -> Result<()> {
		#[cfg(any(windows, target_os = "linux"))]
		if crate::vpn::pending(&self.store.dir) {
			self.state.vpn_blocked = true;
			self.state.recovery_pending = true;
			bail!(VPN_RECOVERY_NOTICE);
		}
		self.restore_network()?;
		#[cfg(target_os = "macos")]
		if crate::apple_vpn::supported()
			&& tokio::task::spawn_blocking(retriever_apple::load).await??
		{
			self.state.running = true;
			self.state.vpn_active = true;
			return Ok(());
		}
		if self.settings.options.auto_connect
			&& let Some(doc) = active(self.settings.profile())?
		{
			if self.settings.options.vpn {
				return self.start_vpn(&doc).await;
			}
			self.activate(doc, None).await?;
			ensure!(
				self.engine
					.as_ref()
					.is_some_and(|e| !e.is_finished() && e.generation().is_some()),
				t(
					"Автопрофиль остановлен при запуске",
					"The automatic profile stopped during startup",
					"自动连接的配置在启动时停止"
				)
			);
		}
		Ok(())
	}

	fn check_updates(&mut self, automatic: bool) {
		let yaml = self.settings.profile().yaml.clone();
		let options = self.settings.options.clone();
		self.state.available = None;
		self.state.updating = true;
		self.updates.spawn(async move {
			install::check(&options, &yaml, automatic)
				.await
				.map(Update::Checked)
		});
	}

	async fn finish_update(&mut self, result: Result<Update>) -> Result<Option<install::Prepared>> {
		let result = result?;
		if matches!(result, Update::Downloaded(_)) {
			ensure!(
				!self.state.temporary && !self.vpn_running() && !self.state.recovery_pending,
				t(
					"Установка отменена из-за смены режима",
					"Installation canceled because the mode changed",
					"模式已更改，安装已取消"
				)
			);
		}
		let message = match result {
			Update::Checked(version) => {
				self.state.available = version;
				if self.state.available.is_some() {
					t(
						"Доступна новая версия",
						"A new version is available",
						"发现新版本",
					)
				} else {
					t(
						"Установлена актуальная версия",
						"Retriever is up to date",
						"Retriever 已是最新版本",
					)
				}
			}
			#[cfg(windows)]
			Update::Downloaded(package) => {
				// Перед запуском Windows Installer нужно закрыть окно и освободить профиль.
				self.stop().await?;
				self.state.exit = true;
				return Ok(Some(package));
			}
			#[cfg(not(windows))]
			Update::Downloaded(package) => {
				if package.publish().await? {
					self.stop().await?;
					self.state.exit = true;
				}
				t(
					"Обновление передано установщику",
					"Update handed off to the installer",
					"更新已交给安装程序",
				)
			}
		};
		self.state.log(message, false);
		Ok(None)
	}

	async fn cancel_preview(&mut self) {
		self.transfers.previews.shutdown().await;
		self.state.previewing = false;
		self.state.preview = None;
	}

	fn refresh_subscription(&mut self) -> Result<()> {
		let p = self.settings.profile();
		let source =
			p.subscription
				.clone()
				.context(t("Нет подписки", "No subscription", "没有订阅"))?;
		ensure!(
			self.transfers.reloads.is_empty(),
			t(
				"Подписка уже обновляется",
				"Subscription refresh already in progress",
				"订阅正在更新"
			)
		);
		ensure!(
			!self.state.temporary && !self.state.recovery_pending,
			t(
				"Обновление подписки приостановлено",
				"Subscription refresh paused",
				"订阅更新已暂停"
			)
		);
		let yaml = p.yaml.clone();
		self.transfers
			.reloads
			.spawn(async move { source.refresh(&yaml).await });
		Ok(())
	}

	async fn replace_subscription(&mut self, yaml: String) -> Result<()> {
		ensure!(
			!self.state.temporary && !self.state.recovery_pending,
			t(
				"Обновление подписки приостановлено",
				"Subscription refresh paused",
				"订阅更新已暂停"
			)
		);
		let mut next = self.settings.clone();
		next.profiles[next.active].yaml = yaml;
		self.commit(next, self.engine.is_some()).await
	}

	async fn run(
		mut self,
		mut queue: mpsc::UnboundedReceiver<(u64, Action)>,
	) -> Option<install::Prepared> {
		match self.settings.options.locale().scope(self.startup()).await {
			Ok(()) => {
				self.state.startup = Startup::Ready;
				if self.settings.options.check_updates && !self.vpn_running() {
					self.check_updates(true);
				}
			}
			Err(error) => {
				self.state.startup = Startup::Failed;
				self.state.log(error.to_string(), true);
			}
		}
		self.state.busy = false;
		self.publish();
		let mut wifi_timer = tokio::time::interval(Duration::from_secs(20));
		wifi_timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
		let mut last_wifi = None;
		let mut subscription_timer = tokio::time::interval(Duration::from_secs(6 * 60 * 60));
		subscription_timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
		let mut daily = tokio::time::interval(retriever_core::updates::DAY);
		daily.reset();
		daily.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
		let mut update_yaml = self.settings.profile().yaml.clone();
		let mut selected = self.state.profile.clone();
		let mut source = self.settings.profile().subscription.clone();
		let mut resume = crate::resume::Monitor::default();
		let mut timer = tokio::time::interval(Duration::from_secs(1));
		timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
		loop {
			let profile = self.settings.profile();
			if profile.yaml != update_yaml {
				self.updates.shutdown().await;
				self.state.updating = false;
				self.state.available = None;
				update_yaml = profile.yaml.clone();
			}
			if selected != profile.name || source != profile.subscription {
				self.transfers.reloads.shutdown().await;
				if selected != profile.name {
					self.cancel_preview().await;
				}
				selected = self.state.profile.clone();
				source = self.settings.profile().subscription.clone();
				subscription_timer.reset_immediately();
			}
			if !self.state.running {
				resume.reset();
			}
			let language = self.settings.options.locale();
			tokio::select! {
				biased;
				action = queue.recv() => {
					let (revision,action)=action.unwrap_or((self.state.revision,Action::Quit));
					let quit=matches!(action,Action::Quit);
					self.state.busy=true;
					self.publish();
					let locale = match &action {
						Action::Options(options) => options.locale(),
						_ => language,
					};
					match locale.scope(self.dispatch(revision, action)).await {
						Ok(Some(text))=>self.state.log(text,false),
						Ok(None)=>(),
						Err(e)=>self.state.log(locale.sync_scope(|| e.to_string()),true),
					}
					self.state.busy=false;
					if let Err(e)=locale.scope(self.refresh()).await {self.state.log(e.to_string(),true);}
					self.publish();
					if self.state.exit || (quit && queue.is_closed()){break;}
				}
				Some(result) = self.transfers.previews.join_next() => {
					self.state.previewing = false;
					match result.unwrap_or_else(|_| Err(anyhow::anyhow!(language.select("Ошибка чтения подключения", "Could not read the connection", "无法读取连接信息")))) {
						Ok(preview) => self.state.preview = Some(Arc::new(preview)),
						Err(error) => self.state.log(error.to_string(), true),
					}
					self.publish();
				}
				Some(result) = self.transfers.reloads.join_next() => {
					match result.unwrap_or_else(|_| Err(anyhow::anyhow!(language.select("Ошибка обновления подписки", "Could not refresh the subscription", "无法更新订阅")))) {
						Ok(Some(yaml)) => match language.scope(self.replace_subscription(yaml)).await {
							Ok(()) => self.state.log(language.select("Подписка обновлена", "Subscription updated", "订阅已更新"), false),
							Err(e) => self.state.log(e.to_string(), true),
						},
						Ok(None) => self.state.log(language.select("Подписка не изменилась", "Subscription unchanged", "订阅未发生变化"), false),
						Err(error) => self.state.log(error.to_string(), true),
					}
					self.publish();
				}
				_ = daily.tick(), if self.settings.options.check_updates && !self.vpn_running() && !self.state.temporary && self.updates.is_empty() => {
					self.check_updates(true);
					self.publish();
				}
				_ = subscription_timer.tick(), if !self.vpn_running() && source.is_some() && self.transfers.reloads.is_empty() && !self.state.temporary && !self.state.recovery_pending => {
					if let Err(error) = language.sync_scope(|| self.refresh_subscription()) {
						self.state.log(error.to_string(), true);
						self.publish();
					}
				}
				Some(result)=self.updates.join_next(), if !self.updates.is_empty()=>{
					self.state.updating=false;
					let result=result.unwrap_or_else(|e|Err(e.into()));
					match language.scope(self.finish_update(result)).await {
						Ok(Some(package))=>{self.publish(); return Some(package);}
						Ok(None)=>(),
						Err(error)=>self.state.log(error.to_string(),true),
					}
					self.publish();
					if self.state.exit {break;}
				}
				() = resume.changed(), if self.state.running => {
					if self.vpn_running() {
						language.scope(self.recover_vpn()).await;
						resume.reset();
					} else if let Some(engine) = &self.engine {
						engine.recover();
						wifi_timer.reset_immediately();
					}
				}
				_ = wifi_timer.tick(), if !self.vpn_running() && !self.state.temporary && !self.state.recovery_pending && self.settings.profiles.iter().any(|p|!p.wifi.is_empty())=>{
					let Ok(current)=tokio::time::timeout(Duration::from_secs(3),crate::wifi::current()).await else {continue};
					if last_wifi!=current {
						last_wifi=current;
						if let Some(ssid)=&last_wifi && !ssid.is_empty()
							&& let Some(i)=self.settings.profiles.iter().position(|p|p.wifi==*ssid)
							&& i!=self.settings.active{
							let mut next=self.settings.clone();
							next.active=i;
							match language.scope(self.commit(next,self.engine.is_some())).await{
								Ok(())=>self.state.log(language.select("Выбран профиль Wi-Fi", "Wi-Fi profile selected", "已选择 Wi-Fi 配置文件"),false),
								Err(e)=>self.state.log(e.to_string(),true),
							}
							self.publish();
						}
					}
				}
				_ = timer.tick() => {
					if self.state.running || self.engine.is_some(){
						if let Err(error)=language.scope(self.refresh()).await {self.state.log(error.to_string(),true);}
						self.publish();
					}
				}

			}
		}
		None
	}

	async fn refresh(&mut self) -> Result<()> {
		#[cfg(target_os = "macos")]
		if self.state.vpn_active {
			if !tokio::task::spawn_blocking(retriever_apple::connected).await?? {
				self.state.running = false;
				self.state.vpn_active = false;
				bail!(t(
					"macOS отключила VPN. Проверьте состояние сети",
					"macOS disconnected the VPN. Check the network connection.",
					"macOS 已断开 VPN。请检查网络连接。"
				));
			}
			return Ok(());
		}
		#[cfg(any(windows, target_os = "linux"))]
		if let Some(session) = &self.vpn {
			if self.state.vpn_active && session.failed() {
				self.state.vpn_active = false;
				self.state.vpn_blocked = true;
				bail!(t(
					"Туннель прерван. Kill Switch остаётся включённым",
					"Tunnel interrupted. Kill Switch remains enabled.",
					"隧道已中断。Kill Switch 仍处于启用状态。"
				));
			}
			return Ok(());
		}
		if self.engine.as_ref().is_some_and(Engine::is_finished) {
			self.stop().await?;
			bail!(t(
				"Службы неожиданно остановлены",
				"Services stopped unexpectedly",
				"服务意外停止"
			))
		}
		self.synchronize().await?;
		let Some(engine) = &self.engine else {
			return Ok(());
		};
		if let Some(snapshot) = engine.stats() {
			for l in &mut self.state.listeners {
				l.active = 0;
				l.total = 0;
				l.errors = 0;
				l.rx = 0;
				l.tx = 0;
				for s in &snapshot.listeners {
					if s.name == l.name || s.name.split_once(':').is_some_and(|(n, _)| n == l.name)
					{
						l.active += s.traffic.active;
						l.total += s.traffic.total;
						l.errors += s.traffic.errors;
						l.rx += s.traffic.rx;
						l.tx += s.traffic.tx;
					}
				}
			}
			self.state.stats = Arc::new(snapshot);
			self.state.certificates = engine.certificates();
			self.state.history = engine.history();
		}
		Ok(())
	}

	async fn dispatch(&mut self, revision: u64, action: Action) -> Result<Option<String>> {
		// Во время опроса Wi-Fi в очереди могут оказаться команды ещё для прежнего профиля.
		if matches!(
			action,
			Action::Save(_)
				| Action::Check(_)
				| Action::Clients(_)
				| Action::Delete
				| Action::Duplicate(_)
				| Action::Toggle(_)
				| Action::Wifi(_)
				| Action::Start
				| Action::Try(_)
				| Action::Keep
				| Action::Restore
				| Action::ClearCache
				| Action::Reconnect(_)
				| Action::Address(_)
				| Action::WebEnabled(..)
				| Action::Doctor
				| Action::Unsubscribe(_)
				| Action::RefreshSubscription(_)
		) {
			ensure!(
				revision == self.state.revision,
				t(
					"Профиль изменился. Проверьте выбранный профиль и повторите действие",
					"The profile changed. Check the selected profile and try again.",
					"配置文件已更改。请检查所选配置文件并重试。"
				)
			);
		}
		self.perform(action).await
	}

	async fn perform(&mut self, action: Action) -> Result<Option<String>> {
		if self.vpn_running() {
			ensure!(
				matches!(
					action,
					Action::Stop | Action::Quit | Action::ClearLog | Action::CancelPreview
				),
				t(
					"Сначала отключите VPN или восстановите сеть",
					"Disconnect the VPN or restore the network first",
					"请先断开 VPN 或恢复网络"
				)
			);
		}
		if self.settings.options.vpn {
			ensure!(
				!matches!(
					action,
					Action::Try(_) | Action::Toggle(_) | Action::Keep | Action::Restore
				),
				t(
					"Отключите режим VPN для запуска локальных служб",
					"Turn off VPN mode to start local services",
					"请关闭 VPN 模式以启动本地服务"
				)
			);
		}
		// Только публикация уже проверенного файла может запустить установщик.
		// Отменённая загрузка не должна запустить его после остановки.
		if matches!(
			action,
			Action::Stop | Action::Quit | Action::Reset | Action::Options(_)
		) {
			self.updates.shutdown().await;
			self.state.updating = false;
		}
		let mut next = self.settings.clone();
		let running = self.engine.is_some();
		let active_index = next.active;
		let message = match action {
			Action::WebEnabled(index, id, enabled) => {
				let input = self.state.web_inputs.get(index).context(t(
					"Вход Telegram WEB изменился",
					"The Telegram WEB listener changed",
					"Telegram WEB 监听器已更改",
				))?;
				ensure!(self.state.web_online(input), WEB_OFFLINE);
				input
					.set_enabled(&id, enabled)
					.map_err(|_| anyhow::anyhow!(WEB_CHANGED))?;
				if enabled { WEB_ENABLED } else { WEB_DISABLED }
			}
			Action::Catalog(snapshot) => {
				let saved = snapshot.is_some();
				next.clients.hub = snapshot;
				self.store.save(&next).await?;
				self.settings = next;
				self.state.clients = Arc::new(self.settings.clients.clone());
				if saved {
					t(
						"Каталог Hub сохранён в Desktop",
						"Hub catalog saved in Desktop",
						"Hub 目录已保存至 Desktop",
					)
				} else {
					t(
						"Подключение к Hub удалено из Desktop",
						"Hub connection removed from Desktop",
						"已从 Desktop 移除 Hub 连接",
					)
				}
			}
			Action::ClientPaths(tool, executable, config) => {
				let form = next.clients.forms.entry(tool).or_default();
				form.executable = executable;
				form.config = config;
				tool.detect(form)?;
				self.store.save(&next).await?;
				self.settings = next;
				self.state.clients = Arc::new(self.settings.clients.clone());
				t(
					"Пути сохранены в Retriever",
					"Paths saved in Retriever",
					"路径已保存至 Retriever",
				)
			}
			Action::Clients(plan) => {
				plan.check()?;
				if let Some(form) = &plan.form {
					next.clients.forms.insert(plan.tool, form.clone());
				}
				next.clients.backups.insert(plan.tool, plan.backup.clone());
				self.store.save(&next).await?;
				self.settings = next;
				self.state.clients = Arc::new(self.settings.clients.clone());
				plan.write()?;
				t(
					"Изменения записаны. Предыдущее состояние сохранено",
					"Changes written. Previous state saved.",
					"更改已写入，之前的状态已保存。",
				)
			}
			Action::Start => {
				let doc = active(next.profile())?.context(t(
					"Нет включённых входов",
					"No listeners enabled",
					"未启用任何监听器",
				))?;
				if next.options.vpn {
					self.start_vpn(&doc).await?;
					t("VPN запущен", "VPN started", "VPN 已启动")
				} else {
					self.activate(doc, None).await?;
					t("Профиль запущен", "Profile started", "配置文件已启动")
				}
			}
			Action::Stop => {
				self.stop().await?;
				t("Остановлено", "Stopped", "已停止")
			}
			Action::Quit => {
				self.state.exit = true;
				self.stop().await?;
				t("Выход", "Exiting", "正在退出")
			}
			Action::Toggle(name) => {
				ensure!(
					!self.state.temporary,
					t(
						"Сначала сохраните временную конфигурацию",
						"Save the temporary configuration first",
						"请先保存临时配置"
					)
				);
				ensure!(
					self.state.listeners.iter().any(|l| l.name == name),
					t("Неизвестный вход", "Unknown listener", "未知监听器")
				);
				let keys = &mut next.profiles[active_index].disabled;
				let enabling = keys.contains(&name);
				if enabling {
					keys.retain(|n| n != &name);
				} else {
					keys.push(name);
				}
				self.commit(next, running || enabling).await?;
				if enabling {
					t("Вход включён", "Listener enabled", "监听器已启用")
				} else {
					t("Вход выключен", "Listener disabled", "监听器已禁用")
				}
			}
			Action::Save(yaml) => {
				ensure!(
					!yaml.trim().is_empty(),
					t("Пустой профиль", "Empty profile", "配置文件为空")
				);
				let p = &mut next.profiles[active_index];
				let names =
					engine::describe_profile(&engine::document(&yaml)?, &p.disabled)?.entries;
				p.yaml = yaml;
				p.subscription = None;
				p.disabled.retain(|n| names.iter().any(|e| e.name == *n));
				self.commit(next, running).await?;
				t("Профиль сохранён", "Profile saved", "配置文件已保存")
			}
			Action::Try(yaml) => {
				self.activate(engine::document(&yaml)?, Some(yaml)).await?;
				t(
					"Временная конфигурация запущена",
					"Temporary configuration started",
					"临时配置已启动",
				)
			}
			Action::Keep => {
				let engine = self.engine.as_ref().context(t(
					"Нет запущенных служб",
					"No services running",
					"没有正在运行的服务",
				))?;
				ensure!(
					self.state.temporary && self.generation == engine.generation(),
					t(
						"Конфигурация уже изменилась",
						"The configuration has already changed",
						"配置已更改"
					)
				);
				let yaml = match self.live.as_ref().and_then(|l| l.yaml.as_ref()) {
					Some(y) => y.clone(),
					None => noyalib::to_string(
						engine
							.current()
							.context(t(
								"Нет активного профиля",
								"No active profile",
								"没有活动配置文件",
							))?
							.as_ref(),
					)?,
				};
				let name = (1..)
					.map(|i| format!("Пробный {i}"))
					.find(|name| next.profiles.iter().all(|p| p.name != *name))
					.unwrap();
				next.add(&name, false)?;
				next.profiles[next.active].yaml = yaml;
				self.commit(next, true).await?;
				t(
					"Сохранено в новом профиле",
					"Saved as a new profile",
					"已保存为新配置文件",
				)
			}
			Action::Restore => {
				if let Some(v) = active(next.profile())? {
					self.activate(v, None).await?;
				} else {
					self.stop().await?;
				}
				t(
					"Стартовый профиль восстановлен",
					"Startup profile restored",
					"启动配置文件已恢复",
				)
			}
			Action::Select(name) => {
				next.active = next
					.profiles
					.iter()
					.position(|p| p.name == name)
					.context(t(
						"Профиль не найден",
						"Profile not found",
						"找不到配置文件",
					))?;
				self.commit(next, running).await?;
				t("Профиль выбран", "Profile selected", "已选择配置文件")
			}
			Action::Preview(link) => {
				self.cancel_preview().await;
				self.transfers.id += 1;
				let id = self.transfers.id;
				self.transfers.previews.spawn(Preview::load(id, link));
				self.state.previewing = true;
				return Ok(None);
			}
			Action::CancelPreview => {
				self.cancel_preview().await;
				return Ok(None);
			}
			Action::Import(id, index, name) => {
				let preview = self
					.state
					.preview
					.as_ref()
					.filter(|p| p.id == id)
					.context(t(
						"Повторите проверку ссылки",
						"Check the link again",
						"请重新检查链接",
					))?;
				let (yaml, subscription) = preview.select(index)?;
				next.add(&name, false)?;
				let p = &mut next.profiles[next.active];
				p.yaml = yaml;
				p.subscription = subscription;
				next.active = active_index;
				self.store.save(&next).await?;
				self.settings = next;
				self.state.profiles = self
					.settings
					.profiles
					.iter()
					.map(|p| p.name.clone())
					.collect();
				self.state.preview = None;
				t(
					"Профиль добавлен без запуска",
					"Profile added without starting it",
					"配置文件已添加，尚未启动",
				)
			}
			Action::RefreshSubscription(name) => {
				ensure!(
					next.profile().name == name,
					t("Профиль изменился", "Profile changed", "配置文件已更改")
				);
				self.refresh_subscription()?;
				t(
					"Обновление подписки…",
					"Refreshing subscription…",
					"正在更新订阅…",
				)
			}
			Action::Unsubscribe(name) => {
				ensure!(
					next.profile().name == name,
					t("Профиль изменился", "Profile changed", "配置文件已更改")
				);
				next.profiles[active_index].subscription = None;
				self.store.save(&next).await?;
				self.settings = next;
				self.state.subscription = None;
				t(
					"Подписка отключена, профиль сохранён",
					"Subscription disabled. Profile saved.",
					"已停用订阅，配置文件已保存。",
				)
			}
			Action::Create(name) => {
				next.add(&name, false)?;
				self.commit(next, false).await?;
				t("Профиль создан", "Profile created", "配置文件已创建")
			}
			Action::Duplicate(name) => {
				next.add(&name, true)?;
				self.commit(next, running).await?;
				t("Профиль скопирован", "Profile duplicated", "配置文件已复制")
			}
			Action::Delete => {
				let last = next.profiles.len() == 1;
				next.delete();
				self.commit(next, false).await?;
				if last {
					self.cancel_preview().await;
					self.state.reset += 1;
				}
				t("Профиль удалён", "Profile deleted", "配置文件已删除")
			}
			Action::Reset => {
				self.cancel_preview().await;
				self.stop().await?;
				if next.options.autostart {
					tray::autostart(false)?;
				}
				let warning = self.store.clear().await?;
				self.state.reset += 1;
				self.state.options_reset += 1;
				self.settings = Settings::default();
				self.state.profile(&self.settings);
				self.state.available = None;
				self.state.logs.clear();
				if let Some(warning) = warning {
					self.state.log(warning, true);
					return Ok(None);
				}
				self.settings.options.locale().select(
					"Настройки сброшены",
					"Settings reset",
					"设置已重置",
				)
			}
			Action::ClearCache => {
				let n = if let Some(engine) = &self.engine {
					engine.clear_cache().await?
				} else {
					engine::clear_cache(&engine::document(&next.profile().yaml)?).await?
				};
				return Ok(Some(tr!(
					"Удалено объектов кеша: {n}",
					"Cached objects removed: {n}",
					"已移除缓存对象：{n}"
				)));
			}
			Action::Doctor => {
				let value = match self.engine.as_ref().and_then(Engine::current) {
					Some(v) => v,
					None => Arc::new(active(next.profile())?.context(t(
						"Нет включённых входов",
						"No listeners enabled",
						"未启用任何监听器",
					))?),
				};
				let lines = engine::diagnose(&value).await?;
				for line in lines {
					let failed = line.ends_with("unavailable");
					self.state.log(line, failed);
				}
				t(
					"Диагностика завершена. Подробности в журнале.",
					"Diagnostics complete. See the activity log for details.",
					"诊断完成。详情请查看日志。",
				)
			}
			Action::Wifi(value) => {
				ensure!(
					value.len() <= 32 && !value.chars().any(char::is_control),
					t(
						"SSID должен занимать до 32 байт",
						"SSID must be at most 32 bytes",
						"SSID 不得超过 32 字节"
					)
				);
				ensure!(
					value.is_empty()
						|| !next
							.profiles
							.iter()
							.enumerate()
							.any(|(i, p)| i != active_index && p.wifi == value),
					t(
						"Эта сеть уже связана с другим профилем",
						"This network is already linked to another profile",
						"此网络已关联其他配置文件"
					)
				);
				next.profiles[active_index].wifi = value.clone();
				self.store.save(&next).await?;
				self.settings = next;
				self.state.wifi = value;
				t(
					"Настройки Wi-Fi сохранены",
					"Wi-Fi settings saved",
					"Wi-Fi 设置已保存",
				)
			}
			Action::Address(i) => {
				let engine = self.engine.as_ref().context(t(
					"Нет запущенных служб",
					"No services running",
					"没有正在运行的服务",
				))?;
				let (ip, ms) = engine
					.address(
						self.generation.context(t(
							"Нет запущенных служб",
							"No services running",
							"没有正在运行的服务",
						))?,
						i,
					)
					.await?;
				return Ok(Some(format!(
					"{} · {ip} · {ms} ms",
					self.state.stats.upstreams[i].name
				)));
			}
			Action::Reconnect(i) => {
				self.engine
					.as_ref()
					.context(t(
						"Нет запущенных служб",
						"No services running",
						"没有正在运行的服务",
					))?
					.reconnect(
						self.generation.context(t(
							"Нет запущенных служб",
							"No services running",
							"没有正在运行的服务",
						))?,
						i,
					)?;
				t(
					"Переподключение SSH запрошено",
					"SSH reconnection requested",
					"已请求重新连接 SSH",
				)
			}
			Action::Check(yaml) => {
				if let Some(doc) = engine::active_listeners(
					engine::document(&yaml)?,
					&self.settings.profile().disabled,
				)? {
					engine::validate(&doc)?;
				}
				t(
					"Конфигурация корректна",
					"Configuration is valid",
					"配置有效",
				)
			}
			Action::ClearLog => {
				self.state.logs.clear();
				self.state.status.clear();
				self.state.error = false;
				return Ok(None);
			}
			Action::Options(o) => {
				#[cfg(target_os = "macos")]
				if o.vpn {
					ensure!(
						crate::apple_vpn::supported(),
						t(
							"Для VPN требуется подписанное расширение Retriever",
							"VPN requires a signed Retriever extension",
							"VPN 需要已签名的 Retriever 扩展"
						)
					);
					crate::apple_vpn::validate(&o)?;
				}
				ensure!(
					!o.vpn || !(o.system_proxy || o.system_dns),
					t(
						"Режим VPN управляет сетью отдельно",
						"VPN mode manages the network separately",
						"VPN 模式单独管理网络"
					)
				);
				ensure!(
					o.vpn == next.options.vpn
						|| !self.state.running && !self.state.recovery_pending,
					t(
						"Сначала остановите службы и восстановите сеть",
						"Stop services and restore the network first",
						"请先停止服务并恢复网络"
					)
				);
				#[cfg(any(windows, target_os = "linux"))]
				if o.vpn {
					crate::vpn::split_options(&o)?;
				}
				let different = o.autostart != self.settings.options.autostart;
				next.options = o.clone();
				let staged = self.store.prepare(&next).await?;
				let result = (|| -> Result<()> {
					self.change_network(&o)?;
					if different {
						tray::autostart(o.autostart)?;
					}
					staged.commit()
				})();
				if let Err(error) = result {
					let rollback = self.change_network(&self.settings.options.clone());
					if different {
						tray::autostart(self.settings.options.autostart)?;
					}
					rollback?;
					return Err(error);
				}
				self.settings = next;
				self.state.options = o;
				self.state.available = None;
				t("Настройки сохранены", "Settings saved", "设置已保存")
			}
			Action::CheckUpdates => {
				ensure!(
					self.updates.is_empty(),
					t(
						"Обновление уже выполняется",
						"Update already in progress",
						"正在更新"
					)
				);
				self.check_updates(false);
				t(
					"Проверяю наличие обновлений…",
					"Checking for updates…",
					"正在检查更新…",
				)
			}
			Action::Update => {
				ensure!(
					!self.state.temporary && !self.state.recovery_pending,
					t(
						"Сначала завершите пробный запуск или восстановите сеть",
						"Finish the trial or restore the network first",
						"请先结束试运行或恢复网络"
					)
				);
				let yaml = self.settings.profile().yaml.clone();
				ensure!(
					self.updates.is_empty(),
					t(
						"Обновление уже выполняется",
						"Update already in progress",
						"正在更新"
					)
				);
				let version = self.state.available.clone().context(t(
					"Сначала проверьте наличие обновлений",
					"Check for updates first",
					"请先检查更新",
				))?;
				let o = self.settings.options.clone();
				self.state.updating = true;
				self.updates.spawn(async move {
					install::prepare_update(&version, &o, &yaml)
						.await
						.map(Update::Downloaded)
				});
				t(
					"Загрузка обновления…",
					"Downloading update…",
					"正在下载更新…",
				)
			}
		};
		Ok(Some(message.into()))
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use tokio::{
		io::{AsyncReadExt, AsyncWriteExt},
		net::{TcpListener, TcpStream},
	};
	fn test_worker(dir: &std::path::Path) -> Worker {
		let settings = Settings::default();
		let mut state = State::default();
		state.profile(&settings);
		let (events, _) = watch::channel(Arc::new(state.clone()));
		Worker {
			settings,
			store: crate::store::fixture(dir),
			state,
			events,
			#[cfg(any(windows, target_os = "linux"))]
			vpn: None,
			engine: None,
			generation: None,
			live: None,
			network: Network::default(),
			updates: Default::default(),
			transfers: Default::default(),
		}
	}
	#[tokio::test]
	async fn status_and_log_follow_the_new_language_without_renaming_profiles() -> Result<()> {
		let _guard = crate::TEST_FORK.read().await;
		let dir = tempfile::tempdir()?;
		let mut settings = Settings::default();
		settings.profiles[0].name = "Работа".into();
		let (mut controller, worker) =
			Controller::start(crate::store::fixture(dir.path()), settings);
		for (code, saved, empty) in [
			("en", "Settings saved", "No listeners enabled"),
			("zh-CN", "设置已保存", "未启用任何监听器"),
			("ru", "Настройки сохранены", "Нет включённых входов"),
		] {
			let mut options = controller.snapshot().options.clone();
			options.language = code.into();
			controller.send(Action::Options(options));
			controller.send(Action::Start);
			let state = tokio::time::timeout(
				Duration::from_secs(5),
				controller
					.state
					.wait_for(|s| s.error && s.options.language == code && !s.busy),
			)
			.await??;
			assert_eq!(state.profile, "Работа");
			assert_eq!(state.status, empty);
			assert!(state.logs.ends_with(&[saved.to_owned(), empty.to_owned()]));
		}
		controller.send(Action::Quit);
		tokio::time::timeout(Duration::from_secs(3), worker).await??;
		Ok(())
	}
	#[tokio::test]
	async fn reset_discards_input_drafts_even_when_saved_values_are_defaults() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let mut w = test_worker(dir.path());
		let before = w.state.clone();
		w.perform(Action::Reset).await?;
		assert!(w.state.options_changed(&before));
		assert!(w.state.wifi_changed(&before));
		Ok(())
	}

	#[tokio::test]
	async fn deleting_the_last_profile_resets_only_profile_inputs() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let mut w = test_worker(dir.path());
		let before = w.state.clone();
		w.perform(Action::Delete).await?;
		assert!(w.state.wifi_changed(&before));
		assert!(!w.state.options_changed(&before));
		Ok(())
	}

	#[tokio::test]
	async fn queued_profile_edits_require_the_revision_displayed_by_the_window() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let mut w = test_worker(dir.path());
		let yaml = "socks: {listen: '127.0.0.1:17890'}\nupstreams: [{type: direct}]";
		w.perform(Action::Save(yaml.into())).await?;
		w.perform(Action::Create("copy".into())).await?;
		let displayed = w.state.clone();
		let mut changed = w.settings.clone();
		changed.active = 0;
		w.commit(changed, false).await?;
		let (commands, mut queue) = mpsc::unbounded_channel();
		let control = Controller {
			commands,
			state: w.events.subscribe(),
		};
		w.publish();
		for action in [
			Action::WebEnabled(0, "stale".into(), false),
			Action::Delete,
			Action::Save(yaml.replace("socks:", "http:")),
			Action::Wifi("other".into()),
			Action::Toggle("socks".into()),
		] {
			control.send_from(&displayed, action);
			let (revision, action) = queue.try_recv()?;
			assert!(w.dispatch(revision, action).await.is_err());
		}
		let settings = w.store.load().await?;
		assert_eq!(settings.profiles.len(), 2);
		assert_eq!(settings.profile().name, "Основной");
		assert_eq!(settings.profile().yaml, yaml);
		assert!(settings.profile().wifi.is_empty() && settings.profile().disabled.is_empty());
		w.perform(Action::Select("copy".into())).await?;
		assert!(
			w.dispatch(displayed.revision, Action::Delete)
				.await
				.is_err()
		);
		w.dispatch(w.state.revision, Action::Delete).await?;
		assert_eq!(w.store.load().await?.profiles.len(), 1);
		Ok(())
	}

	#[tokio::test]
	async fn named_web_access_requires_an_active_saved_listener() -> Result<()> {
		let _guard = crate::TEST_FORK.read().await;
		let dir = tempfile::tempdir()?;
		let mut w = test_worker(dir.path());
		let address = TcpListener::bind("127.0.0.1:0").await?.local_addr()?;
		let cert = rcgen::generate_simple_self_signed(vec!["desktop.example.org".into()])?;
		let pem = |file: &str, kind: &str, bytes: &[u8]| -> Result<std::path::PathBuf> {
			use base64::{Engine as _, engine::general_purpose::STANDARD};
			let path = dir.path().join(file);
			std::fs::write(
				&path,
				format!(
					"-----BEGIN {kind}-----\n{}\n-----END {kind}-----\n",
					STANDARD.encode(bytes)
				),
			)?;
			Ok(path)
		};
		let secret = "dd000102030405060708090a0b0c0d0e0f";
		let yaml = serde_json::json!({
			"listeners":[{"name":"tg","type":"telegramWeb","domain":"desktop.example.org",
				"listen":address, "site":{"theme":"ceramics"},
				"keys":[{"name":"laptop","secret":secret},{"name":"phone","secret":"dd101112131415161718191a1b1c1d1e1f"}],
				"tls":{"mode":"manual","cert":pem("test.pem","CERTIFICATE",cert.cert.der())?,
					"key":pem("test.key","PRIVATE KEY",&cert.signing_key.serialize_der())?}}],
			"upstreams":[{"type":"direct"}],
		}).to_string();
		// Подставлять значения процесса в самом тесте не требуется. Проверяем
		// соответствие исходного и развёрнутого документов, как в профиле.
		let expanded = engine::document(&yaml)?;
		let web = engine::describe(&expanded)?.web_inputs;
		let template = yaml
			.replace(secret, "${LAPTOP_SECRET}")
			.replace(&address.to_string(), "${WEB_LISTEN}");
		let exports = exportable_keys(&template, &expanded, &web);
		assert_eq!(exports[0], HashSet::from(["phone".to_owned()]));
		let no_domain = yaml.replace("desktop.example.org", "${WEB_HOST}");
		assert!(exportable_keys(&no_domain, &expanded, &web)[0].is_empty());
		w.perform(Action::Save(yaml.clone())).await?;
		assert_eq!(w.state.web_inputs.len(), 1);
		let input = &w.state.web_inputs[0];
		let offline = input.list()?;
		assert_eq!(offline.len(), 2);
		let key = offline.iter().find(|k| k.name == "laptop").unwrap();
		let link = input.link(&key.id)?;
		assert!(
			link.as_str() == format!("tg://webproxy?server=desktop.example.org&secret={secret}")
		);
		let png = dir.path().join("access.png");
		std::fs::write(&png, retriever_core::qr::png(&link)?)?;
		assert!(crate::subscription::read_qr(&png)? == *link);
		assert!(
			w.perform(Action::WebEnabled(0, key.id.clone(), false))
				.await
				.is_err()
		);
		w.perform(Action::Start).await?;
		let input = w.state.web_inputs[0].clone();
		assert!(w.state.web_online(&input));
		let laptop = || -> Result<engine::WebKey> {
			input
				.list()?
				.into_iter()
				.find(|key| key.name == "laptop")
				.context("missing laptop")
		};
		let current = laptop()?;
		w.perform(Action::WebEnabled(0, current.id.clone(), false))
			.await?;
		let disabled = laptop()?;
		assert!(!disabled.enabled && input.link(&disabled.id).is_err());
		assert!(
			input
				.list()?
				.iter()
				.any(|key| key.name == "phone" && key.enabled)
		);
		assert!(
			w.perform(Action::WebEnabled(0, current.id, true))
				.await
				.is_err()
		);
		w.perform(Action::WebEnabled(0, disabled.id, true)).await?;
		assert!(laptop()?.enabled);
		w.perform(Action::WebEnabled(0, laptop()?.id, false))
			.await?;
		w.perform(Action::Stop).await?;
		assert!(w.state.yaml == yaml && w.store.load().await?.profile().yaml == yaml);
		w.perform(Action::Start).await?;
		assert!(w.state.web_inputs[0].list()?.iter().all(|key| key.enabled));
		w.perform(Action::Stop).await?;
		Ok(())
	}

	#[tokio::test]
	async fn disabled_listeners_do_not_occupy_ports_when_editing_a_running_profile() -> Result<()> {
		let _guard = crate::TEST_FORK.read().await;
		let root = tempfile::tempdir()?;
		let mut w = test_worker(root.path());
		let addr = TcpListener::bind("127.0.0.1:0").await?.local_addr()?;
		let yaml = format!(
			"socks: {{listen: '{addr}'}}\nhttp: {{listen: '127.0.0.1:1'}}\nupstreams: [{{type: direct}}]"
		);
		w.perform(Action::Save(yaml.clone())).await?;
		w.perform(Action::Toggle("http".into())).await?;
		w.perform(Action::Start).await?;
		let changed = yaml.replace("127.0.0.1:1'", &format!("{addr}'"));
		w.perform(Action::Check(changed.clone())).await?;
		w.perform(Action::Save(changed.clone())).await?;
		assert_eq!(w.state.listeners.len(), 2);
		assert!(w.state.running && w.state.disabled == ["http"]);
		assert!(w.perform(Action::Toggle("http".into())).await.is_err());
		assert!(w.state.running && w.state.disabled == ["http"]);
		assert!(w.store.load().await?.profile().yaml == changed);
		let mut socket = TcpStream::connect(addr).await?;
		socket.write_all(&[5, 1, 0]).await?;
		assert_eq!(socket.read_u16().await?, 0x0500);
		drop(socket);
		w.perform(Action::Stop).await?;
		Ok(())
	}

	#[tokio::test]
	async fn vpn_actions_respect_the_running_mode_and_saved_profile() -> Result<()> {
		let _guard = crate::TEST_FORK.read().await;
		let root = tempfile::tempdir()?;
		let mut w = test_worker(root.path());
		let addr = TcpListener::bind("127.0.0.1:0").await?.local_addr()?;
		let doc = format!("upstreams: [{{type: direct}}]\nsocks: {{listen: '{addr}'}}");
		w.perform(Action::Save(doc.clone())).await?;
		w.perform(Action::Start).await?;
		let mut next = Options {
			vpn: true,
			..w.settings.options.clone()
		};
		assert!(w.perform(Action::Options(next.clone())).await.is_err());
		assert!(w.state.running && !w.settings.options.vpn);
		w.perform(Action::Stop).await?;
		next.system_proxy = true;
		assert!(w.perform(Action::Options(next.clone())).await.is_err());
		#[cfg(any(windows, target_os = "linux"))]
		{
			next.system_proxy = false;
			w.perform(Action::Options(next)).await?;
			assert!(w.perform(Action::Start).await.is_err());
			assert!(w.perform(Action::Toggle("socks".into())).await.is_err());
			assert!(w.perform(Action::Try(doc.clone())).await.is_err());
			assert!(
				!w.state.running && !w.state.recovery_pending && !crate::vpn::pending(root.path())
			);
			assert!(w.store.load().await?.options.vpn);
		}
		Ok(())
	}

	#[cfg(target_os = "linux")]
	#[tokio::test]
	#[ignore = "requires isolated Linux network, TUN, iproute2 and nftables"]
	async fn vpn_desktop_routes_tcp_and_recovers_after_interruption() -> Result<()> {
		if !crate::vpn::isolated()? {
			return Ok(());
		}
		let ip = |args: &[&str]| -> Result<()> {
			ensure!(
				std::process::Command::new("ip")
					.args(args)
					.status()?
					.success(),
				"ip failed"
			);
			Ok(())
		};
		ip(&["link", "add", "uplink", "type", "dummy"])?;
		ip(&["addr", "add", "192.0.2.3/24", "dev", "uplink"])?;
		ip(&["link", "set", "uplink", "up"])?;
		ip(&["route", "add", "default", "dev", "uplink"])?;
		let root = tempfile::tempdir()?;
		let mut w = test_worker(root.path());
		let proxy = TcpListener::bind("127.0.0.1:0").await?;
		let yaml = format!(
			"upstreams: [{{type: http, address: '{}'}}]\nlisteners: [{{name: apps, type: mixed, listen: '127.0.0.1:17890'}}]",
			proxy.local_addr()?
		);
		w.perform(Action::Save(yaml.clone())).await?;
		w.perform(Action::Options(Options {
			vpn: true,
			auto_connect: true,
			..w.settings.options.clone()
		}))
		.await?;
		w.startup().await?;
		assert!(w.state.running && w.state.vpn_active && w.engine.is_none());
		assert!(crate::vpn::pending(root.path()));
		assert!(TcpStream::connect("127.0.0.1:17890").await.is_err());
		assert!(w.perform(Action::Save("invalid".into())).await.is_err());
		assert!(w.perform(Action::CheckUpdates).await.is_err());
		assert!(w.perform(Action::Duplicate("copy".into())).await.is_err());
		assert_eq!(w.store.load().await?.profile().yaml, yaml);
		let relay = async || -> Result<()> {
			let mut client = TcpStream::connect("198.51.100.27:8443").await?;
			let (mut endpoint, _) = proxy.accept().await?;
			let mut header = Vec::new();
			while !header.ends_with(b"\r\n\r\n") {
				header.push(endpoint.read_u8().await?);
			}
			assert!(header.starts_with(b"CONNECT 198.51.100.27:8443 "));
			endpoint.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await?;
			client.write_all(b"ping").await?;
			let mut data = [0; 4];
			endpoint.read_exact(&mut data).await?;
			assert_eq!(&data, b"ping");
			endpoint.write_all(b"pong").await?;
			client.read_exact(&mut data).await?;
			assert_eq!(&data, b"pong");
			Ok(())
		};
		let send = || std::net::UdpSocket::bind("0.0.0.0:0")?.send_to(b"test", "198.51.100.27:53");
		tokio::time::timeout(Duration::from_secs(5), relay()).await??;
		w.vpn.as_mut().unwrap().interrupt().await;
		assert!(w.refresh().await.is_err());
		assert!(w.state.running && w.state.vpn_blocked && !w.state.vpn_active);
		assert_eq!(
			send().unwrap_err().kind(),
			std::io::ErrorKind::PermissionDenied
		);
		w.recover_vpn().await;
		assert!(
			w.state.vpn_active && !w.state.vpn_blocked,
			"{}",
			w.state.status
		);
		tokio::time::timeout(Duration::from_secs(5), relay()).await??;
		w.perform(Action::Stop).await?;
		assert!(!w.state.running && !crate::vpn::pending(root.path()));
		send()?;
		w.perform(Action::Start).await?;
		w.vpn.as_mut().unwrap().interrupt().await;
		drop(w);
		let mut after = test_worker(root.path());
		after.settings = after.store.load().await?;
		assert!(after.startup().await.is_err());
		assert!(after.state.recovery_pending && after.state.vpn_blocked && !after.state.running);
		assert_eq!(
			send().unwrap_err().kind(),
			std::io::ErrorKind::PermissionDenied
		);
		after.perform(Action::Stop).await?;
		assert!(
			!after.state.recovery_pending
				&& !after.state.vpn_blocked
				&& !crate::vpn::pending(root.path())
		);
		send()?;
		Ok(())
	}

	#[tokio::test]
	async fn profile_activation_preserves_a_channel_and_rolls_back_invalid_changes() -> Result<()> {
		let _guard = crate::TEST_FORK.read().await;
		let root = tempfile::tempdir()?;
		let mut worker = test_worker(root.path());
		let target = TcpListener::bind("127.0.0.1:0").await?;
		let a = TcpListener::bind("127.0.0.1:0").await?;
		let b = TcpListener::bind("127.0.0.1:0").await?;
		let (tcp, socks) = (a.local_addr()?, b.local_addr()?);
		let yaml = format!(
			"upstreams: [{{type: direct}}]\nlisteners:\n  - {{name: stable, type: tunnel, listen: '{tcp}', target: '{}'}}\n  - {{name: aux, type: socks5, listen: '{socks}'}}\n",
			target.local_addr()?
		);
		worker.perform(Action::Save(yaml.clone())).await?;
		assert!(worker.engine.is_none());
		drop((a, b));
		tokio::time::timeout(Duration::from_secs(8), async {
			worker.perform(Action::Start).await?;
			let mut conn = TcpStream::connect(tcp).await?;
			let (mut remote, _) = target.accept().await?;
			worker.perform(Action::Toggle("aux".into())).await?;
			assert!(TcpStream::connect(socks).await.is_err());
			let blocked = TcpListener::bind("127.0.0.1:0").await?;
			let broken = yaml.replace(&socks.to_string(), &blocked.local_addr()?.to_string());
			assert!(worker.perform(Action::Try(broken)).await.is_err());
			conn.write_u8(7).await?;
			assert_eq!(remote.read_u8().await?, 7);
			worker.refresh().await?;
			assert_eq!(worker.state.listeners[0].active, 1);
			assert_eq!(worker.state.stats.totals.active, 1);
			assert_eq!(worker.state.stats.upstreams[0].traffic.active, 1);
			let stamp = worker.state.history.current().at_ms;
			assert!(stamp > 0);
			worker.engine.as_ref().unwrap().recover();
			worker.refresh().await?;
			assert!(worker.state.history.current().at_ms >= stamp);
			remote.write_u8(9).await?;
			assert_eq!(conn.read_u8().await?, 9);
			drop((remote, conn));
			worker.perform(Action::Stop).await?;
			assert!(!worker.state.running);
			assert_eq!(worker.state.history.current().at_ms, 0);
			assert_eq!(worker.state.stats.totals.active, 0);
			let saved = crate::store::fixture(root.path()).load().await?;
			assert_eq!(saved.profile().disabled, vec!["aux"]);
			assert_eq!(saved.profile().yaml, yaml);
			Ok::<_, anyhow::Error>(())
		})
		.await??;
		Ok(())
	}

	#[tokio::test]
	async fn trial_is_ephemeral_until_explicitly_saved() -> Result<()> {
		let _guard = crate::TEST_FORK.read().await;
		let root = tempfile::tempdir()?;
		let mut worker = test_worker(root.path());
		let addr = TcpListener::bind("127.0.0.1:0").await?.local_addr()?;
		let doc = format!("upstreams: [{{type: direct}}]\nsocks: {{listen: '{addr}'}}");
		worker.perform(Action::Try(doc.clone())).await?;
		assert!(worker.state.temporary);
		assert!(worker.store.load().await?.profile().yaml.is_empty());
		worker.perform(Action::Keep).await?;
		assert!(!worker.state.temporary);
		assert_eq!(worker.store.load().await?.profile().yaml, doc);
		assert_eq!(worker.settings.profiles.len(), 2);
		worker.perform(Action::Quit).await?;
		assert!(worker.state.exit);
		assert!(TcpStream::connect(addr).await.is_err());
		Ok(())
	}

	#[test]
	fn disabled_forwards_do_not_change_other_names() -> Result<()> {
		let mut p = Profile {
			subscription: None,
			name: "profile".into(),
			wifi: String::new(),
			yaml: "
upstreams:
- type: ssh
  host: relay.test
  username: me
  agent: true
  reverse: [{listen: '127.0.0.1:8081', target: '127.0.0.1:8080'}]
tunnels:
- {listen: '127.0.0.1:9001', target: 'remote.test:81'}
- {listen: '127.0.0.1:9002', target: 'remote.test:82'}
"
			.into(),
			disabled: vec!["tunnel-1".into(), "reverse:1:8081".into()],
		};
		let entries = engine::describe(&active(&p)?.unwrap())?.entries;
		assert_eq!(entries.len(), 1);
		assert_eq!(entries[0].name, "tunnel-2");
		p.disabled.push("tunnel-2".into());
		assert!(active(&p)?.is_none());
		Ok(())
	}

	#[test]
	fn disabling_legacy_mirror_removes_dependent_cache() -> Result<()> {
		let profile=Profile{subscription:None,wifi:String::new(),name:"profile".into(),yaml:"socks: {listen: '127.0.0.1:1044'}\nmirror: {listen: '127.0.0.1:4567', publicUrl: 'http://127.0.0.1:4567', auth: {enabled: false}}\nupstreams: [{type: direct}]\ncache: {enabled: true, ttl: 30s}".into(),disabled:vec!["mirror".into()]};
		let doc = active(&profile)?.unwrap();
		assert!(doc.get("cache").is_none());
		assert_eq!(engine::describe(&doc)?.entries.len(), 1);
		Ok(())
	}

	#[tokio::test]
	async fn incompatible_system_proxy_never_replaces_a_listener() -> Result<()> {
		let _guard = crate::TEST_FORK.read().await;
		let dir = tempfile::tempdir()?;
		let mut w = test_worker(dir.path());
		let a = TcpListener::bind("127.0.0.1:0").await?;
		let b = TcpListener::bind("127.0.0.1:0").await?;
		let (http, socks) = (a.local_addr()?, b.local_addr()?);
		let original = format!("upstreams: [{{type: direct}}]\nhttp: {{listen: '{http}'}}");
		let trial = format!("upstreams: [{{type: direct}}]\nsocks: {{listen: '{socks}'}}");
		drop((a, b));
		w.perform(Action::Save(trial.clone())).await?;
		w.settings.options.system_proxy = true;
		assert!(w.perform(Action::Start).await.is_err());
		assert!(TcpStream::connect(socks).await.is_err());
		assert!(!w.state.running);
		w.settings.options.system_proxy = false;
		w.perform(Action::Save(original)).await?;
		w.perform(Action::Start).await?;
		w.settings.options.system_proxy = true;
		assert!(w.perform(Action::Try(trial)).await.is_err());
		assert!(TcpStream::connect(socks).await.is_err());
		assert!(TcpStream::connect(http).await.is_ok());
		assert!(w.state.running && !w.state.temporary);
		w.perform(Action::Stop).await?;
		Ok(())
	}

	#[tokio::test]
	async fn broken_journal_does_not_prevent_stop_and_exit() -> Result<()> {
		let _guard = crate::TEST_FORK.read().await;
		for quit in [false, true] {
			let dir = tempfile::tempdir()?;
			let mut w = test_worker(dir.path());
			let addr = TcpListener::bind("127.0.0.1:0").await?.local_addr()?;
			w.perform(Action::Try(format!(
				"upstreams: [{{type: direct}}]\nsocks: {{listen: '{addr}'}}"
			)))
			.await?;
			let journal = dir.path().join("system-restore.json");
			std::fs::write(&journal, b"[")?;
			assert!(
				w.perform(if quit { Action::Quit } else { Action::Stop })
					.await
					.is_err()
			);
			assert!(!w.state.running && w.engine.is_none());
			assert_eq!(w.state.exit, quit);
			assert!(TcpStream::connect(addr).await.is_err());
			assert_eq!(std::fs::read(journal)?, b"[");
		}
		Ok(())
	}

	#[tokio::test]
	async fn failed_keep_retains_trial_and_allows_retry() -> Result<()> {
		let _guard = crate::TEST_FORK.read().await;
		let dir = tempfile::tempdir()?;
		let mut w = test_worker(dir.path());
		let addr = TcpListener::bind("127.0.0.1:0").await?.local_addr()?;
		let yaml = format!("upstreams: [{{type: direct}}]\nsocks: {{listen: '{addr}'}}");
		w.perform(Action::Try(yaml.clone())).await?;
		let mut stream = TcpStream::connect(addr).await?;
		let invalid = dir.path().join("settings.json");
		std::fs::create_dir(&invalid)?;
		assert!(w.perform(Action::Keep).await.is_err());
		assert!(w.state.running && w.state.temporary);
		assert!(w.engine.as_ref().unwrap().temporary());
		stream.write_all(&[5, 1, 0]).await?;
		assert_eq!(stream.read_u16().await?, 0x500);
		drop(stream);
		std::fs::remove_dir(invalid)?;
		w.perform(Action::Keep).await?;
		assert_eq!(w.store.load().await?.profile().yaml, yaml);
		w.perform(Action::Quit).await?;
		Ok(())
	}

	#[tokio::test]
	async fn cold_trial_sets_temporary_flag_in_dashboard() -> Result<()> {
		let _guard = crate::TEST_FORK.read().await;
		let dir = tempfile::tempdir()?;
		let mut w = test_worker(dir.path());
		let addr = TcpListener::bind("127.0.0.1:0").await?.local_addr()?;
		w.perform(Action::Try(format!("dashboard: {{listen: '{addr}'}}")))
			.await?;
		assert!(w.state.temporary);
		let mut s = TcpStream::connect(addr).await?;
		s.write_all(b"GET /stats.json HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
			.await?;
		let mut msg = String::new();
		s.read_to_string(&mut msg).await?;
		let stats: serde_json::Value = serde_json::from_str(msg.split_once("\r\n\r\n").unwrap().1)?;
		assert_eq!(stats["temporary"], true);
		w.perform(Action::Restore).await?;
		assert!(!w.state.running);
		Ok(())
	}

	#[tokio::test]
	async fn preview_needs_confirmation_and_import_preserves_the_active_profile() -> Result<()> {
		let _guard = crate::TEST_FORK.read().await;
		let dir = tempfile::tempdir()?;
		let addr = TcpListener::bind("127.0.0.1:0").await?.local_addr()?;
		let mut settings = Settings::default();
		settings.profiles[0].yaml =
			format!("upstreams: [{{type: direct}}]\nsocks: {{listen: '{addr}'}}");
		let (mut controller, worker) =
			Controller::start(crate::store::fixture(dir.path()), settings);
		controller.send(Action::Start);
		controller.send(Action::Preview("socks5://u:secret@a.example:1080".into()));
		let preview = tokio::time::timeout(
			Duration::from_secs(5),
			controller.state.wait_for(|s| s.preview.is_some()),
		)
		.await??
		.clone();
		assert!(preview.running && preview.profiles.len() == 1);
		let id = preview.preview.as_ref().unwrap().id;
		controller.send(Action::Import(id + 1, 0, "stale".into()));
		controller.send(Action::Import(id, 0, "new".into()));
		let saved = tokio::time::timeout(
			Duration::from_secs(5),
			controller.state.wait_for(|s| s.profiles.len() > 1),
		)
		.await??
		.clone();
		assert!(saved.preview.is_none() && saved.running && saved.profile == preview.profile);
		assert!(saved.profiles[1] == "new" && saved.logs.iter().all(|l| !l.contains("secret")));
		assert!(TcpStream::connect(addr).await.is_ok());
		let settings = crate::store::fixture(dir.path()).load().await?;
		assert!(settings.active == 0 && settings.profiles[1].yaml.contains("a.example"));
		assert!(settings.profiles[1].subscription.is_none());
		controller.send(Action::Quit);
		tokio::time::timeout(Duration::from_secs(3), worker).await??;
		Ok(())
	}

	#[tokio::test]
	async fn subscription_keeps_the_last_saved_profile_on_failure_and_can_be_detached() -> Result<()>
	{
		let _guard = crate::TEST_FORK.read().await;
		let dir = tempfile::tempdir()?;
		let mut w = test_worker(dir.path());
		let endpoint = TcpListener::bind("127.0.0.1:0").await?;
		let url = url::Url::parse(&format!("https://{}/private-token", endpoint.local_addr()?))?;
		let old = retriever_core::profile::import("socks5://u:old@a.example:1080")?;
		w.state.preview = Some(Arc::new(Preview::new(7, Some(url), vec![old.clone()])));
		w.perform(Action::Import(7, 0, "feed".into())).await?;
		w.perform(Action::Select("feed".into())).await?;
		assert!(
			!w.state
				.subscription
				.as_ref()
				.unwrap()
				.contains("private-token")
		);
		assert!(
			!std::fs::read_to_string(dir.path().join("settings.json"))?.contains("private-token")
		);
		assert!(
			w.perform(Action::Unsubscribe("other".into()))
				.await
				.is_err()
		);
		w.perform(Action::RefreshSubscription("feed".into()))
			.await?;
		let (socket, _) = tokio::time::timeout(Duration::from_secs(3), endpoint.accept()).await??;
		drop(socket);
		let error = w.transfers.reloads.join_next().await.unwrap()?.unwrap_err();
		assert!(!format!("{error:#}").contains("private-token"));
		assert!(w.replace_subscription("invalid".into()).await.is_err());
		assert!(w.store.load().await?.profile().yaml == old.yaml);
		let new = retriever_core::profile::import("socks5://u:new@a.example:1080")?;
		w.replace_subscription(new.yaml.clone()).await?;
		assert!(!w.state.running && w.state.yaml == new.yaml);
		w.perform(Action::Duplicate("copy".into())).await?;
		assert!(w.settings.profile().subscription.is_none());
		w.perform(Action::Select("feed".into())).await?;
		w.perform(Action::Unsubscribe("feed".into())).await?;
		let stored = w.store.load().await?;
		assert!(stored.profile().yaml == new.yaml && stored.profile().subscription.is_none());
		Ok(())
	}

	#[tokio::test]
	async fn subscription_timer_retries_and_switching_profiles_cancels_the_download() -> Result<()>
	{
		let _guard = crate::TEST_FORK.read().await;
		let dir = tempfile::tempdir()?;
		let endpoint = TcpListener::bind("127.0.0.1:0").await?;
		let addr = url::Url::parse(&format!("https://{}/token-secret", endpoint.local_addr()?))?;
		let upstream = retriever_core::profile::import("socks5://u:secret@a.example:1080")?;
		let (yaml, subscription) = Preview::new(1, Some(addr), vec![upstream]).select(0)?;
		let mut settings = Settings::default();
		settings.add("feed", false)?;
		settings.profiles[1].yaml = yaml.clone();
		settings.profiles[1].subscription = subscription;
		let mut store = crate::store::fixture(dir.path());
		store.save(&settings).await?;
		let (mut controller, worker) = Controller::start(store, settings);
		let limit = Duration::from_secs(5);
		let (socket, _) = tokio::time::timeout(limit, endpoint.accept()).await??;
		drop(socket);
		let failed = tokio::time::timeout(limit, controller.state.wait_for(|s| s.error))
			.await??
			.clone();
		assert!(failed.yaml == yaml && !failed.status.contains("secret"));
		tokio::time::pause();
		tokio::time::advance(Duration::from_secs(6 * 3600)).await;
		tokio::time::resume();
		let (mut socket, _) = tokio::time::timeout(limit, endpoint.accept()).await??;
		let mut hello = [0; 5];
		socket.read_exact(&mut hello).await?;
		assert_eq!(hello[0], 22);
		controller.send(Action::Select("Основной".into()));
		tokio::time::timeout(limit, async {
			let _ = socket.read_to_end(&mut vec![]).await;
		})
		.await?;
		let state = controller.snapshot();
		assert!(state.profile == "Основной" && state.subscription.is_none());
		assert!(crate::store::fixture(dir.path()).load().await?.profiles[1].yaml == yaml);
		controller.send(Action::Quit);
		tokio::time::timeout(limit, worker).await??;
		Ok(())
	}

	#[tokio::test]
	async fn stalled_version_check_does_not_block_stop_or_quit() -> Result<()> {
		let _guard = crate::TEST_FORK.read().await;
		let dir = tempfile::tempdir()?;
		let endpoint = TcpListener::bind("127.0.0.1:0").await?;
		let addr = TcpListener::bind("127.0.0.1:0").await?.local_addr()?;
		let mut settings = Settings::default();
		settings.profiles[0].yaml =
			format!("upstreams: [{{type: direct}}]\nsocks: {{listen: '{addr}'}}");
		settings.options.update_proxy = format!("http://{}", endpoint.local_addr()?);
		let (controller, worker) = Controller::start(crate::store::fixture(dir.path()), settings);
		controller.send(Action::Start);
		controller.send(Action::CheckUpdates);
		let (_socket, _) =
			tokio::time::timeout(Duration::from_secs(5), endpoint.accept()).await??;
		assert!(controller.snapshot().running);
		controller.send(Action::Stop);
		controller.send(Action::Quit);
		tokio::time::timeout(Duration::from_secs(2), worker).await??;
		assert!(controller.snapshot().exit);
		assert!(TcpStream::connect(addr).await.is_err());
		Ok(())
	}
}
