use crate::{
	language::{Language, t},
	tr,
};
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

fn stale() -> &'static str {
	t(
		"Состояние изменилось. Откройте раздел заново.",
		"State changed. Reopen this section.",
		"状态已改变，请重新打开本节。",
	)
}
const LIMIT: usize = 8 << 20;
const WAIT: Duration = Duration::from_secs(90);

#[derive(Serialize, Deserialize)]
pub enum Request {
	Language(String),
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
			_ => bail!(t(
				"Неожиданный ответ Retriever",
				"Unexpected response from Retriever",
				"Retriever 返回了意外响应"
			)),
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
	ensure!(
		n <= LIMIT,
		t(
			"Сообщение больше 8 МиБ",
			"Message exceeds 8 MiB",
			"消息超过 8 MiB"
		)
	);
	let mut bytes = Zeroizing::new(vec![0; n]);
	io.read_exact(&mut bytes).await?;
	serde_json::from_slice(&bytes).map_err(|_| {
		anyhow::anyhow!(t(
			"Неверное сообщение Retriever",
			"Invalid Retriever message",
			"无效的 Retriever 消息"
		))
	})
}

async fn write(io: &mut UnixStream, data: &impl Serialize) -> Result<()> {
	let bytes = Zeroizing::new(serde_json::to_vec(data)?);
	ensure!(
		bytes.len() <= LIMIT,
		t(
			"Сообщение больше 8 МиБ",
			"Message exceeds 8 MiB",
			"消息超过 8 MiB"
		)
	);
	io.write_u32(bytes.len() as u32).await?;
	io.write_all(&bytes).await?;
	Ok(())
}

pub struct Client(UnixStream);

impl Client {
	pub async fn connect(path: &Path) -> Result<Self> {
		let mut client = Self::open(path).await?;
		let lang = Language::current();
		// Старые процессы закрывают сокет при неизвестной команде.
		// Повторно открываем только соединение, до первой операции пользователя.
		if lang != Language::Ru
			&& client
				.call(Request::Language(lang.code().into()))
				.await
				.is_err()
		{
			return Self::open(path).await;
		}
		Ok(client)
	}

	async fn open(path: &Path) -> Result<Self> {
		let io = timeout(Duration::from_secs(2), UnixStream::connect(address(path)?))
			.await?
			.context(t(
				"Нет связи с процессом. Проверьте путь к YAML, пользователя и версию Retriever.",
				"Cannot reach the process. Check the YAML path, user and Retriever version.",
				"无法连接进程，请检查 YAML 路径、用户和 Retriever 版本。",
			))?;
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
			t(
				"Неизвестный владелец процесса Retriever",
				"Unknown Retriever process owner",
				"未知的 Retriever 进程所有者"
			)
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
		.context(t(
			"Нет ответа. Обновите состояние экземпляра.",
			"No response. Refresh the instance status.",
			"无响应，请刷新实例状态。",
		))?
		.context(t(
			"Связь с Retriever прервана. Проверьте состояние экземпляра.",
			"Lost connection to Retriever. Check the instance status.",
			"与 Retriever 的连接已断开，请检查实例状态。",
		))?;
		match reply {
			Reply::Error(e) => bail!("{e}"),
			v => Ok(v),
		}
	}
	pub async fn state(&mut self) -> Result<State> {
		let Reply::State(s) = self.call(Request::State).await? else {
			bail!(t(
				"Неожиданный ответ Retriever",
				"Unexpected response from Retriever",
				"Retriever 返回了意外响应"
			))
		};
		Ok(s)
	}
}

pub async fn health(cfg: crate::Config, path: &Path) -> Result<()> {
	// При временной замене слушателей адреса из исходного YAML уже неактуальны.
	if let Ok(mut client) = Client::open(path).await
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
			tracing::warn!(
				"{}",
				t(
					"Локальное управление TUI недоступно для этого пути",
					"Local TUI control is unavailable for this path",
					"此路径无法使用本地 TUI 控制"
				)
			);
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
	language: Language,
	settings: Arc<Settings>,
	generation: Option<u64>,
	approval: Option<(Instant, noyalib::Value, Duration)>,
	target: Option<(Instant, Target)>,
}

impl Session {
	fn new(settings: Arc<Settings>) -> Self {
		let generation = settings.control.current().map(|v| v.generation);
		Self {
			language: Language::Ru,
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
				result = self.language.scope(async { self.execute(req).await.unwrap_or_else(|e| Reply::Error(e.to_string())) }) => result,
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
			stale()
		);
		Ok(view)
	}

	async fn change(&self, command: Command) -> Result<Reply> {
		let rx = self
			.settings
			.control
			.submit(self.generation, command)
			.context(t(
				"Службы заняты. Проверьте состояние экземпляра.",
				"Services are busy. Check the instance status.",
				"服务繁忙，请检查实例状态。",
			))?;
		Ok(Reply::Text(
			rx.await
				.context(t(
					"Не удалось подтвердить переключение",
					"Could not confirm the change",
					"无法确认切换",
				))?
				.to_string(),
		))
	}

	async fn check(&mut self, yaml: String) -> Result<Reply> {
		let control = &self.settings.control;
		ensure!(
			control.trial().is_none(),
			t(
				"Сначала завершите текущую пробу",
				"Finish the current trial first",
				"请先结束当前试用"
			)
		);
		let c = control.clone();
		let lang = Language::current();
		let (doc, diag, url, delay) = tokio::task::spawn_blocking(move || {
			lang.sync_scope(|| {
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
		})
		.await
		.context(t("Ошибка проверки", "Validation failed", "验证失败"))?
		.map_err(|e| anyhow::anyhow!("{}", Failure::classify(&e, Failure::Config)))?;
		let (mut lines, message, allowed) =
			preflight::check(diag.net, diag.turn_udp, &preflight::Https, &url)
				.await
				.map_err(|_| {
					anyhow::anyhow!(t(
						"Doctor не завершил проверку",
						"Doctor did not finish",
						"Doctor 未完成检查"
					))
				})?;
		self.current()?;
		lines.extend([
			message,
			diag.info.notice().to_owned(),
			diag.info.summary().to_owned(),
		]);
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
		let hub = view
			.hub
			.as_ref()
			.context(t("Hub выключен", "Hub is disabled", "Hub 已停用"))?;
		let Some(state) = hub.remote(&name) else {
			return Ok(Reply::Agent {
				summary: t(
					"Только просмотр. Нет актуальных разрешений.",
					"Read only. No current permissions.",
					"只读。暂无有效权限。",
				)
				.into(),
				actions: vec![],
			});
		};
		let caps = state.capabilities;
		let mut summary = tr!("Роль · {}", "Role · {}", "角色 · {}", caps.role.as_str());
		if let Some(t) = &caps.trial {
			summary.push_str(&tr!(
				" · Автооткат через {} с",
				" · Rollback in {} s",
				" · {} 秒后自动回滚",
				t.remaining_secs
			));
		} else if caps.temporary {
			summary.push_str(t(
				" · Временные настройки",
				" · Temporary settings",
				" · 临时设置",
			));
		}
		let mut busy = false;
		if let Some(job) = state.latest {
			busy = matches!(job.phase, Phase::Queued | Phase::Sent);
			let phase = match job.phase {
				Phase::Queued => t("в очереди", "queued", "排队中"),
				Phase::Sent => t("передано", "sent", "已发送"),
				Phase::Succeeded => t("выполнено", "completed", "已完成"),
				Phase::Failed => t("ошибка", "failed", "失败"),
				Phase::Expired => t("время истекло", "expired", "已过期"),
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
					(
						t("Проверить маршрут", "Check route", "检查路由").into(),
						true,
					)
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
		let active = || {
			view.context(t(
				"Службы остановлены. Верните стартовую конфигурацию.",
				"Services stopped. Restore the startup configuration.",
				"服务已停止，请恢复启动配置。",
			))
		};
		match req {
			Request::Language(code) => {
				self.language = Language::parse(&code).unwrap_or_default();
				Ok(Reply::Text(self.language.code().into()))
			}
			Request::Health => {
				let v = active()?;
				if v.temporary {
					ensure!(
						crate::reverse_health::status(&v.net, true) == 2,
						t(
							"Пробросы SSH не готовы",
							"SSH forwards are not ready",
							"SSH 转发尚未就绪"
						)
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
						s.summary = info.summary().to_owned();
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
				Ok(Reply::Text(source.json(Some(&query)).map_err(|_| {
					anyhow::anyhow!(t("Отчёт недоступен", "Report unavailable", "报告不可用"))
				})?))
			}
			Request::Services => {
				let v = active()?;
				let mut text = tr!(
					"DNS\n{}\n\nЗеркало\n{}\n\nSmartDNS и GeoIP\n",
					"DNS\n{}\n\nMirror\n{}\n\nSmartDNS and GeoIP\n",
					"DNS\n{}\n\n镜像\n{}\n\nSmartDNS 和 GeoIP\n",
					v.net.dns_status(),
					v.info.as_ref().and_then(|i| i.mirror()).unwrap_or(t(
						"Выключено",
						"Disabled",
						"已停用"
					))
				);
				if let Some(rules) = &v.rules {
					text.push_str(&rules.status());
					for source in rules.source_status() {
						text.push_str("\n\n");
						text.push_str(&source);
					}
				} else {
					text.push_str(t(
						"Нет активных правил SNI",
						"No active SNI rules",
						"没有生效的 SNI 规则",
					));
				}
				Ok(Reply::Text(text))
			}
			Request::Diagnose(input) => {
				let v = active()?;
				let host = report::domain(&input).context(t(
					"Нужен домен или ссылка HTTP(S) без реквизитов",
					"Enter a domain or HTTP(S) URL without credentials",
					"请输入域名或不含凭据的 HTTP(S) 链接",
				))?;
				let diagnostic = report::Diagnostic {
					net: &v.net,
					rules: v.rules.as_deref(),
					info: v.info.as_ref().context(stale())?,
				};
				Ok(Reply::Text(diagnostic.page(&host).await.text))
			}
			Request::Refresh => {
				let v = active()?;
				let rules = v.rules.as_ref().context(t(
					"Нет активных правил SmartDNS",
					"No active SmartDNS rules",
					"没有生效的 SmartDNS 规则",
				))?;
				let _guard = control.refreshing.try_lock().context(t(
					"Обновление уже выполняется",
					"Update already in progress",
					"正在更新",
				))?;
				let status = tokio::select! {
					_ = v.net.shutdown.stop.cancelled() => bail!(stale()),
					result = rules.refresh() => if result.is_ok() {
						t("Обновление завершено", "Update complete", "更新完成")
					} else {
						t("Не все источники обновлены", "Some sources could not be updated", "部分来源未能更新")
					},
				};
				self.current()?;
				Ok(Reply::Text(format!("{status}\n{}", rules.status())))
			}
			Request::ClearDns | Request::ClearMirror | Request::Reconnect(_) => {
				let _guard = control.cache_guard().context(t(
					"Службы переключаются",
					"Switching services",
					"正在切换服务",
				))?;
				let v = self.current()?.context(stale())?;
				let text = match req {
					Request::ClearDns => {
						v.net.clear_dns_cache();
						t("Кеш DNS очищен", "DNS cache cleared", "DNS 缓存已清除").to_owned()
					}
					Request::ClearMirror => {
						let cache = v.cache.as_ref().and_then(|c| c.upgrade()).context(t(
							"Кеш зеркала выключен",
							"Mirror cache is disabled",
							"镜像缓存已停用",
						))?;
						let count = cache.clear().await.map_err(|_| {
							anyhow::anyhow!(t(
								"Не удалось полностью очистить кеш",
								"Could not clear the entire cache",
								"未能清除全部缓存"
							))
						})?;
						tr!(
							"Удалено объектов из кеша · {count}",
							"Cached objects removed · {count}",
							"已清除的缓存对象 · {count}"
						)
					}
					Request::Reconnect(name) => {
						let i = v
							.net
							.upstream_stats()
							.enumerate()
							.position(|(i, (_, _, pool))| {
								pool.is_some() && v.net.upstream_name(i) == name
							})
							.context(stale())?;
						v.net.reconnect_ssh(i).map_err(|_| {
							anyhow::anyhow!(t(
								"Не удалось переподключить SSH",
								"Could not reconnect SSH",
								"无法重新连接 SSH"
							))
						})?;
						tr!(
							"Запрошено переподключение «{name}»",
							"Reconnect requested for “{name}”",
							"已请求重新连接“{name}”"
						)
					}
					_ => unreachable!(),
				};
				Ok(Reply::Text(text))
			}
			Request::Web(ref name)
			| Request::Link(ref name, _)
			| Request::Enable(ref name, _, _) => {
				let _guard = control.cache_guard().context(t(
					"Службы переключаются",
					"Switching services",
					"正在切换服务",
				))?;
				let v = self.current()?.context(stale())?;
				let web = telegram_web_access(&v.document)
					.map_err(|_| anyhow::anyhow!(stale()))?
					.into_iter()
					.find(|w| w.name == *name && w.online())
					.context(stale())?;
				match req {
					Request::Link(_, id) => Ok(Reply::Text(
						web.link(&id)
							.map_err(|_| {
								anyhow::anyhow!(t(
									"Ссылка недоступна. Обновите список.",
									"Link unavailable. Refresh the list.",
									"链接不可用，请刷新列表。"
								))
							})?
							.to_string(),
					)),
					Request::Enable(_, id, enabled) => {
						web.set_enabled(&id, enabled)
							.map_err(|_| anyhow::anyhow!(stale()))?;
						Ok(Reply::Text(
							t(
								"Состояние доступа изменено",
								"Access status changed",
								"访问状态已更改",
							)
							.into(),
						))
					}
					_ => Ok(Reply::Web {
						keys: web.list().map_err(|_| anyhow::anyhow!(stale()))?,
						domain: web.domain,
					}),
				}
			}
			Request::Export { base } => {
				let doc = if base {
					control.base().context(stale())?
				} else {
					active()?.document.clone()
				};
				let yaml = noyalib::to_string(doc.as_ref()).map_err(|_| {
					anyhow::anyhow!(t(
						"Ошибка выгрузки YAML",
						"Could not export YAML",
						"导出 YAML 失败"
					))
				})?;
				ensure!(
					noyalib::from_str::<noyalib::Value>(&yaml).is_ok_and(|v| v == *doc),
					t(
						"Ошибка выгрузки YAML",
						"Could not export YAML",
						"导出 YAML 失败"
					)
				);
				Ok(Reply::Text(yaml))
			}
			Request::Check(yaml) => self.check(yaml).await,
			Request::Apply { timed } => {
				let (_, document, delay) = approval
					.filter(|(at, _, _)| at.elapsed() < WAIT)
					.context(t(
						"Снова запустите Doctor",
						"Run Doctor again",
						"请重新运行 Doctor",
					))?;
				ensure!(!timed || view.is_some(), stale());
				self.change(Command::Apply {
					document,
					trial: timed.then_some((-1, delay)),
				})
				.await
			}
			Request::Keep(id) => self.change(Command::Keep(id)).await,
			Request::Undo(id) => self.change(Command::Undo(id)).await,
			Request::Restore => {
				ensure!(
					view.is_none_or(|v| v.temporary && v.trial.is_none()),
					stale()
				);
				self.change(Command::Restore).await
			}
			Request::Agent(name) => self.agent(active()?, name),
			Request::Dispatch { index, domain } => {
				let (_, target) = target
					.filter(|(at, _)| at.elapsed() < WAIT)
					.context(stale())?;
				let mut op = target.actions.get(index).cloned().context(stale())?;
				if let Operation::Route { domain: host } = &mut op {
					*host = domain.context(t("Укажите домен", "Enter a domain", "请输入域名"))?;
				}
				let _guard = control.cache_guard().context(t(
					"Службы переключаются",
					"Switching services",
					"正在切换服务",
				))?;
				let v = self.current()?.context(stale())?;
				let id = v.hub.as_ref().context(stale())?.enqueue(
					&target.name,
					&target.boot,
					target.revision,
					op,
				)?;
				Ok(Reply::Text(tr!(
					"Задание {} в очереди. Обновите карточку для получения результата.",
					"Job {} queued. Refresh the card for the result.",
					"任务 {} 已加入队列，请刷新卡片查看结果。",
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
	async fn language_is_per_control_connection() -> Result<()> {
		let _guard = crate::ssh::tests::PORT_REBIND.read().await;
		let (addr, _reserved) = reserve_tcp()?;
		let doc = noyalib::from_str(&format!("metrics: {{listen: '{addr}'}}"))?;
		let (control, _service) = Supervisor::new(doc, None).await?;
		let path = tempfile::NamedTempFile::new()?;
		let _listener = listen(bind(path.path()).unwrap(), control).unwrap();
		let connect = |lang: Language| lang.scope(Client::connect(path.path()));
		let (en, zh, ru) = tokio::join!(
			connect(Language::En),
			connect(Language::Zh),
			connect(Language::Ru)
		);
		for (client, heading, error) in [
			(en, "Mirror", "No active SmartDNS rules"),
			(zh, "镜像", "没有生效的 SmartDNS 规则"),
			(ru, "Зеркало", "Нет активных правил SmartDNS"),
		] {
			let mut client = client?;
			assert!(
				client
					.call(Request::Services)
					.await?
					.text()?
					.contains(heading)
			);
			let failure = client.call(Request::Refresh).await.err().unwrap();
			assert_eq!(failure.to_string(), error);
		}
		Ok(())
	}

	#[tokio::test]
	async fn older_control_socket_reconnects_without_repeating_an_action() -> Result<()> {
		let path = tempfile::NamedTempFile::new()?;
		let socket = bind(path.path()).unwrap();
		let server = async {
			let (mut first, _) = socket.accept().await?;
			assert!(matches!(
				read::<Request>(&mut first).await?,
				Request::Language(_)
			));
			drop(first);
			let (mut second, _) = socket.accept().await?;
			assert!(matches!(
				read::<Request>(&mut second).await?,
				Request::ClearDns
			));
			write(&mut second, &Reply::Text("OK".into())).await
		};
		let client = Language::En.scope(async {
			let mut c = Client::connect(path.path()).await?;
			assert_eq!(c.call(Request::ClearDns).await?.text()?, "OK");
			Ok(())
		});
		timeout(Duration::from_secs(5), async {
			tokio::try_join!(server, client)
		})
		.await??;
		Ok(())
	}

	#[tokio::test]
	async fn agent_trial_controls_and_permissions_follow_the_viewer() -> Result<()> {
		let _guard = crate::ssh::tests::PORT_REBIND.read().await;
		let (addr, _reserved) = reserve_tcp()?;
		let doc = noyalib::from_str(&format!(
			"management:
  hub:
    listen: '{addr}'
    clients: [{{name: branch, token: '0123456789abcdef0123456789abcdef'}}]"
		))?;
		let (control, _service) = Supervisor::new(doc, None).await?;
		let hub = control.current().unwrap().hub.clone().unwrap();
		hub.update("branch", Report::default());
		let mut session = session(control);
		let Reply::State(state) = session.execute(Request::State).await? else {
			panic!()
		};
		assert_eq!(state.agents, [("branch".into(), "online".into())]);
		let mut caps = Capabilities {
			role: Role::Admin,
			revision: 1,
			temporary: true,
			..Default::default()
		};
		let card = || Request::Agent("branch".into());
		hub.set_remote("branch", caps.clone());
		let Reply::Agent { summary, .. } = Language::En.scope(session.execute(card())).await?
		else {
			panic!()
		};
		assert!(summary.contains("Temporary settings"));
		caps.trial = Some(crate::management::RemoteTrial {
			id: 8,
			remaining_secs: 90,
		});
		hub.set_remote("branch", caps);
		for (lang, timer, keep, undo) in [
			(
				Language::En,
				"Rollback in",
				"Keep trial profile",
				"Roll back trial profile",
			),
			(
				Language::Zh,
				"秒后自动回滚",
				"保留试运行配置",
				"回滚试运行配置",
			),
			(
				Language::Ru,
				"Автооткат через",
				"Оставить пробный профиль",
				"Откатить пробный профиль",
			),
		] {
			let Reply::Agent { summary, actions } = lang.scope(session.execute(card())).await?
			else {
				panic!()
			};
			assert!(summary.contains(timer), "{summary}");
			assert_eq!(actions.len(), 4);
			assert_eq!(actions[2].0, keep);
			assert_eq!(actions[3].0, undo);
		}
		assert!(hub.remote("branch").unwrap().latest.is_none());
		Ok(())
	}

	#[tokio::test]
	async fn local_errors_and_cache_counts_are_localized_without_exposing_credentials() -> Result<()>
	{
		let _guard = crate::ssh::tests::PORT_REBIND.read().await;
		let dir = tempfile::tempdir()?;
		let (addr, _reserved) = reserve_tcp()?;
		let doc = noyalib::from_str(&format!(
			"mirror: {{listen: '{addr}', publicUrl: 'http://{addr}', auth: {{password: 'fixture-secret'}}}}
cache: {{enabled: true, directory: '{}', maxSize: 1MiB}}
upstreams: [{{type: direct}}]",dir.path().display()
		))?;
		let (control, _service) = Supervisor::new(doc, None).await?;
		let mut session = session(control);
		for (lang, removed, stale) in [
			(Language::Zh, "已清除的缓存对象 · 0", "状态已改变"),
			(Language::En, "Cached objects removed · 0", "State changed"),
		] {
			let reply = lang.scope(session.execute(Request::ClearMirror)).await?;
			assert_eq!(reply.text()?, removed);
			let failure = lang
				.scope(session.execute(Request::Reconnect("fixture-secret".into())))
				.await
				.err()
				.unwrap()
				.to_string();
			assert!(failure.contains(stale) && !failure.contains("fixture-secret"));
			let services = lang
				.scope(session.execute(Request::Services))
				.await?
				.text()?;
			assert!(services.contains(&addr.to_string()) && !services.contains("fixture-secret"));
		}
		Ok(())
	}

	#[tokio::test]
	async fn invalid_control_frames_keep_the_client_language() -> Result<()> {
		let (mut client, mut server) = UnixStream::pair()?;
		server.write_u32((LIMIT + 1) as u32).await?;
		let too_large = Language::Zh
			.scope(read::<Reply>(&mut client))
			.await
			.err()
			.unwrap();
		assert_eq!(too_large.to_string(), "消息超过 8 MiB");
		server.write_u32(1).await?;
		server.write_u8(b'{').await?;
		let invalid = Language::En
			.scope(read::<Reply>(&mut client))
			.await
			.err()
			.unwrap();
		assert_eq!(invalid.to_string(), "Invalid Retriever message");
		let failure = Language::En
			.sync_scope(|| Reply::Health(true).text())
			.unwrap_err();
		assert_eq!(failure.to_string(), "Unexpected response from Retriever");
		Ok(())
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
