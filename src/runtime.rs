use crate::{language::t, tr};
mod ports;
#[cfg(target_os = "linux")]
use crate::reverse_health;
use crate::{
	cache::Cache,
	config::{self, Config, Upstream},
	net::Network,
	smart_dns::rules::Rules,
	telegram,
};
use anyhow::{Context, Result, bail};
use noyalib::Value;
use ports::Worker;
use std::{
	fmt,
	io::ErrorKind,
	net::SocketAddr,
	sync::{Arc, Weak},
	time::{Duration, Instant},
};
use tokio::sync::{Notify, OwnedMutexGuard, broadcast, mpsc, oneshot, watch};

#[cfg(not(unix))]
pub async fn signal() -> Result<()> {
	tokio::signal::ctrl_c().await?;
	Ok(())
}

#[cfg(unix)]
pub async fn signal() -> Result<()> {
	use tokio::signal::unix::{SignalKind, signal};
	let mut term = signal(SignalKind::terminate())?;
	let mut interrupt = signal(SignalKind::interrupt())?;
	tokio::select! {_=term.recv()=>(),_=interrupt.recv()=>()}
	Ok(())
}

pub fn disable_forwards(cfg: &mut Config) {
	for upstream in &mut cfg.upstreams {
		if let Upstream::Ssh(s) = upstream {
			s.reverse.clear();
			s.pool.min_connections = 0;
		}
	}
}

// Только управление живёт дольше тестируемых служб. Его SSH-пул не публикует порты.
pub async fn run(document: Value) -> Result<()> {
	run_with(document, None).await
}

pub(crate) async fn run_with(document: Value, local: Option<&std::path::Path>) -> Result<()> {
	let mut cfg = config::parse(&document)?;
	let updates = cfg.updates.enabled.then(|| document.clone());
	#[cfg(target_os = "linux")]
	let reverse = reverse_health::address(&cfg)?;
	#[cfg(not(target_os = "linux"))]
	let reverse = None;
	#[cfg(unix)]
	let shutdown = {
		use tokio::signal::unix::{SignalKind, signal};
		let mut term = signal(SignalKind::terminate())?;
		let mut interrupt = signal(SignalKind::interrupt())?;
		async move {
			tokio::select! {_=term.recv()=>true,_=interrupt.recv()=>true}
		}
	};
	#[cfg(not(unix))]
	let shutdown = async {
		let _ = signal().await;
		true
	};
	if local.is_none() && cfg.telegram.is_none() && !cfg.management.controlled() {
		let net = crate::prepare_for(&mut cfg, true)?;
		drop(document);
		let _monitor = updates.map(|doc| crate::updates::monitor(doc, net.metrics.clone()));
		let mut worker = Worker::default();
		tokio::pin!(shutdown);
		tokio::select! {
			_=&mut shutdown=>return Ok(()),
			result=worker.deploy(cfg,net,reverse,false)=>{result?;},
		}
		return tokio::select! {
			_=shutdown=>worker.stop(true).await,
			result=worker.failure()=>result,
		};
	}
	// Клиент может подключиться сразу после первого сообщения о готовности порта.
	#[cfg(target_os = "linux")]
	let socket = local.and_then(crate::local::bind);
	let bot = if cfg.telegram.is_some() {
		Some(Management::prepare(&mut cfg)?)
	} else {
		None
	};
	tokio::pin!(shutdown);
	let (_, mut server) = tokio::select! {
		_ = &mut shutdown => return Ok(()),
		result=Supervisor::new(document, reverse)=>result?,
	};
	let _monitor = updates.map(|doc| {
		crate::updates::monitor(doc, server.control.current().unwrap().net.metrics.clone())
	});
	if let Some(bot) = bot {
		server.attach(bot);
	}
	#[cfg(target_os = "linux")]
	let _listener = socket.and_then(|socket| crate::local::listen(socket, server.control.clone()));
	server.run(shutdown).await
}

#[derive(PartialEq)]
enum ManagementRoute {
	Direct(config::Fingerprint),
	Via(Vec<config::Fingerprint>),
}

pub(crate) struct Management {
	route: ManagementRoute,
	bot: telegram::Config,
	transport: Arc<Network>,
	info: telegram::Info,
}

impl Management {
	pub(crate) fn prepare(cfg: &mut Config) -> Result<Self> {
		let mut info = telegram::Info::new(cfg)?;
		let bot = cfg.telegram.take().unwrap();
		disable_forwards(cfg);
		let (route, transport) = match info.direct.take() {
			Some(direct) => (ManagementRoute::Direct(cfg.dns_identity()), direct),
			None => {
				let via = config::resolve(&cfg.names, bot.via.as_deref())?;
				// Отпечатки выходов уже содержат параметры DNS и метаданные файлов ключей.
				let route = ManagementRoute::Via(via.iter().map(|&i| cfg.identities[i]).collect());
				let mut exits = std::mem::take(&mut cfg.upstreams)
					.into_iter()
					.map(Some)
					.collect::<Vec<_>>();
				let net = Network::new(
					via.into_iter().map(|i| exits[i].take().unwrap()).collect(),
					false,
					true,
					false,
					&cfg.dns,
				)?;
				(route, net)
			}
		};
		Ok(Self {
			route,
			bot,
			transport,
			info,
		})
	}
}

struct RunningBot {
	route: ManagementRoute,
	task: tokio_util::task::AbortOnDropHandle<Result<()>>,
}

#[derive(Clone)]
pub struct Trial {
	pub id: u64,
	pub until: tokio::time::Instant,
	pub(crate) admin: i64,
	previous_overlay: Option<Arc<crate::management::Overlay>>,
	before: Arc<Value>,
	was_temporary: bool,
}

#[derive(Clone)]
pub struct View {
	#[cfg(target_os = "linux")]
	pub ready: bool,
	pub generation: u64,
	pub trial: Option<Trial>,
	pub document: Arc<Value>,
	pub temporary: bool,
	pub info: Option<telegram::Info>,
	pub net: Arc<Network>,
	pub cache: Option<Weak<Cache>>,
	pub rules: Option<Arc<Rules>>,
	pub started: Instant,
	pub certificates: Arc<crate::dashboard::Certificates>,
	pub(crate) hub: Option<Arc<crate::management::Hub>>,
	pub(crate) agent: Option<Arc<crate::management::Agent>>,
	pub(crate) overlay: Option<Arc<crate::management::Overlay>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Bind(pub &'static str, pub SocketAddr);

impl fmt::Display for Bind {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		if self.0 == "TCP" {
			write!(f, "bind {}", self.1)
		} else {
			write!(f, "bind {} {}", self.0, self.1)
		}
	}
}

// В цепочке ошибок могут быть пути к ключам, URL с токенами и значения YAML.
// Через канал управления передаём только категорию и адрес локального входа.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Failure {
	Bind(Bind, ErrorKind),
	MissingFile,
	Permission,
	Tls,
	Timeout,
	Config,
	Start,
}

impl Failure {
	pub(crate) fn classify(error: &anyhow::Error, fallback: Self) -> Self {
		let kind = error
			.chain()
			.find_map(|e| e.downcast_ref::<std::io::Error>())
			.map(std::io::Error::kind);
		if let Some(bind) = error.downcast_ref::<Bind>() {
			return Self::Bind(*bind, kind.unwrap_or(ErrorKind::Other));
		}
		match kind {
			Some(ErrorKind::NotFound) => Self::MissingFile,
			Some(ErrorKind::PermissionDenied) => Self::Permission,
			Some(ErrorKind::TimedOut) => Self::Timeout,
			_ if error.is::<tokio::time::error::Elapsed>() => Self::Timeout,
			_ if error.is::<tokio_rustls::rustls::Error>() => Self::Tls,
			_ => fallback,
		}
	}
}

impl fmt::Display for Failure {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str(match self {
			Self::Bind(Bind(service, addr), kind) => {
				let reason = match kind {
					ErrorKind::AddrInUse => {
						t("адрес уже занят", "address already in use", "地址已被占用")
					}
					ErrorKind::AddrNotAvailable => t(
						"адрес недоступен на этой машине",
						"address unavailable on this machine",
						"本机无法使用此地址",
					),
					ErrorKind::PermissionDenied => {
						t("недостаточно прав", "permission denied", "权限不足")
					}
					_ => t(
						"не удалось открыть порт",
						"could not open port",
						"无法打开端口",
					),
				};
				return f.write_str(&tr!(
					"Вход {service} {addr} — {reason}.",
					"Listener {service} {addr} — {reason}.",
					"入站 {service} {addr} — {reason}。"
				));
			}
			Self::MissingFile => t(
				"Не найден файл или каталог из конфигурации.",
				"A configured file or directory is missing.",
				"找不到配置中指定的文件或目录。",
			),
			Self::Permission => t(
				"Недостаточно прав на доступ к ресурсу.",
				"Insufficient permissions to access the resource.",
				"没有足够的权限访问资源。",
			),
			Self::Tls => t(
				"Ошибка TLS. Проверьте сертификат и закрытый ключ.",
				"TLS error. Check the certificate and private key.",
				"TLS 错误，请检查证书和私钥。",
			),
			Self::Timeout => t("Истекло время ожидания.", "Timed out.", "等待超时。"),
			Self::Config => t(
				"Проверьте параметры конфигурации и учётные данные.",
				"Check the configuration and credentials.",
				"请检查配置参数和凭据。",
			),
			Self::Start => t(
				"Ошибка запуска служб. Проверьте каталоги и источники.",
				"Failed to start services. Check directories and sources.",
				"服务启动失败，请检查目录和来源。",
			),
		})
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
	Stale,
	Kept,
	RolledBack,
	StartupRestored(Failure),
	RetryFailed(Failure),
	Applied,
	Invalid(Failure),
	Restored(Failure),
	Stopped(Failure, Option<Failure>),
}

impl fmt::Display for Outcome {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::Applied => f.write_str(t("Службы запущены с выбранными настройками.", "Services started with the selected settings.", "服务已按所选设置启动。")),
			Self::Stale => f.write_str(t("Состояние уже изменилось. Откройте настройки заново.", "State already changed. Reopen settings.", "状态已改变，请重新打开设置。")),
			Self::Kept => f.write_str(t("Таймер отменён. Временная конфигурация сохранится до перезапуска процесса или ручного возврата.", "Timer cancelled. Temporary settings remain until restart or manual restore.", "计时器已取消。临时配置将保留至进程重启或手动恢复。")),
			Self::RolledBack => f.write_str(t("Предыдущая рабочая конфигурация восстановлена.", "Previous working configuration restored.", "已恢复上一个可用配置。")),
			Self::Invalid(reason) => f.write_str(&tr!("Проверка не прошла. {reason} Настройки не изменены.", "Validation failed. {reason} Settings unchanged.", "验证失败。{reason}设置未更改。")),
			Self::Restored(reason) => f.write_str(&tr!("Запуск не удался. {reason} Предыдущие настройки восстановлены.", "Startup failed. {reason} Previous settings restored.", "启动失败。{reason}已恢复之前的设置。")),
			Self::StartupRestored(reason) => f.write_str(&tr!("Предыдущая конфигурация не запустилась. {reason} Восстановлены стартовые настройки.", "Previous configuration failed to start. {reason} Startup settings restored.", "之前的配置启动失败。{reason}已恢复启动设置。")),
			Self::RetryFailed(reason) => f.write_str(&tr!("Не удалось вернуть предыдущую конфигурацию. {reason} Проверьте активные службы. Таймер больше не действует.", "Could not restore the previous configuration. {reason} Check active services. The timer is no longer active.", "无法恢复之前的配置。{reason}请检查正在运行的服务。计时器已停止。")),
			Self::Stopped(reason, rollback) => {
				f.write_str(&tr!("Запуск не удался. {reason}", "Startup failed. {reason}", "启动失败。{reason}"))?;
				if let Some(issue) = rollback {
					f.write_str(&tr!(" Ошибка восстановления. {issue}", " Restore failed. {issue}", " 恢复失败。{issue}"))?;
				}
				f.write_str(t(" Службы остановлены. Исправьте черновик или верните стартовые настройки.", " Services stopped. Fix the draft or restore startup settings.", " 服务已停止。请修正草稿或恢复启动设置。"))
			}
		}
	}
}

pub enum Command {
	Apply {
		document: Value,
		trial: Option<(i64, Duration)>,
	},
	Remote {
		document: Arc<Value>,
		overlay: Option<Arc<crate::management::Overlay>>,
		rollback: Option<Duration>,
	},
	Configure(Value),
	Restore,
	Keep(u64),
	Undo(u64),
}
struct Change {
	revision: Option<u64>,
	command: Command,
	_guard: OwnedMutexGuard<()>,
	reply: oneshot::Sender<Outcome>,
}

pub(crate) struct DraftDiagnostic {
	pub info: telegram::Info,
	pub net: Arc<Network>,
	pub turn_udp: Vec<(String, Box<crate::turn::Local>)>,
}

#[derive(Clone)]
pub struct Control {
	base: watch::Sender<Option<Arc<Value>>>,
	telegram: Option<Arc<Value>>,
	state: watch::Receiver<Option<Arc<View>>>,
	tx: mpsc::Sender<Change>,
	busy: Arc<tokio::sync::Mutex<()>>,
	cache_access: Arc<tokio::sync::Mutex<()>>,
	events: broadcast::Sender<(i64, Outcome)>,
	resume: Arc<Notify>,
	pub(crate) refreshing: Arc<tokio::sync::Mutex<()>>,
}
impl Control {
	pub(crate) fn recover(&self) {
		if let Some(view) = self.current() {
			view.net.recover();
		}
		if self.telegram.is_some() {
			self.resume.notify_one();
		}
	}
	pub(crate) async fn resumed(&self) {
		self.resume.notified().await;
	}
	pub fn base(&self) -> Option<Arc<Value>> {
		self.base.borrow().clone()
	}
	pub fn same_management(&self, document: &Value) -> bool {
		self.telegram.as_deref() == document.get("telegram")
	}
	pub(crate) fn changes(&self) -> watch::Receiver<Option<Arc<View>>> {
		self.state.clone()
	}
	pub fn current(&self) -> Option<Arc<View>> {
		self.state.borrow().clone()
	}
	pub fn cache_guard(&self) -> Result<OwnedMutexGuard<()>> {
		self.cache_access
			.clone()
			.try_lock_owned()
			.context("cache in use")
	}
	pub fn trial(&self) -> Option<Trial> {
		self.current()?.trial.clone()
	}
	pub fn notifications(&self) -> broadcast::Receiver<(i64, Outcome)> {
		self.events.subscribe()
	}
	pub fn submit(
		&self,
		revision: Option<u64>,
		command: Command,
	) -> Result<oneshot::Receiver<Outcome>> {
		let guard = self
			.busy
			.clone()
			.try_lock_owned()
			.context("services busy")?;
		let (reply, rx) = oneshot::channel();
		self.tx
			.try_send(Change {
				revision,
				command,
				reply,
				_guard: guard,
			})
			.map_err(|_| anyhow::anyhow!("management unavailable"))?;
		Ok(rx)
	}
	#[cfg(test)]
	pub async fn change(&self, doc: Option<Value>) -> Result<Outcome> {
		let command = match doc {
			Some(document) => Command::Apply {
				document,
				trial: None,
			},
			None => Command::Restore,
		};
		Ok(self
			.submit(self.current().map(|v| v.generation), command)?
			.await?)
	}
	pub(crate) fn diagnostic(&self, value: Value) -> Result<DraftDiagnostic> {
		let mut cfg = config::parse(self.effective(value)?.as_ref())?;
		cfg.management.check_profiles()?;
		let info = telegram::Info::describe(&cfg)?;
		cfg.check_meetings()?;
		disable_forwards(&mut cfg);
		let net = crate::prepare(&mut cfg)?;
		// Входы turnUdp работают без via и не попадают в проверки выходов Network.
		let turn_udp = cfg
			.listeners
			.into_iter()
			.filter_map(|binding| match binding.kind {
				config::Input::TurnUdp(local) => Some((binding.route.name, local)),
				_ => None,
			})
			.collect();
		Ok(DraftDiagnostic {
			info,
			net,
			turn_udp,
		})
	}
	pub fn check(&self, value: &Value) -> Result<telegram::Info> {
		let plan = Plan::new(self.effective(value.clone())?, true)?;
		plan.cfg.management.check_profiles()?;
		plan.info.context("missing control")
	}
	fn effective(&self, mut value: Value) -> Result<Arc<Value>> {
		let root = value.as_mapping_mut().context("expected YAML mapping")?;
		// Временный конфиг не может изменить список администраторов или забрать управление.
		match self.telegram.as_deref() {
			Some(bot) => {
				root.insert("telegram", bot.clone());
			}
			None => {
				root.remove("telegram");
			}
		}
		Ok(Arc::new(value))
	}
}
struct Plan {
	cfg: Config,
	net: Arc<Network>,
	info: Option<telegram::Info>,
	document: Arc<Value>,
	temporary: bool,
}
impl Plan {
	async fn prepare(document: Arc<Value>, temporary: bool) -> Result<Self> {
		tokio::task::spawn_blocking(move || Self::new(document, temporary)).await?
	}
	fn new(document: Arc<Value>, temporary: bool) -> Result<Self> {
		let mut cfg = config::parse(&document)?;
		let info = Some(telegram::Info::describe(&cfg)?);
		cfg.desktop_metrics = true;
		let net = crate::prepare_for(&mut cfg, true)?;
		Ok(Self {
			cfg,
			net,
			info,
			document,
			temporary,
		})
	}
}
pub(crate) struct Supervisor {
	bot: Option<RunningBot>,
	control: Control,
	state: watch::Sender<Option<Arc<View>>>,
	requests: mpsc::Receiver<Change>,
	worker: Worker,
	serial: u64,
	recovery: Option<(tokio::time::Instant, Trial)>,
	_health: Option<tokio_util::task::AbortOnDropHandle<Result<()>>>,
}
impl Supervisor {
	pub(crate) async fn new(document: Value, address: Option<String>) -> Result<(Control, Self)> {
		Self::start_with(document, address, false, None).await
	}

	pub(crate) async fn start_with(
		document: Value,
		address: Option<String>,
		temporary: bool,
		base: Option<Value>,
	) -> Result<(Control, Self)> {
		let document = Arc::new(document);
		let telegram = document.get("telegram").cloned().map(Arc::new);
		// Временный бот с другим токеном или администраторами не должен получить доступ к сохранённому YAML.
		let base = if temporary {
			base.filter(|v| v.get("telegram") == telegram.as_deref())
				.map(Arc::new)
		} else {
			Some(document.clone())
		};
		let mut worker = Worker::default();
		let view = worker.install(Plan::new(document, temporary)?).await?;
		let (state, rx) = watch::channel(Some(view));
		#[cfg(target_os = "linux")]
		let health = address
			.map(|a| reverse_health::managed(a, rx.clone()))
			.transpose()?;
		#[cfg(not(target_os = "linux"))]
		let health = {
			let _ = address;
			None
		};
		let (tx, requests) = mpsc::channel(1);
		let control = Control {
			base: watch::channel(base).0,
			telegram,
			state: rx,
			tx,
			busy: Arc::default(),
			cache_access: Arc::default(),
			events: broadcast::channel(16).0,
			resume: Arc::default(),
			refreshing: Arc::default(),
		};
		Ok((
			control.clone(),
			Self {
				bot: None,
				control,
				state,
				requests,
				worker,
				serial: 0,
				recovery: None,
				_health: health,
			},
		))
	}
	pub(crate) fn attach(&mut self, management: Management) {
		let Management {
			route,
			bot,
			transport,
			info,
		} = management;
		let task = tokio_util::task::AbortOnDropHandle::new(tokio::spawn(telegram::run(
			bot,
			transport,
			info,
			self.control.clone(),
		)));
		self.bot = Some(RunningBot { route, task });
	}

	fn cancel_timer(&self) {
		self.state.send_modify(|current| {
			if let Some(view) = current {
				Arc::make_mut(view).trial = None;
			}
		});
	}

	// Старый экземпляр освобождает сокеты и каталог кеша до повторного bind.
	async fn replace(
		&mut self,
		document: Arc<Value>,
		temporary: bool,
		timer: Option<(i64, Duration)>,
	) -> Outcome {
		self.replace_with(document, temporary, timer, None, true)
			.await
	}

	async fn replace_with(
		&mut self,
		document: Arc<Value>,
		temporary: bool,
		timer: Option<(i64, Duration)>,
		overlay: Option<Arc<crate::management::Overlay>>,
		can_restore_current: bool,
	) -> Outcome {
		let plan = match Plan::prepare(document, temporary).await {
			Ok(plan) => plan,
			Err(e) => return Outcome::Invalid(Failure::classify(&e, Failure::Config)),
		};
		let previous = self.control.current();
		if timer.is_some() && previous.is_none() {
			return Outcome::Invalid(Failure::Config);
		}
		// Очистка из бота может удерживать файл .lock даже после остановки служб.
		let _cache = self.control.cache_access.lock().await;
		#[cfg(target_os = "linux")]
		self.state.send_modify(|current| {
			if let Some(view) = current {
				Arc::make_mut(view).ready = false;
			}
		});
		match self.worker.install(plan).await {
			Ok(mut view) => {
				self.recovery = None;
				Arc::make_mut(&mut view).overlay = overlay;
				if let (Some((admin, delay)), Some(old)) = (timer, previous) {
					self.serial += 1;
					Arc::make_mut(&mut view).trial = Some(Trial {
						id: self.serial,
						until: tokio::time::Instant::now() + delay,
						admin,
						before: old.document.clone(),
						was_temporary: old.temporary,
						previous_overlay: old.overlay.clone(),
					});
				}

				self.state.send_replace(Some(view));
				Outcome::Applied
			}
			Err(error) => {
				let cause = Failure::classify(&error, Failure::Start);
				let mut rollback = None;
				if can_restore_current && let Some(old) = previous {
					match Plan::prepare(old.document.clone(), old.temporary).await {
						Ok(plan) => match self.worker.install(plan).await {
							Ok(mut view) => {
								Arc::make_mut(&mut view).trial = old.trial.clone();
								Arc::make_mut(&mut view).overlay = old.overlay.clone();
								self.state.send_replace(Some(view));
								return Outcome::Restored(cause);
							}
							Err(e) => rollback = Some(Failure::classify(&e, Failure::Start)),
						},
						Err(e) => rollback = Some(Failure::classify(&e, Failure::Config)),
					}
				}
				let _ = self.worker.stop(false).await;
				self.state.send_replace(None);
				Outcome::Stopped(cause, rollback)
			}
		}
	}

	async fn rollback(&mut self, trial: Trial) -> Outcome {
		self.cancel_timer();
		// Только инициатор в Telegram получает результат неудачного автоотката.
		// Для TUI (-1) и Hub (0) закрываем пробные входы и повторяем возврат.
		let retry_on_failure = trial.admin <= 0;
		let outcome = self
			.replace_with(
				trial.before.clone(),
				trial.was_temporary,
				None,
				trial.previous_overlay.clone(),
				!retry_on_failure,
			)
			.await;
		let (cause, mut rollback) = match outcome {
			Outcome::Applied => return Outcome::RolledBack,
			Outcome::Invalid(cause) | Outcome::Restored(cause) => (cause, None),
			Outcome::Stopped(cause, secondary) => (cause, secondary),
			_ => unreachable!(),
		};
		if trial.was_temporary
			&& let Some(base) = self.control.base()
		{
			match self
				.replace_with(base, false, None, None, !retry_on_failure)
				.await
			{
				Outcome::Applied => return Outcome::StartupRestored(cause),
				Outcome::Invalid(issue) | Outcome::Restored(issue) | Outcome::Stopped(issue, _) => {
					rollback = Some(issue)
				}
				_ => unreachable!(),
			}
		}
		if retry_on_failure {
			let _ = self.worker.stop(false).await;
			self.state.send_replace(None);
			if self.recovery.is_none() {
				tracing::error!(reason = %cause, "trial rollback failed, listeners stopped, retrying in background");
			}
			self.recovery = Some((tokio::time::Instant::now() + Duration::from_secs(5), trial));
			return Outcome::Stopped(cause, rollback);
		}
		if self.worker.running() {
			Outcome::RetryFailed(cause)
		} else {
			Outcome::Stopped(cause, rollback)
		}
	}

	async fn perform(&mut self, revision: Option<u64>, command: Command) -> Outcome {
		if revision != self.control.current().map(|v| v.generation) {
			return Outcome::Stale;
		}
		match command {
			Command::Apply { document, trial } => {
				if self.control.trial().is_some() {
					return Outcome::Stale;
				}
				let Ok(doc) = self.control.effective(document) else {
					return Outcome::Invalid(Failure::Config);
				};
				self.replace(doc, true, trial).await
			}
			Command::Remote {
				document,
				overlay,
				rollback,
			} => {
				let Some(current) = self.control.current() else {
					return Outcome::Stale;
				};
				if current.trial.is_some()
					|| current.document.get("management") != document.get("management")
					|| !self.control.same_management(&document)
				{
					return Outcome::Stale;
				}
				self.replace_with(
					document,
					overlay.is_some(),
					rollback.map(|delay| (0, delay)),
					overlay,
					true,
				)
				.await
			}
			Command::Configure(document) => {
				if !self.control.same_management(&document) {
					return Outcome::Invalid(Failure::Config);
				}
				let document = Arc::new(document);
				let next = if self.bot.is_some() {
					let doc = document.clone();
					let prepared = tokio::task::spawn_blocking(move || {
						Management::prepare(&mut config::parse(&doc)?)
					})
					.await;
					match prepared {
						Ok(Ok(new)) => Some(new),
						Ok(Err(e)) => {
							return Outcome::Invalid(Failure::classify(&e, Failure::Config));
						}
						Err(_) => return Outcome::Invalid(Failure::Config),
					}
				} else {
					None
				};
				let outcome = self.replace(document.clone(), false, None).await;
				if outcome == Outcome::Applied {
					self.control.base.send_replace(Some(document));
					if let Some(next) = next
						&& self.bot.as_ref().is_some_and(|bot| bot.route != next.route)
					{
						if let Some(previous) = self.bot.take() {
							previous.task.abort();
							let _ = previous.task.await;
						}
						self.attach(next);
					}
				}
				outcome
			}
			Command::Restore => match self.control.base() {
				Some(base) => self.replace(base, false, None).await,
				None => Outcome::Invalid(Failure::Config),
			},
			Command::Keep(id) | Command::Undo(id) => {
				let Some(trial) = self.control.trial().filter(|v| v.id == id) else {
					return Outcome::Stale;
				};
				if matches!(command, Command::Keep(_)) && tokio::time::Instant::now() < trial.until
				{
					self.cancel_timer();
					Outcome::Kept
				} else {
					self.rollback(trial).await
				}
			}
		}
	}
	pub(crate) async fn run(mut self, stop: impl Future<Output = bool>) -> Result<()> {
		tokio::pin!(stop);
		let remote = tokio_util::task::AbortOnDropHandle::new(tokio::spawn(
			crate::management::supervise(self.control.clone()),
		));
		let graceful = loop {
			let trial = self.control.trial();
			let retry_at = self.recovery.as_ref().map(|(at, _)| *at);
			tokio::select! {
				biased;
				graceful=&mut stop=>break graceful,
				result=async{(&mut self.bot.as_mut().unwrap().task).await}, if self.bot.is_some()=>return result?,
				_ = async { if let Some(t)=&trial {tokio::time::sleep_until(t.until).await} },if trial.is_some()=>{
					let trial=trial.unwrap();
					let admin=trial.admin;
					let result=tokio::select!{
						graceful= &mut stop=>break graceful,
						result=self.rollback(trial)=>result
					};
					if admin>0 { let _=self.control.events.send((admin,result)); }
				}
				_=async {if let Some(at)=retry_at{tokio::time::sleep_until(at).await;}},if retry_at.is_some()=>{
					let trial=self.recovery.as_ref().unwrap().1.clone();
					tokio::select!{
						graceful=&mut stop=>break graceful,
						_=self.rollback(trial)=>()
					}
				}
				exit=self.worker.failure(),if self.worker.running()=>return exit,
				Some(change)=self.requests.recv()=>{
					let result=tokio::select!{
						graceful= &mut stop=>break graceful,
						result=self.perform(change.revision,change.command)=>result
					};
					drop(change._guard);
					let _=change.reply.send(result);
				}
			}
		};
		drop(remote);
		self.state.send_replace(None);
		self.bot.take();
		self.worker.stop(graceful).await
	}
}

#[cfg(target_os = "linux")]
#[cfg(test)]
mod tests {
	use super::*;
	use crate::ssh::tests::{PORT_REBIND, reserve_tcp};
	use tokio::{
		io::{AsyncReadExt, AsyncWriteExt},
		net::{TcpListener, TcpStream},
		time::{sleep, timeout},
	};

	enum During {
		Apply,
		Rollback,
		Drain,
	}

	#[test]
	fn startup_failures_ignore_raw_context_and_keep_rollback_cause() {
		let addr = "127.0.0.1:443".parse().unwrap();
		let cause = anyhow::Error::new(std::io::Error::new(ErrorKind::AddrInUse, "SECRET"))
			.context(Bind("SNI", addr))
			.context("https://user:SECRET@host.invalid/?token=SECRET");
		let reason = Failure::classify(&cause, Failure::Start);
		assert_eq!(
			reason,
			Failure::Bind(Bind("SNI", addr), ErrorKind::AddrInUse)
		);
		let missing =
			anyhow::Error::new(std::io::Error::new(ErrorKind::NotFound, "/SECRET/key.pem"));
		let secondary = Failure::classify(&missing, Failure::Config);
		let status = Outcome::Stopped(reason, Some(secondary));
		let report = status.to_string();
		assert!(report.contains("уже занят") && report.contains("Не найден файл"));
		assert!(!format!("{status:?} {report}").contains("SECRET"));
		use crate::language::Language;
		for (lang, busy, denied, unavailable, failed) in [
			(
				Language::Zh,
				"地址已被占用",
				"权限不足",
				"本机无法使用此地址",
				"无法打开端口",
			),
			(
				Language::En,
				"address already in use",
				"permission denied",
				"address unavailable",
				"could not open port",
			),
		] {
			lang.sync_scope(|| {
				assert!(status.to_string().contains(busy));
				for (kind, expected) in [
					(ErrorKind::PermissionDenied, denied),
					(ErrorKind::AddrNotAvailable, unavailable),
					(ErrorKind::Other, failed),
				] {
					let reason = Failure::Bind(Bind("SNI", addr), kind);
					let report = Outcome::StartupRestored(reason).to_string();
					assert!(report.contains(expected) && report.contains(&addr.to_string()));
				}
				let error = anyhow::Error::new(std::io::Error::new(
					ErrorKind::PermissionDenied,
					"/SECRET/key.pem",
				));
				let issue = Failure::classify(&error, Failure::Start);
				let report = Outcome::Stopped(Failure::Start, Some(issue)).to_string();
				assert!(!report.contains("SECRET"));
				assert!(report.contains(if lang == Language::Zh {
					"资源"
				} else {
					"resource"
				}));
			});
		}
		let untrusted = anyhow::anyhow!("bind 10.1.2.3:1234 SECRET");
		assert_eq!(
			Failure::classify(&untrusted, Failure::Start),
			Failure::Start
		);
	}

	async fn stop_with_channel(during: During) -> Result<()> {
		let _guard = PORT_REBIND.read().await;
		let target = TcpListener::bind("127.0.0.1:0").await?;
		let (local, _reserved) = reserve_tcp()?;
		let doc = crate::engine::document(&format!(
			"shutdownTimeout: 4s\ntelegram: {{token: '123:fixture', admins: [17], transport: direct}}\nupstreams: [{{type: direct}}]\ntunnels: [{{listen: '{local}', target: '{}'}}]",
			target.local_addr()?
		))?;
		let address = reverse_health::address(&config::parse(&doc)?)?.unwrap();
		// В тесте работает только Supervisor без подключения к API Telegram.
		let (control, server) = Supervisor::new(doc.clone(), Some(address.clone())).await?;
		let (term, stop) = oneshot::channel::<bool>();
		let task = tokio::spawn(server.run(async { stop.await.unwrap_or(false) }));
		assert!(reverse_health::check(&address).await?);
		let mut client = TcpStream::connect(local).await?;
		let (mut endpoint, _) = target.accept().await?;
		client.write_u8(42).await?;
		assert_eq!(endpoint.read_u8().await?, 42);
		let version = control.current().unwrap().generation;
		// Пока кеш занят, смена конфигурации ждёт и прежние порты ещё открыты.
		let _cache = match during {
			During::Apply => {
				let guard = control.cache_guard()?;
				let _reply = control.submit(
					Some(version),
					Command::Apply {
						document: doc,
						trial: None,
					},
				)?;
				while control.tx.capacity() == 0 {
					tokio::task::yield_now().await;
				}
				Some(guard)
			}
			During::Rollback => {
				let reply = control.submit(
					Some(version),
					Command::Apply {
						document: doc,
						trial: Some((17, Duration::from_millis(100))),
					},
				)?;
				assert_eq!(reply.await?, Outcome::Applied);
				let guard = control.cache_guard()?;
				while control.trial().is_some() {
					sleep(Duration::from_millis(2)).await;
				}
				Some(guard)
			}
			During::Drain => None,
		};
		term.send(true).unwrap();
		while control
			.current()
			.is_some_and(|view| !view.net.shutdown.stop.is_cancelled())
			&& !task.is_finished()
		{
			tokio::task::yield_now().await;
		}
		assert!(
			!task.is_finished(),
			"graceful stop did not wait for the established channel"
		);
		assert!(
			reverse_health::check(&address).await.is_err(),
			"health reported a stopped listener as ready"
		);
		endpoint.write_u8(27).await?;
		assert_eq!(client.read_u8().await?, 27);
		drop((client, endpoint));
		task.await??;
		Ok(())
	}

	#[tokio::test]
	async fn managed_health_tracks_listener_replacement() -> Result<()> {
		let _guard = PORT_REBIND.read().await;
		let dir = tempfile::tempdir()?;
		let (local, _reserved) = reserve_tcp()?;
		let base = crate::engine::document(&format!(
			r#"
telegram: {{token: "123:fixture", admins: [17], transport: direct}}
upstreams: [{{type: direct}}]
mirror: {{listen: "{local}", publicUrl: "http://{local}", auth: {{enabled: false}}}}
cache: {{enabled: true, ttl: 30s, directory: "{}"}}
"#,
			dir.path().display()
		))?;
		let address = reverse_health::address(&config::parse(&base)?)?.unwrap();
		let (control, server) = Supervisor::new(base, Some(address.clone())).await?;
		let (term, stop) = oneshot::channel::<bool>();
		let task = tokio::spawn(server.run(async { stop.await.unwrap_or(false) }));
		let view = control.current().unwrap();
		let cache = view.cache.as_ref().unwrap().upgrade().unwrap();
		let document = crate::engine::document(&format!("dashboard: {{listen: '{local}'}}"))?;
		let reply = control.submit(
			Some(view.generation),
			Command::Apply {
				document,
				trial: None,
			},
		)?;
		timeout(Duration::from_secs(3), async {
			while control.current().unwrap().ready {
				tokio::task::yield_now().await;
			}
		})
		.await?;
		assert!(reverse_health::check(&address).await.is_err());
		drop(cache);
		assert_eq!(reply.await?, Outcome::Applied);
		assert!(reverse_health::check(&address).await?);
		term.send(false).unwrap();
		task.await??;
		Ok(())
	}

	#[test]
	fn management_route_tracks_dns_and_selected_credentials() -> Result<()> {
		let parse = |transport: &str, dns: &str, pass: &str, unused: &str| -> Result<_> {
			let doc = crate::engine::document(&format!(
				r#"
telegram: {{token: "123:fixture", admins: [17], {transport}}}
upstreams:
- {{name: relay, type: http, address: "127.0.0.1:1", auth: {{username: admin, password: "{pass}"}}}}
- {{name: other, type: http, address: "127.0.0.1:{unused}"}}
dns: {dns}
socks: {{listen: '127.0.0.1:1050'}}
"#
			))?;
			Ok(Management::prepare(&mut config::parse(&doc)?)?.route)
		};
		let via = "via: [relay]";
		let direct = "transport: direct";
		let a = parse(via, "{}", "test", "2")?;
		assert!(a == parse(via, "{mode: auto}", "test", "3")?);
		assert!(a != parse(via, "{}", "rotated", "2")?);
		assert!(a != parse(via, "{mode: system}", "test", "2")?);
		let b = parse(direct, "{}", "test", "2")?;
		assert!(b == parse(direct, "{mode: auto}", "rotated", "3")?);
		assert!(b != parse(direct, "{mode: system}", "test", "2")?);
		Ok(())
	}

	#[tokio::test]
	async fn management_route_detects_rotated_ssh_key_at_the_same_path() -> Result<()> {
		let root = tempfile::tempdir()?;
		let file = root.path().join("client");
		crate::ssh::tests::keypair(&file)?;
		let host_key = std::fs::read_to_string(file.with_extension("pub"))?;
		let doc = crate::engine::document(&format!(
			r#"
telegram: {{token: "123:fixture", admins: [17], via: [relay]}}
upstreams:
- {{name: relay, type: ssh, host: 127.0.0.1, username: test, privateKey: "{}", serverHostKey: "{}"}}
socks: {{listen: '127.0.0.1:1050'}}
"#,
			file.display(),
			host_key.trim()
		))?;
		let route = || -> Result<_> { Ok(Management::prepare(&mut config::parse(&doc)?)?.route) };
		let first = route()?;
		assert!(first == route()?);
		let replacement = root.path().join("next");
		crate::ssh::tests::keypair(&replacement)?;
		std::fs::rename(replacement, file)?;
		assert!(first != route()?);
		Ok(())
	}

	#[tokio::test]
	async fn managed_shutdown_during_apply() -> Result<()> {
		timeout(Duration::from_secs(3), stop_with_channel(During::Apply)).await?
	}

	#[tokio::test]
	async fn managed_shutdown_during_rollback() -> Result<()> {
		timeout(Duration::from_secs(3), stop_with_channel(During::Rollback)).await?
	}

	#[tokio::test]
	async fn managed_shutdown_clears_readiness_before_draining() -> Result<()> {
		timeout(Duration::from_secs(3), stop_with_channel(During::Drain)).await?
	}
}
