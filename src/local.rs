// Управление относится к одному запуску и одной ревизии служб. Клиент не
// выбирает поколение, результат Doctor или документ после проверки.
use crate::{
	config, dashboard,
	engine::{WebKey, telegram_web_access},
	management::{Operation, Phase, Role},
	runtime::{self, Command, Control, Failure, View},
	telegram::{preflight, remote::description, report},
};
use anyhow::{Context, Result, bail, ensure};
use nix::unistd::{Uid, User};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{path::Path, sync::Arc, time::Duration};
use tokio::{
	io::{AsyncReadExt, AsyncWriteExt},
	net::{UnixListener, UnixStream},
	task::JoinSet,
	time::{Instant, timeout},
};
use tokio_util::task::AbortOnDropHandle;
use zeroize::Zeroizing;

pub use crate::telegram::wizard::{Editor, EntryMode};

const STALE: &str = "Состояние изменилось. Откройте раздел заново.";
const LIMIT: usize = 8 << 20;
const WAIT: Duration = Duration::from_secs(90);

#[derive(Serialize, Deserialize)]
pub enum Request {
	Health,
	State,
	Statistics(String),
	Services,
	Diagnose(String),
	Refresh,
	ClearDns,
	ClearMirror,
	Reconnect(String),
	Web(String),
	Link(String, String),
	Enable(String, String, bool),
	Export {
		base: bool,
	},
	Check(String),
	Apply {
		timed: bool,
	},
	Keep(u64),
	Undo(u64),
	Restore,
	Agent(String),
	Dispatch {
		index: usize,
		domain: Option<String>,
	},
}

#[derive(Serialize, Deserialize)]
pub struct State {
	pub active: bool,
	pub temporary: bool,
	pub trial: Option<(u64, u64)>,
	pub ssh: Vec<String>,
	pub web: Vec<String>,
	pub agents: Vec<(String, String)>,
	pub summary: String,
}

#[derive(Serialize, Deserialize)]
pub enum Reply {
	Health(bool),
	State(State),
	Text(String),
	Web {
		domain: String,
		keys: Vec<WebKey>,
	},
	Checked {
		report: String,
		allowed: bool,
		seconds: u64,
	},
	Agent {
		summary: String,
		actions: Vec<(String, bool)>,
	},
	Error(String),
}

impl Reply {
	pub fn text(self) -> Result<String> {
		match self {
			Self::Text(t) => Ok(t),
			_ => bail!("Неожиданный ответ Retriever"),
		}
	}
}

fn address(path: &Path) -> Result<String> {
	let path = path.canonicalize().or_else(|_| std::path::absolute(path))?;
	let hash = Sha256::digest(path.as_os_str().as_encoded_bytes());
	Ok(format!(
		"\0retriever.control.{}",
		base16ct::lower::encode_string(&hash)
	))
}

async fn read<T: DeserializeOwned>(io: &mut UnixStream) -> Result<T> {
	let n = io.read_u32().await? as usize;
	ensure!(n <= LIMIT, "Сообщение больше 8 МиБ");
	let mut bytes = Zeroizing::new(vec![0; n]);
	io.read_exact(&mut bytes).await?;
	serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("Неверное сообщение Retriever"))
}

async fn write(io: &mut UnixStream, data: &impl Serialize) -> Result<()> {
	let bytes = Zeroizing::new(serde_json::to_vec(data)?);
	ensure!(bytes.len() <= LIMIT, "Сообщение больше 8 МиБ");
	io.write_u32(bytes.len() as u32).await?;
	io.write_all(&bytes).await?;
	Ok(())
}

pub struct Client(UnixStream);

impl Client {
	pub async fn connect(path: &Path) -> Result<Self> {
		let io = timeout(Duration::from_secs(2), UnixStream::connect(address(path)?))
			.await?
			.context(
				"Нет связи с процессом. Проверьте путь к YAML, пользователя и версию Retriever.",
			)?;
		let uid = io.peer_cred()?.uid();
		let me = Uid::effective();
		ensure!(
			uid == me.as_raw()
				|| (me.is_root()
					&& (path
						.metadata()
						.is_ok_and(|f| std::os::unix::fs::MetadataExt::uid(&f) == uid)
						|| (path.starts_with("/etc/retriever")
							&& User::from_name("retriever")?
								.is_some_and(|u| u.uid.as_raw() == uid)))),
			"Неизвестный владелец процесса Retriever"
		);
		Ok(Self(io))
	}
	pub async fn call(&mut self, req: Request) -> Result<Reply> {
		let wait = match req {
			Request::Check(_)
			| Request::Refresh
			| Request::Apply { .. }
			| Request::Restore
			| Request::Undo(_)
			| Request::Keep(_)
			| Request::ClearMirror => Duration::from_secs(900),
			Request::Diagnose(_) => WAIT,
			_ => Duration::from_secs(5),
		};
		let reply = timeout(wait, async {
			write(&mut self.0, &req).await?;
			read::<Reply>(&mut self.0).await
		})
		.await
		.context("Нет ответа. Обновите состояние экземпляра.")?
		.context("Связь с Retriever прервана. Проверьте состояние экземпляра.")?;
		match reply {
			Reply::Error(e) => bail!("{e}"),
			v => Ok(v),
		}
	}
	pub async fn state(&mut self) -> Result<State> {
		let Reply::State(s) = self.call(Request::State).await? else {
			bail!("Неожиданный ответ Retriever")
		};
		Ok(s)
	}
}

pub async fn health(cfg: crate::Config, path: &Path) -> Result<()> {
	// При временной замене слушателей адреса из исходного YAML уже неактуальны.
	if let Ok(mut client) = Client::connect(path).await
		&& let Reply::Health(true) = client.call(Request::Health).await?
	{
		return Ok(());
	}
	crate::health(cfg).await
}

pub async fn run(document: noyalib::Value, path: &Path) -> Result<()> {
	runtime::run_with(document, Some(path)).await
}

pub(crate) fn bind(path: &Path) -> Option<UnixListener> {
	match address(path).and_then(|a| Ok(UnixListener::bind(a)?)) {
		Ok(socket) => Some(socket),
		Err(_) => {
			tracing::warn!("Локальное управление TUI недоступно для этого пути");
			None
		}
	}
}

pub(crate) fn listen(socket: UnixListener, control: Control) -> Option<AbortOnDropHandle<()>> {
	let view = control.current()?;
	let storage = Arc::new(dashboard::Storage::default());
	let sampler = dashboard::sampler(view.net.metrics.clone(), storage.clone(), dashboard::day());
	let settings = Arc::new(Settings { storage, control });
	Some(AbortOnDropHandle::new(tokio::spawn(async move {
		let _sampler = sampler;
		let mut sessions = JoinSet::new();
		loop {
			tokio::select! {
				Some(_) = sessions.join_next() => (),
				accepted = socket.accept() => {
					let Ok((io, _)) = accepted else { break };
					if sessions.len() < 32 && io.peer_cred().is_ok_and(|c| c.uid() == 0 || c.uid() == Uid::effective().as_raw()) {
						let settings = settings.clone();
						sessions.spawn(async move { let _ = Session::new(settings).serve(io).await; });
					}
				}
			}
		}
	})))
}

struct Settings {
	control: Control,
	storage: Arc<dashboard::Storage>,
}
struct Target {
	name: String,
	boot: String,
	revision: u64,
	actions: Vec<Operation>,
}
struct Session {
	settings: Arc<Settings>,
	generation: Option<u64>,
	approval: Option<(Instant, noyalib::Value, Duration)>,
	target: Option<(Instant, Target)>,
}

impl Session {
	fn new(settings: Arc<Settings>) -> Self {
		let generation = settings.control.current().map(|v| v.generation);
		Self {
			settings,
			generation,
			approval: None,
			target: None,
		}
	}
	async fn serve(mut self, mut io: UnixStream) -> Result<()> {
		loop {
			let req = timeout(Duration::from_secs(600), read(&mut io)).await??;
			let reply = tokio::select! {
				result = self.execute(req) => result.unwrap_or_else(|e| Reply::Error(e.to_string())),
				// После подтверждения переключение и таймер принадлежат Supervisor.
				_ = io.read_u8() => return Ok(()),
			};
			timeout(Duration::from_secs(5), write(&mut io, &reply)).await??;
		}
	}

	fn current(&self) -> Result<Option<Arc<View>>> {
		let view = self.settings.control.current();
		ensure!(
			view.as_ref().map(|v| v.generation) == self.generation
				&& view.as_ref().is_none_or(|v| v.ready),
			STALE
		);
		Ok(view)
	}

	async fn change(&self, command: Command) -> Result<Reply> {
		let rx = self
			.settings
			.control
			.submit(self.generation, command)
			.context("Службы заняты. Проверьте состояние экземпляра.")?;
		Ok(Reply::Text(
			rx.await
				.context("Не удалось подтвердить переключение")?
				.to_string(),
		))
	}

	async fn check(&mut self, yaml: String) -> Result<Reply> {
		let control = &self.settings.control;
		ensure!(control.trial().is_none(), "Сначала завершите текущую пробу");
		let c = control.clone();
		let (doc, diag, url, delay) = tokio::task::spawn_blocking(move || {
			let mut doc = crate::telegram::wizard::parse(&yaml)?;
			config::expand(&mut doc)?;
			let diag = c.diagnostic(doc.clone())?;
			let bot = c
				.base()
				.as_ref()
				.and_then(|base| base.get("telegram"))
				.filter(|bot| !bot.is_null())
				.map(noyalib::from_value::<crate::telegram::Config>)
				.transpose()?;
			let (url, delay) = match bot {
				Some(bot) => (bot.doctor_url()?, bot.rollback_timeout()),
				None => (
					url::Url::parse(crate::DEFAULT_URL)?,
					crate::telegram::DEFAULT_ROLLBACK,
				),
			};
			Ok::<_, anyhow::Error>((doc, diag, url, delay))
		})
		.await
		.context("Ошибка проверки")?
		.map_err(|e| anyhow::anyhow!("{}", Failure::classify(&e, Failure::Config)))?;
		let (mut lines, message, allowed) =
			preflight::check(diag.net, diag.turn_udp, &preflight::Https, &url)
				.await
				.map_err(|_| anyhow::anyhow!("Doctor не завершил проверку"))?;
		self.current()?;
		lines.extend([message, diag.info.notice, diag.info.summary]);
		if allowed {
			self.approval = Some((Instant::now(), doc, delay));
		}
		Ok(Reply::Checked {
			report: lines.join("\n"),
			allowed,
			seconds: delay.as_secs(),
		})
	}
	fn agent(&mut self, view: &View, name: String) -> Result<Reply> {
		let hub = view.hub.as_ref().context("Hub выключен")?;
		let Some(state) = hub.remote(&name) else {
			return Ok(Reply::Agent {
				summary: "Только просмотр. Нет актуальных разрешений.".into(),
				actions: vec![],
			});
		};
		let caps = state.capabilities;
		let mut summary = format!("Роль · {}", caps.role.as_str());
		if let Some(t) = &caps.trial {
			summary.push_str(&format!(" · Автооткат через {} с", t.remaining_secs));
		} else if caps.temporary {
			summary.push_str(" · Временные настройки");
		}
		let mut busy = false;
		if let Some(job) = state.latest {
			busy = matches!(job.phase, Phase::Queued | Phase::Sent);
			let phase = match job.phase {
				Phase::Queued => "в очереди",
				Phase::Sent => "передано",
				Phase::Succeeded => "выполнено",
				Phase::Failed => "ошибка",
				Phase::Expired => "время истекло",
			};
			summary.push_str(&format!(
				"\n{} · {} · {phase}\n{}",
				&job.id[..8],
				description(&job.operation),
				job.message.unwrap_or_default()
			));
		}
		let mut actions = vec![Operation::Doctor];
		if caps.role >= Role::Diagnostics {
			actions.push(Operation::Route {
				domain: String::new(),
			});
		}
		actions.extend(caps.ssh.iter().map(|s| Operation::Reconnect {
			upstream: s.clone(),
		}));
		actions.extend(caps.listeners.iter().map(|l| Operation::Listener {
			name: l.name.clone(),
			enabled: !l.enabled,
		}));
		actions.extend(
			caps.profiles
				.iter()
				.map(|p| Operation::Apply { profile: p.clone() }),
		);
		if let Some(t) = &caps.trial {
			actions.extend([
				Operation::Keep { trial: t.id },
				Operation::Undo { trial: t.id },
			]);
		}
		actions.push(Operation::Restore);
		actions.retain(|op| !busy && (matches!(op, Operation::Route { .. }) || caps.allows(op)));
		let labels = actions
			.iter()
			.map(|op| {
				if matches!(op, Operation::Route { .. }) {
					("Проверить маршрут".into(), true)
				} else {
					(description(op), false)
				}
			})
			.collect();
		self.target = Some((
			Instant::now(),
			Target {
				name,
				boot: state.boot_id,
				revision: caps.revision,
				actions,
			},
		));
		Ok(Reply::Agent {
			summary,
			actions: labels,
		})
	}
	async fn execute(&mut self, req: Request) -> Result<Reply> {
		let control = &self.settings.control;
		let approval = self.approval.take();
		let target = self.target.take();
		if matches!(req, Request::State) {
			self.generation = control.current().map(|v| v.generation);
		}
		let current = self.current()?;
		let view = current.as_deref();
		let active = || view.context("Службы остановлены. Верните стартовую конфигурацию.");
		match req {
			Request::Health => {
				let v = active()?;
				if v.temporary {
					ensure!(
						crate::reverse_health::status(&v.net, true) == 2,
						"Пробросы SSH не готовы"
					);
				}
				Ok(Reply::Health(v.temporary))
			}
			Request::State => {
				let mut s = State {
					active: view.is_some(),
					temporary: false,
					trial: None,
					ssh: vec![],
					web: vec![],
					agents: vec![],
					summary: String::new(),
				};
				if let Some(v) = view {
					s.temporary = v.temporary;
					s.trial = v.trial.as_ref().map(|t| {
						(
							t.id,
							t.until
								.saturating_duration_since(Instant::now())
								.as_secs_f64()
								.ceil() as u64,
						)
					});
					s.ssh = v
						.net
						.upstream_stats()
						.enumerate()
						.filter(|(_, (_, _, pool))| pool.is_some())
						.map(|(i, _)| v.net.upstream_name(i).to_owned())
						.collect();
					if let Some(info) = &v.info {
						s.web = info.web_inputs.clone();
						s.summary = info.summary.clone();
					}
					if let Some(hub) = &v.hub {
						s.agents = hub
							.instances()
							.into_iter()
							.map(|a| (a.name, a.state.to_owned()))
							.collect();
					}
				}
				Ok(Reply::State(s))
			}
			Request::Statistics(query) => {
				let v = active()?;
				let source = dashboard::Source {
					net: &v.net,
					hub: v.hub.as_ref(),
					cache: v.cache.as_ref(),
					temporary: v.temporary,
					certificates: &v.certificates,
					storage: &self.settings.storage,
					history: dashboard::day(),
					interval: Duration::from_secs(2),
				};
				Ok(Reply::Text(
					source
						.json(Some(&query))
						.map_err(|_| anyhow::anyhow!("Отчёт недоступен"))?,
				))
			}
			Request::Services => {
				let v = active()?;
				let mut text = format!(
					"DNS\n{}\n\nЗеркало\n{}\n\nSmartDNS и GeoIP\n",
					v.net.dns_status(),
					v.info
						.as_ref()
						.and_then(|i| i.mirror.as_deref())
						.unwrap_or("Выключено")
				);
				if let Some(rules) = &v.rules {
					text.push_str(&rules.status());
					for source in rules.source_status() {
						text.push_str("\n\n");
						text.push_str(&source);
					}
				} else {
					text.push_str("Нет активных правил SNI");
				}
				Ok(Reply::Text(text))
			}
			Request::Diagnose(input) => {
				let v = active()?;
				let host = report::domain(&input)
					.context("Нужен домен или ссылка HTTP(S) без реквизитов")?;
				let diagnostic = report::Diagnostic {
					net: &v.net,
					rules: v.rules.as_deref(),
					info: v.info.as_ref().context(STALE)?,
				};
				Ok(Reply::Text(diagnostic.page(&host).await.text))
			}
			Request::Refresh => {
				let v = active()?;
				let rules = v.rules.as_ref().context("Нет активных правил SmartDNS")?;
				let _guard = control
					.refreshing
					.try_lock()
					.context("Обновление уже выполняется")?;
				let status = tokio::select! {
					_ = v.net.shutdown.stop.cancelled() => bail!(STALE),
					result = rules.refresh() => if result.is_ok() {
						"Обновление завершено"
					} else {
						"Не все источники обновлены"
					},
				};
				self.current()?;
				Ok(Reply::Text(format!("{status}\n{}", rules.status())))
			}
			Request::ClearDns | Request::ClearMirror | Request::Reconnect(_) => {
				let _guard = control.cache_guard().context("Службы переключаются")?;
				let v = self.current()?.context(STALE)?;
				let text = match req {
					Request::ClearDns => {
						v.net.clear_dns_cache();
						"Кеш DNS очищен".to_owned()
					}
					Request::ClearMirror => {
						let cache = v
							.cache
							.as_ref()
							.and_then(|c| c.upgrade())
							.context("Кеш зеркала выключен")?;
						let count = cache
							.clear()
							.await
							.map_err(|_| anyhow::anyhow!("Не удалось полностью очистить кеш"))?;
						format!("Удалено объектов из кеша · {count}")
					}
					Request::Reconnect(name) => {
						let i = v
							.net
							.upstream_stats()
							.enumerate()
							.position(|(i, (_, _, pool))| {
								pool.is_some() && v.net.upstream_name(i) == name
							})
							.context(STALE)?;
						v.net
							.reconnect_ssh(i)
							.map_err(|_| anyhow::anyhow!("Не удалось переподключить SSH"))?;
						format!("Запрошено переподключение «{name}»")
					}
					_ => unreachable!(),
				};
				Ok(Reply::Text(text))
			}
			Request::Web(ref name)
			| Request::Link(ref name, _)
			| Request::Enable(ref name, _, _) => {
				let _guard = control.cache_guard().context("Службы переключаются")?;
				let v = self.current()?.context(STALE)?;
				let web = telegram_web_access(&v.document)
					.map_err(|_| anyhow::anyhow!(STALE))?
					.into_iter()
					.find(|w| w.name == *name && w.online())
					.context(STALE)?;
				match req {
					Request::Link(_, id) => Ok(Reply::Text(
						web.link(&id)
							.map_err(|_| anyhow::anyhow!("Ссылка недоступна. Обновите список."))?
							.to_string(),
					)),
					Request::Enable(_, id, enabled) => {
						web.set_enabled(&id, enabled)
							.map_err(|_| anyhow::anyhow!(STALE))?;
						Ok(Reply::Text("Состояние доступа изменено".into()))
					}
					_ => Ok(Reply::Web {
						keys: web.list().map_err(|_| anyhow::anyhow!(STALE))?,
						domain: web.domain,
					}),
				}
			}
			Request::Export { base } => {
				let doc = if base {
					control.base().context(STALE)?
				} else {
					active()?.document.clone()
				};
				let yaml = noyalib::to_string(doc.as_ref())
					.map_err(|_| anyhow::anyhow!("Ошибка выгрузки YAML"))?;
				ensure!(
					noyalib::from_str::<noyalib::Value>(&yaml).is_ok_and(|v| v == *doc),
					"Ошибка выгрузки YAML"
				);
				Ok(Reply::Text(yaml))
			}
			Request::Check(yaml) => self.check(yaml).await,
			Request::Apply { timed } => {
				let (_, document, delay) = approval
					.filter(|(at, _, _)| at.elapsed() < WAIT)
					.context("Снова запустите Doctor")?;
				ensure!(!timed || view.is_some(), STALE);
				self.change(Command::Apply {
					document,
					trial: timed.then_some((-1, delay)),
				})
				.await
			}
			Request::Keep(id) => self.change(Command::Keep(id)).await,
			Request::Undo(id) => self.change(Command::Undo(id)).await,
			Request::Restore => {
				ensure!(view.is_none_or(|v| v.temporary && v.trial.is_none()), STALE);
				self.change(Command::Restore).await
			}
			Request::Agent(name) => self.agent(active()?, name),
			Request::Dispatch { index, domain } => {
				let (_, t) = target
					.filter(|(at, _)| at.elapsed() < WAIT)
					.context(STALE)?;
				let mut op = t.actions.get(index).cloned().context(STALE)?;
				if let Operation::Route { domain: host } = &mut op {
					*host = domain.context("Укажите домен")?;
				}
				let _guard = control.cache_guard().context("Службы переключаются")?;
				let v = self.current()?.context(STALE)?;
				let id = v
					.hub
					.as_ref()
					.context(STALE)?
					.enqueue(&t.name, &t.boot, t.revision, op)?;
				Ok(Reply::Text(format!(
					"Задание {} в очереди. Обновите карточку для получения результата.",
					&id[..8]
				)))
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{
		management::{Capabilities, Report, Switch},
		runtime::Supervisor,
		ssh::tests::reserve_tcp,
	};
	use tokio::net::{TcpListener, TcpStream};

	fn session(control: Control) -> Session {
		Session::new(Arc::new(Settings {
			control,
			storage: Arc::default(),
		}))
	}

	#[tokio::test]
	async fn hub_rechecks_revision_role_and_single_use_selection() -> Result<()> {
		let _guard = crate::ssh::tests::PORT_REBIND.read().await;
		let (addr, _reserved) = reserve_tcp()?;
		let yaml = format!(
			"management:
  hub:
    listen: '{addr}'
    clients: [{{name: branch, token: '0123456789abcdef0123456789abcdef'}}]"
		);
		let (control, _service) = Supervisor::new(noyalib::from_str(&yaml)?, None).await?;
		let hub = control.current().unwrap().hub.clone().unwrap();
		let mut session = session(control);
		let card = || Request::Agent("branch".into());
		let dispatch = || Request::Dispatch {
			index: 3,
			domain: None,
		};
		let Reply::Agent { actions, .. } = session.execute(card()).await? else {
			panic!()
		};
		assert!(actions.is_empty());
		hub.update("branch", Report::default());
		let mut caps = Capabilities {
			role: Role::Admin,
			revision: 1,
			ssh: vec!["outside".into()],
			listeners: vec![Switch {
				name: "entry".into(),
				enabled: true,
			}],
			profiles: vec!["demo".into()],
			..Default::default()
		};
		hub.set_remote("branch", caps.clone());
		let Reply::Agent { actions, .. } = session.execute(card()).await? else {
			panic!()
		};
		assert_eq!(actions.len(), 5);
		assert!(actions[1].1 && actions[3].0.contains("entry") && actions[4].0.contains("demo"));
		caps.revision += 1;
		hub.set_remote("branch", caps.clone());
		assert!(session.execute(dispatch()).await.is_err());
		session.execute(card()).await?;
		caps.role = Role::Diagnostics;
		hub.set_remote("branch", caps.clone());
		assert!(session.execute(dispatch()).await.is_err());
		let Reply::Agent { actions, .. } = session.execute(card()).await? else {
			panic!()
		};
		assert_eq!(actions.len(), 2);
		assert!(
			session
				.execute(Request::Dispatch {
					index: 1,
					domain: Some("http://bad/".into())
				})
				.await
				.is_err()
		);
		caps.role = Role::Control;
		hub.set_remote("branch", caps);
		session.execute(card()).await?;
		assert!(
			session
				.execute(dispatch())
				.await?
				.text()?
				.contains("очереди")
		);
		assert!(session.execute(dispatch()).await.is_err());
		let Reply::Agent { summary, actions } = session.execute(card()).await? else {
			panic!()
		};
		assert!(actions.is_empty() && summary.contains("entry") && summary.contains("очереди"));
		let op = hub.remote("branch").unwrap().latest.unwrap().operation;
		assert_eq!(
			op,
			Operation::Listener {
				name: "entry".into(),
				enabled: false
			}
		);
		Ok(())
	}

	#[tokio::test]
	async fn abandoned_trial_rolls_back_without_bot_and_rejects_expired_approval() -> Result<()> {
		let _guard = crate::ssh::tests::PORT_REBIND.read().await;
		let (a, _original) = reserve_tcp()?;
		let (b, _temporary) = reserve_tcp()?;
		let doc = noyalib::from_str(&format!(
			"metrics: {{listen: '{a}'}}
telegram: {{token: '123:fixture',admins: [42],transport: direct,rollbackTimeout: 1s}}"
		))?;
		let (control, server) = Supervisor::new(doc, None).await?;
		let base = control.base().unwrap();
		let (tx, rx) = tokio::sync::oneshot::channel();
		let task = tokio::spawn(server.run(async { rx.await.unwrap_or(false) }));
		let mut s = session(control.clone());
		let req =
			format!("metrics: {{listen: '{b}'}}\ntelegram: {{token: '123:another',admins: [1]}}");
		let Reply::Checked {
			allowed,
			seconds,
			report,
		} = s.execute(Request::Check(req.clone())).await?
		else {
			panic!()
		};
		assert!(
			allowed && seconds == 1 && !report.contains("fixture") && !report.contains("another")
		);
		s.approval.as_mut().unwrap().0 -= WAIT;
		assert!(s.execute(Request::Apply { timed: true }).await.is_err());
		s.execute(Request::Check(req)).await?;
		s.execute(Request::Apply { timed: true }).await?;
		drop(s);
		let trial = control.current().unwrap();
		assert!(trial.temporary && trial.trial.as_ref().unwrap().admin < 0);
		assert_eq!(trial.document["telegram"], base["telegram"]);
		timeout(Duration::from_secs(5), async {
			while control.current().is_none_or(|v| v.temporary) {
				tokio::time::sleep(Duration::from_millis(20)).await;
			}
		})
		.await?;
		assert_eq!(control.current().unwrap().document, base);
		tx.send(true).unwrap();
		task.await??;
		Ok(())
	}

	#[tokio::test]
	async fn null_telegram_uses_default_doctor_settings() -> Result<()> {
		let (port, _reserved) = reserve_tcp()?;
		let yaml = format!("metrics: {{listen: '{port}'}}");
		let base = noyalib::from_str(&format!("{yaml}\ntelegram: null"))?;
		let (control, _server) = Supervisor::new(base, None).await?;
		let Reply::Checked {
			allowed, seconds, ..
		} = session(control).execute(Request::Check(yaml)).await?
		else {
			panic!()
		};
		assert!(allowed);
		assert_eq!(seconds, crate::telegram::DEFAULT_ROLLBACK.as_secs());
		Ok(())
	}

	#[tokio::test]
	async fn expired_local_trial_stops_until_previous_port_is_free() -> Result<()> {
		let _guard = crate::ssh::tests::PORT_REBIND.read().await;
		let (a, _original) = reserve_tcp()?;
		let (b, _temporary) = reserve_tcp()?;
		let base = noyalib::from_str(&format!("metrics: {{listen: '{a}'}}"))?;
		let (control, server) = Supervisor::new(base, None).await?;
		let (tx, rx) = tokio::sync::oneshot::channel();
		let task = tokio::spawn(server.run(async { rx.await.unwrap_or(false) }));
		let mut s = session(control.clone());
		s.execute(Request::Check(format!("metrics: {{listen: '{b}'}}")))
			.await?;
		s.execute(Request::Apply { timed: true }).await?;
		drop(s);
		let trial = control.trial().unwrap();
		assert!(TcpStream::connect(b).await.is_ok());
		let busy = TcpListener::bind(a).await?;
		let mut changes = control.changes();
		tokio::time::pause();
		tokio::time::advance(trial.until.saturating_duration_since(Instant::now())).await;
		tokio::time::resume();
		timeout(Duration::from_secs(3), changes.wait_for(Option::is_none)).await??;
		assert!(TcpStream::connect(b).await.is_err());
		drop(busy);
		tokio::time::pause();
		tokio::time::advance(Duration::from_secs(6)).await;
		tokio::time::resume();
		timeout(Duration::from_secs(3), changes.wait_for(Option::is_some)).await??;
		assert!(!control.current().unwrap().temporary);
		assert!(TcpStream::connect(a).await.is_ok());
		assert!(TcpStream::connect(b).await.is_err());
		tx.send(true).unwrap();
		task.await??;
		Ok(())
	}

	#[test]
	fn nested_editor_and_templates_keep_secrets_private() -> Result<()> {
		let mut editor = Editor::open("telegram: {token: '123:fixture', admins: [17]}")?;
		let choose = |editor: &mut Editor, label: &str| {
			let index = editor.choices().iter().position(|v| *v == label).unwrap();
			editor.select(index);
		};
		choose(&mut editor, "telegram");
		choose(&mut editor, "token");
		choose(&mut editor, "Ввести значение");
		assert!(matches!(editor.mode(), Some(EntryMode::Text(true))));
		assert!(!editor.title().contains("fixture"));
		editor.input("123:new");
		assert!(editor.yaml()?.contains("123:new"));
		choose(&mut editor, "К началу");
		choose(&mut editor, "Шаблоны");
		choose(&mut editor, "SOCKS5");
		choose(&mut editor, "Заменить черновик");
		assert!(editor.root());
		assert!(editor.yaml()?.contains("socks"));
		assert!(!editor.back());
		Ok(())
	}
}
