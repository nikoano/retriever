use super::*;
use crate::{
	cache::Cache,
	dashboard::{self, Certificates, Storage},
	metrics,
	net::Network,
};
use axum::body::Body;
use hyper::{
	Request, StatusCode,
	header::{self, HeaderValue},
};
use std::sync::{Arc, Weak};
use tokio::{
	sync::oneshot,
	time::{Instant, sleep_until, timeout},
};
use tokio_util::task::AbortOnDropHandle;
use url::Position;

const SECOND: Duration = Duration::from_secs(1);

pub(crate) struct Reporter {
	pub(crate) agent: Arc<Agent>,
	stop: oneshot::Sender<()>,
	task: AbortOnDropHandle<Progress>,
}

impl Reporter {
	pub(crate) async fn stop(self) {
		let _ = self.stop.send(());
		let _ = self.task.await;
	}
}

pub(crate) struct Agent {
	url: Url,
	auth: HeaderValue,
	tls: TlsConnector,
	interval: Duration,
	idle_interval: Duration,
	route: Arc<Network>,
	passive: bool,
	wake_ssh: bool,
	pub(super) boot_id: String,
	pub(super) role: Role,
	pub(super) poll_interval: Duration,
	pub(super) rollback_timeout: Duration,
	pub(super) profiles: std::collections::BTreeMap<String, noyalib::Value>,
	pub(super) listeners: Vec<String>,
	pub(super) protected: HashSet<String>,
	pub(super) domain: Option<String>,
	pub(super) ready: tokio::sync::watch::Sender<bool>,
	pub(super) refresh: tokio::sync::Notify,
}

impl AgentConfig {
	pub(crate) fn prepare(self, cfg: &config::Config, net: &Network) -> Result<Agent> {
		let names = &cfg.names;
		let indices = config::resolve(names, self.via.as_deref())?;
		let route = net.subset(&indices, net.shutdown.clone(), net.metrics.clone());
		let passive = !self.wake_ssh && route.upstream_stats().any(|(_, _, pool)| pool.is_some());
		let mut auth = HeaderValue::from_str(&format!("Bearer {}", self.token))?;
		auth.set_sensitive(true);
		Ok(Agent {
			url: Url::parse(&self.url)?,
			auth,
			tls: self
				.connector
				.get()
				.cloned()
				.ok_or_else(|| anyhow::anyhow!("management.agent is not validated"))?,
			interval: self.interval,
			idle_interval: self.idle_interval,
			route,
			passive,
			wake_ssh: self.wake_ssh,
			boot_id: uuid::Uuid::new_v4().to_string(),
			role: self.role,
			poll_interval: self.poll_interval,
			rollback_timeout: self.rollback_timeout,
			profiles: self.profiles,
			protected: self.protected.get().cloned().unwrap_or_default(),
			listeners: cfg
				.listeners
				.iter()
				.map(|b| b.route.name.clone())
				.chain(
					cfg.mirror_route
						.iter()
						.chain(cfg.dns_route.iter())
						.map(|r| r.name.clone()),
				)
				.collect(),
			domain: cfg.smart_dns.as_ref().map(|d| d.domain.clone()),
			ready: tokio::sync::watch::channel(false).0,
			refresh: Default::default(),
		})
	}
}

struct Source {
	net: Arc<Network>,
	cache: Option<Weak<Cache>>,
	certificates: Arc<Certificates>,
	temporary: bool,
	progress: Progress,
}

struct Progress {
	storage: Storage,
	started: Instant,
	sequence: u64,
}

impl Source {
	fn read(&mut self, agent: &Agent, idle: bool, stopped: bool) -> Report {
		self.progress.sequence += 1;
		self.progress
			.storage
			.sample(&self.net.metrics, dashboard::rss(), Duration::ZERO);
		let cache = self.cache.as_ref().and_then(Weak::upgrade);
		Report {
			version: env!("CARGO_PKG_VERSION").into(),
			os: std::env::consts::OS.into(),
			arch: std::env::consts::ARCH.into(),
			uptime_secs: self.progress.started.elapsed().as_secs(),
			temporary: self.temporary,
			partial: false,
			current: self.progress.storage.current(),
			metrics: metrics::snapshot(&self.net, cache.as_deref()),
			certificates: self.certificates.snapshot(),
			boot_id: agent.boot_id.clone(),
			sequence: self.progress.sequence,
			interval_secs: agent.period(idle).as_secs(),
			idle,
			passive: agent.passive,
			stopped,
		}
	}
}

impl Agent {
	fn period(&self, idle: bool) -> Duration {
		if idle {
			self.idle_interval
		} else {
			self.interval
		}
	}

	pub(crate) async fn start(
		mut self,
		net: Arc<Network>,
		cache: Option<Weak<Cache>>,
		certificates: Arc<Certificates>,
		temporary: bool,
		previous: Option<Reporter>,
	) -> Reporter {
		let mut progress = Progress {
			storage: Storage::default(),
			started: Instant::now(),
			sequence: 0,
		};
		if let Some(previous) = previous
			&& self.same_hub(&previous.agent)
			&& self.role == previous.agent.role
		{
			// Закрытие канала без сигнала означает замену, а не остановку.
			// Новый отчёт продолжает нумерацию даже после обрыва предыдущей отправки.
			drop(previous.stop);
			if let Ok(last) = previous.task.await {
				self.boot_id.clone_from(&previous.agent.boot_id);
				progress = last;
			}
		}
		let (stop, rx) = oneshot::channel();
		let source = Source {
			net,
			cache,
			certificates,
			temporary,
			progress,
		};
		let agent = Arc::new(self);
		Reporter {
			stop,
			agent: agent.clone(),
			task: AbortOnDropHandle::new(tokio::spawn(agent.run(source, rx))),
		}
	}

	pub(super) async fn check_hub(&self) -> Result<()> {
		let socket = self
			.route
			.agent_socket(&self.url, &self.tls, true)
			.await?
			.ok_or_else(|| anyhow::anyhow!("no check route"))?;
		let req = Request::head(CONTROL_PATH)
			.header(
				header::HOST,
				&self.url[Position::BeforeHost..Position::AfterPort],
			)
			.header(header::AUTHORIZATION, self.auth.clone())
			.header(header::CONNECTION, "close")
			.body(Body::empty())?;
		let reply = net::exchange(socket, req).await?;
		ensure!(
			reply.status() == StatusCode::NO_CONTENT,
			"control port unavailable"
		);
		Ok(())
	}

	pub(super) fn same_hub(&self, other: &Self) -> bool {
		self.url == other.url && self.auth == other.auth
	}

	pub(super) async fn post(
		&self,
		path: &'static str,
		data: Vec<u8>,
		wake: bool,
	) -> Result<Option<hyper::Response<hyper::body::Incoming>>> {
		let Some(socket) = self.route.agent_socket(&self.url, &self.tls, wake).await? else {
			return Ok(None);
		};
		let request = Request::post(path)
			.header(
				header::HOST,
				&self.url[Position::BeforeHost..Position::AfterPort],
			)
			.header(header::CONTENT_TYPE, "application/json")
			.header(header::AUTHORIZATION, self.auth.clone())
			.header(header::CONNECTION, "close")
			.body(Body::from(data))?;
		let response = net::exchange(socket, request).await?;
		Ok(Some(response))
	}

	pub(super) async fn poll(
		&self,
		data: Vec<u8>,
	) -> Result<Option<hyper::Response<hyper::body::Incoming>>> {
		self.post(CONTROL_PATH, data, self.wake_ssh).await
	}

	async fn submit(&self, report: Report) -> Result<bool> {
		let wake = self.wake_ssh && !report.stopped;
		let Some(response) = self.post(REPORT_PATH, report.encode()?, wake).await? else {
			return Ok(false);
		};
		ensure!(
			response.status() == StatusCode::NO_CONTENT,
			"hub did not accept the report"
		);
		Ok(true)
	}

	async fn run(self: Arc<Self>, mut source: Source, mut stop: oneshot::Receiver<()>) -> Progress {
		let mut next = Instant::now();
		let mut sent = false;
		let mut idle = false;
		let mut previous = None;
		let mut retry = Duration::ZERO;
		let mut unavailable = false;
		let mut active_until = next;
		let mut earliest = next;
		let mut had_errors = false;
		let mut pending_change = false;
		let graceful = loop {
			tokio::select! {
				biased;
				result=&mut stop=>break result.is_ok(),
				_=self.refresh.notified()=>{pending_change=true;},
				// Проверка локальных счётчиков не должна округлять срок следующей отправки вверх.
				_=sleep_until(next.min(Instant::now()+SECOND))=>(),
			}
			let now = Instant::now();
			let (total, active, errors, rx, tx, _, _) = source.net.metrics.totals();
			let counts = (total, errors, rx, tx);
			if active > 0 || previous.is_some_and(|last| last != counts) {
				active_until = now + self.interval;
			}
			let failed = previous.is_some_and(|(_, last, _, _)| last != errors);
			previous = Some(counts);
			pending_change |= (failed && !had_errors) || (idle && now < active_until);
			had_errors = failed;
			if now < next && (!pending_change || now < earliest || !retry.is_zero()) {
				continue;
			}
			idle = active == 0 && now >= active_until;
			pending_change = false;
			let report = source.read(&self, idle, false);
			let request = timeout(Duration::from_secs(15), self.submit(report));
			tokio::pin!(request);
			let response = tokio::select! {
				biased;
				result=&mut request=>result,
				signal=&mut stop=>{
					// При смене портов Hub мог уже принять отчёт и отправлять ответ.
					if signal.is_err() {
						let _ = timeout(SECOND, request).await;
					}
					break signal.is_ok();
				},
			};
			let now = Instant::now();
			earliest = now + self.interval.min(Duration::from_secs(5));
			match response {
				Ok(Ok(true)) => {
					if !sent {
						self.ready.send_replace(true);
					}
					sent = true;
					if unavailable {
						tracing::info!("management hub reachable");
					}
					unavailable = false;
					retry = Duration::ZERO;
					next = now + self.period(idle);
				}
				Ok(Ok(false)) => {
					// Нет свободной сессии SSH. Проверяем локальное состояние пула, не создавая соединение.
					next = now + self.interval.min(Duration::from_secs(5));
				}
				_ => {
					if !unavailable {
						tracing::warn!("management report failed, retrying in background");
					}
					unavailable = true;
					retry = if retry.is_zero() {
						SECOND
					} else {
						(retry * 2).min(Duration::from_secs(60)).min(self.interval)
					};
					next = now + retry;
				}
			}
		};
		if graceful && sent {
			let _ = self.submit(source.read(&self, idle, true)).await;
		}
		source.progress
	}
}
