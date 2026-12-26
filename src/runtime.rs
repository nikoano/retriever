use crate::{
	cache::Cache,
	config::{self, Config, Upstream},
	net::Network,
	reverse_health,
	smart_dns::rules::Rules,
	telegram,
};
use anyhow::{Context, Result, bail};
use noyalib::Value;
use std::{
	sync::{Arc, Weak},
	time::{Duration, Instant},
};
use tokio::{
	sync::{OwnedMutexGuard, broadcast, mpsc, oneshot, watch},
	task::JoinHandle,
};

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
	let mut cfg = config::parse(&document)?;
	let reverse = reverse_health::address(&cfg)?;
	// Устанавливаем оба обработчика до запуска первого слушателя.
	use tokio::signal::unix::{SignalKind, signal};
	let mut term = signal(SignalKind::terminate())?;
	let mut interrupt = signal(SignalKind::interrupt())?;
	let shutdown = async move {
		tokio::select! {_=term.recv()=>true,_=interrupt.recv()=>true}
	};
	if cfg.telegram.is_none() {
		let net = crate::prepare(&mut cfg)?;
		drop(document);
		return crate::services(cfg, net, reverse, None, shutdown).await;
	}
	let mut info = telegram::Info::new(&cfg)?;
	let bot = cfg.telegram.take().unwrap();
	disable_forwards(&mut cfg);
	let transport = match info.direct.take() {
		Some(direct) => direct,
		None => Network::new(cfg.upstreams, false, true, false, &cfg.dns)?,
	};
	tokio::pin!(shutdown);
	let (control, server) = tokio::select! {
		_ = &mut shutdown => return Ok(()),
		result=Supervisor::new(document, reverse)=>result?,
	};
	tokio::select! {
		result=server.run(shutdown)=>result,
		result=telegram::run(bot,transport,info,control)=>result,
	}
}

#[derive(Clone)]
pub struct Trial {
	pub id: u64,
	pub until: tokio::time::Instant,
	admin: i64,
	before: Arc<Value>,
	was_temporary: bool,
}

#[derive(Clone)]
pub struct View {
	pub trial: Option<Trial>,
	pub document: Arc<Value>,
	pub temporary: bool,
	pub info: telegram::Info,
	pub net: Arc<Network>,
	pub cache: Option<Weak<Cache>>,
	pub rules: Option<Arc<Rules>>,
	pub started: Instant,
}

pub struct Startup {
	pub temporary: bool,
	document: Arc<Value>,
	info: telegram::Info,
	ready: oneshot::Sender<Arc<View>>,
}
impl Startup {
	pub fn publish(
		self,
		net: &Arc<Network>,
		cache: Option<&Arc<Cache>>,
		rules: Option<Arc<Rules>>,
	) {
		let _ = self.ready.send(Arc::new(View {
			temporary: self.temporary,
			document: self.document,
			info: self.info,
			net: net.clone(),
			cache: cache.map(Arc::downgrade),
			rules,
			started: Instant::now(),
			trial: None,
		}));
	}
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
	Stale,
	Kept,
	RolledBack,
	StartupRestored,
	RetryFailed,
	Applied,
	Invalid,
	Restored,
	Stopped,
}
pub enum Command {
	Apply {
		document: Value,
		trial: Option<(i64, Duration)>,
	},
	Restore,
	Keep(u64),
	Undo(u64),
}
struct Change {
	revision: Option<Instant>,
	command: Command,
	_guard: OwnedMutexGuard<()>,
	reply: oneshot::Sender<Outcome>,
}

#[derive(Clone)]
pub struct Control {
	pub base: Arc<Value>,
	state: watch::Receiver<Option<Arc<View>>>,
	tx: mpsc::Sender<Change>,
	busy: Arc<tokio::sync::Mutex<()>>,
	cache_access: Arc<tokio::sync::Mutex<()>>,
	events: broadcast::Sender<(i64, Outcome)>,
}
impl Control {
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
		revision: Option<Instant>,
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
			.submit(self.current().map(|v| v.started), command)?
			.await?)
	}
	pub fn diagnostic(&self, value: Value) -> Result<(telegram::Info, Arc<Network>)> {
		let mut cfg = config::parse(self.effective(Some(value))?.as_ref())?;
		let info = telegram::Info::describe(&cfg)?;
		disable_forwards(&mut cfg);
		let net = crate::prepare(&mut cfg)?;
		Ok((info, net))
	}
	pub fn check(&self, value: &Value) -> Result<telegram::Info> {
		Plan::new(self.effective(Some(value.clone()))?, true).map(|p| p.info)
	}
	fn effective(&self, value: Option<Value>) -> Result<Arc<Value>> {
		let Some(mut value) = value else {
			return Ok(self.base.clone());
		};
		let root = value.as_mapping_mut().context("expected YAML mapping")?;
		// Временный конфиг не может изменить список администраторов или забрать управление.
		root.insert(
			"telegram",
			self.base
				.get("telegram")
				.context("missing control")?
				.clone(),
		);
		Ok(Arc::new(value))
	}
}
struct Plan {
	cfg: Config,
	net: Arc<Network>,
	info: telegram::Info,
	document: Arc<Value>,
	temporary: bool,
}
impl Plan {
	async fn prepare(document: Arc<Value>, temporary: bool) -> Result<Self> {
		tokio::task::spawn_blocking(move || Self::new(document, temporary)).await?
	}
	fn new(document: Arc<Value>, temporary: bool) -> Result<Self> {
		let mut cfg = config::parse(&document)?;
		let info = telegram::Info::describe(&cfg)?;
		let net = crate::prepare(&mut cfg)?;
		Ok(Self {
			cfg,
			net,
			info,
			document,
			temporary,
		})
	}
}
struct Worker {
	stop: oneshot::Sender<bool>,
	task: JoinHandle<Result<()>>,
}
impl Worker {
	async fn start(plan: Plan, address: Option<String>) -> Result<(Self, Arc<View>)> {
		let (ready, rx) = oneshot::channel();
		let (stop, shutdown) = oneshot::channel();
		// Отдельный runtime закрывает и фоновые задачи TLS, SSH и DNS при смене конфигурации.
		let task = tokio::task::spawn_blocking(move || {
			let rt = tokio::runtime::Runtime::new()?;
			let startup = Startup {
				document: plan.document,
				info: plan.info,
				temporary: plan.temporary,
				ready,
			};
			let run = crate::services(plan.cfg, plan.net, address, Some(startup), async {
				shutdown.await.unwrap_or(false)
			});
			rt.block_on(run)
		});
		let worker = Self { stop, task };
		match tokio::time::timeout(Duration::from_secs(180), rx).await {
			Ok(Ok(view)) => Ok((worker, view)),
			Ok(Err(_)) => {
				worker.task.await??;
				bail!("services stopped before startup")
			}
			Err(_) => {
				worker.stop(false).await?;
				bail!("services startup timed out")
			}
		}
	}
	async fn stop(self, graceful: bool) -> Result<()> {
		let _ = self.stop.send(graceful);
		self.task.await?
	}
}

pub(crate) struct Supervisor {
	control: Control,
	state: watch::Sender<Option<Arc<View>>>,
	requests: mpsc::Receiver<Change>,
	worker: Option<Worker>,
	serial: u64,
	address: Option<String>,
}
impl Supervisor {
	pub(crate) async fn new(document: Value, address: Option<String>) -> Result<(Control, Self)> {
		let base = Arc::new(document);
		let (worker, view) =
			Worker::start(Plan::new(base.clone(), false)?, address.clone()).await?;
		let (state, rx) = watch::channel(Some(view));
		let (tx, requests) = mpsc::channel(1);
		let control = Control {
			base,
			state: rx,
			tx,
			busy: Arc::default(),
			cache_access: Arc::default(),
			events: broadcast::channel(16).0,
		};
		Ok((
			control.clone(),
			Self {
				control,
				state,
				requests,
				worker: Some(worker),
				serial: 0,
				address,
			},
		))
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
		let Ok(plan) = Plan::prepare(document, temporary).await else {
			return Outcome::Invalid;
		};
		let previous = self.control.current();
		if timer.is_some() && previous.is_none() {
			return Outcome::Invalid;
		}
		// Очистка из бота может удерживать файл .lock даже после остановки служб.
		let _cache = self.control.cache_access.lock().await;
		if let Some(worker) = self.worker.take() {
			let _ = worker.stop(false).await;
		}
		match Worker::start(plan, self.address.clone()).await {
			Ok((worker, mut view)) => {
				if let (Some((admin, delay)), Some(old)) = (timer, previous) {
					self.serial += 1;
					Arc::make_mut(&mut view).trial = Some(Trial {
						id: self.serial,
						until: tokio::time::Instant::now() + delay,
						admin,
						before: old.document.clone(),
						was_temporary: old.temporary,
					});
				}
				self.worker = Some(worker);
				self.state.send_replace(Some(view));
				Outcome::Applied
			}
			Err(_) => {
				if let Some(old) = previous
					&& let Ok(plan) = Plan::prepare(old.document.clone(), old.temporary).await
					&& let Ok((worker, mut view)) = Worker::start(plan, self.address.clone()).await
				{
					Arc::make_mut(&mut view).trial = old.trial.clone();
					self.worker = Some(worker);
					self.state.send_replace(Some(view));
					return Outcome::Restored;
				}
				self.state.send_replace(None);
				Outcome::Stopped
			}
		}
	}

	async fn rollback(&mut self, trial: Trial) -> Outcome {
		self.cancel_timer();
		let outcome = self.replace(trial.before, trial.was_temporary, None).await;
		if outcome == Outcome::Applied {
			return Outcome::RolledBack;
		}
		if trial.was_temporary
			&& self.replace(self.control.base.clone(), false, None).await == Outcome::Applied
		{
			return Outcome::StartupRestored;
		}
		if self.worker.is_some() {
			Outcome::RetryFailed
		} else {
			Outcome::Stopped
		}
	}

	async fn perform(&mut self, revision: Option<Instant>, command: Command) -> Outcome {
		if revision != self.control.current().map(|v| v.started) {
			return Outcome::Stale;
		}
		match command {
			Command::Apply { document, trial } => {
				if self.control.trial().is_some() {
					return Outcome::Stale;
				}
				let Ok(doc) = self.control.effective(Some(document)) else {
					return Outcome::Invalid;
				};
				self.replace(doc, true, trial).await
			}
			Command::Restore => self.replace(self.control.base.clone(), false, None).await,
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
		loop {
			let trial = self.control.trial();
			tokio::select! {
				biased;
				graceful=&mut stop=>{
					if let Some(worker)=self.worker.take(){worker.stop(graceful).await?;}
					return Ok(())
				}
				_ = async { if let Some(t)=&trial {tokio::time::sleep_until(t.until).await} },if trial.is_some()=>{
					let trial=trial.unwrap();
					let admin=trial.admin;
					let result=tokio::select!{
						_= &mut stop=>return Ok(()),
						result=self.rollback(trial)=>result
					};
					let _=self.control.events.send((admin,result));
				}
				exit=async{(&mut self.worker.as_mut().unwrap().task).await}, if self.worker.is_some()=>{
					exit??;
					bail!("services stopped");
				}
				Some(change)=self.requests.recv()=>{
					let result=tokio::select!{
						_= &mut stop=>return Ok(()),
						result=self.perform(change.revision,change.command)=>result
					};
					drop(change._guard);
					let _=change.reply.send(result);
				}
			}
		}
	}
}
