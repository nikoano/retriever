use super::*;
use crate::{
	net::doctor::Probe,
	runtime::{Command, DraftDiagnostic, Outcome},
};
use futures_util::{StreamExt, stream};
use std::sync::OnceLock;
use tokio_util::task::AbortOnDropHandle;
use url::Url;

#[async_trait::async_trait]
pub(crate) trait Doctor: Send + Sync {
	async fn run(&self, net: &Network, url: &Url) -> Result<Vec<Probe>>;
}
pub(crate) struct Https;
#[async_trait::async_trait]
impl Doctor for Https {
	async fn run(&self, net: &Network, url: &Url) -> Result<Vec<Probe>> {
		net.probes(url).await
	}
}

struct Approval {
	key: String,
	timed: Option<String>,
	at: Instant,
}

pub(super) struct Job {
	approval: Arc<OnceLock<Approval>>,
	_task: AbortOnDropHandle<()>,
}
impl Dialog {
	pub(super) fn approved(&mut self, key: &str) -> Option<bool> {
		let job = self.probe.take()?;
		let approval = job.approval.get()?;
		if approval.at.elapsed() >= Duration::from_secs(90) {
			return None;
		}
		if key == approval.key {
			return Some(false);
		}
		(approval.timed.as_deref() == Some(key)).then_some(true)
	}
}

pub(super) fn meeting_error(error: &anyhow::Error) -> Option<&'static str> {
	use crate::meeting::Error;
	Some(match error.downcast_ref::<Error>()? {
		Error::Unavailable => t(
			"В этой сборке нет адаптера выбранной площадки встреч.",
			"This build has no adapter for the selected meeting provider.",
			"此版本不包含所选会议平台的适配器。",
		),
		Error::TemporarilyUnavailable => t(
			"Сервис встреч временно недоступен. Повторите позже.",
			"Meeting service temporarily unavailable. Try again later.",
			"会议服务暂时不可用。请稍后重试。",
		),
		Error::ConfirmationRequired => t(
			"Подтвердите вход во встречу на стороне площадки.",
			"Confirm joining the meeting on the provider’s platform.",
			"请在会议平台确认加入会议。",
		),
		Error::Denied => t(
			"Площадка не разрешила подключение к приёмнику.",
			"The provider denied access to the receiver.",
			"会议平台拒绝连接到接收端。",
		),
		Error::Ended => t(
			"Встреча завершена.",
			"The meeting has ended.",
			"会议已结束。",
		),
		Error::Expired => t(
			"Срок действия приглашения или доступа истёк.",
			"The invitation or access has expired.",
			"邀请或访问权限已过期。",
		),
		Error::InvalidSession => t(
			"Площадка вернула некорректные данные сеанса.",
			"The provider returned invalid session data.",
			"会议平台返回了无效的会话数据。",
		),
	})
}

fn failure(error: &anyhow::Error) -> &'static str {
	if error.is::<tokio::time::error::Elapsed>() {
		t("таймаут", "timeout", "超时")
	} else if error.is::<tokio_rustls::rustls::Error>() {
		t("ошибка TLS", "TLS error", "TLS 错误")
	} else {
		meeting_error(error).unwrap_or(t(
			"сбой подключения, DNS или TLS",
			"connection, DNS or TLS failure",
			"连接、DNS 或 TLS 失败",
		))
	}
}

fn result(probe: &Probe) -> String {
	match &probe.response {
		Ok(status) => format!("HTTP {}", status.as_u16()),
		Err(e) => failure(e).into(),
	}
}

fn summary(probes: &[Probe], turns: &[(String, Result<()>)]) -> (String, bool) {
	if turns.iter().any(|(_, result)| result.is_err()) {
		return (
			t(
				"Проверка одного или нескольких входов turnUdp не прошла. Изменения заблокированы.",
				"One or more turnUdp listeners failed the check. Changes are blocked.",
				"一个或多个 turnUdp 监听器未通过检查。已阻止更改。",
			)
			.to_owned(),
			false,
		);
	}
	if probes.is_empty() {
		let text = if turns.is_empty() {
			t(
				"Выходов нет. Сетевая проверка не требуется.",
				"No upstreams. No network check needed.",
				"没有出口，无需检查网络。",
			)
		} else {
			t(
				"Все входы turnUdp прошли проверку.",
				"All turnUdp listeners passed.",
				"所有 turnUdp 监听器均已通过检查。",
			)
		};
		return (text.to_owned(), true);
	}
	let good = probes.iter().filter(|p| p.passed()).count();
	let text = if good == 0 {
		t(
			"Нет доступных выходов. Изменения заблокированы.",
			"No upstream is available. Changes are blocked.",
			"没有可用出口。已阻止更改。",
		)
	} else if good < probes.len() {
		t(
			"Часть выходов недоступна. Проверьте порядок резервирования.",
			"Some upstreams are unavailable. Check the failover order.",
			"部分出口不可用。请检查故障转移顺序。",
		)
	} else {
		t(
			"Все выходы прошли проверку.",
			"All upstreams passed.",
			"所有出口均已通过检查。",
		)
	};
	(
		tr!(
			"{text}\nУспешно · {good} из {}",
			"{text}\nPassed · {good} of {}",
			"{text}\n已通过 · {good} / {}",
			probes.len()
		),
		good > 0,
	)
}

pub(crate) async fn check(
	net: Arc<Network>,
	turn_udp: Vec<(String, Box<crate::turn::Local>)>,
	doctor: &dyn Doctor,
	url: &Url,
) -> Result<(Vec<String>, String, bool)> {
	// Закрываем отдельный диагностический SSH-пул и при отмене задания.
	let cleanup = net.shutdown.stop.clone().drop_guard();
	let checks = stream::iter(turn_udp)
		.map(|(name, local)| async move { (name, local.check().await) })
		.buffered(8)
		.collect::<Vec<_>>();
	let (report, turns) = tokio::join!(doctor.run(&net, url), checks);
	drop(cleanup);
	let probes = report?;
	let (labels, routes) = net.describe_checks(&probes);
	drop(net);
	let mut lines = Vec::new();
	for (name, status) in &turns {
		lines.push(match status {
			Ok(()) => tr!(
				"✅ {name} · Приёмник TURN доступен",
				"✅ {name} · TURN receiver reachable",
				"✅ {name} · TURN 接收端可访问"
			),
			Err(error) => format!("❌ {name} · TURN · {}", failure(error)),
		});
	}
	for (i, probe) in probes.iter().enumerate() {
		let mark = if probe.passed() { "✅" } else { "❌" };
		lines.push(format!(
			"{mark} {} {} · {}",
			labels.get(i).map_or("?", String::as_str),
			probe.kind,
			result(probe)
		));
	}
	let mut blocked = false;
	for (name, via) in routes {
		blocked |= via.is_none();
		lines.push(format!(
			"{name} → {}",
			via.as_deref().unwrap_or(t(
				"❌ нет рабочего выхода",
				"❌ no working upstream",
				"❌ 没有可用出口"
			))
		));
	}
	let (message, allowed) = if blocked && probes.iter().any(Probe::passed) {
		(
			t(
				"У одного или нескольких входов нет доступного выхода. Изменения заблокированы.",
				"One or more listeners have no working upstream. Changes are blocked.",
				"一个或多个监听器没有可用出口。已阻止更改。",
			)
			.to_owned(),
			false,
		)
	} else {
		summary(&probes, &turns)
	};
	Ok((lines, message, allowed))
}

impl Bot {
	pub(super) fn trial_buttons(&self, page: Page) -> Page {
		match self.control.as_ref().and_then(|c| c.trial()) {
			Some(trial) => page
				.row([(
					t("Оставить конфигурацию", "Keep configuration", "保留配置"),
					&format!("config-keep-{}", trial.id),
				)])
				.row([(
					t("Откатить сейчас", "Roll back now", "立即回滚"),
					&format!("config-undo-{}", trial.id),
				)]),
			None => page,
		}
	}
	fn changes(&self, text: &str) -> Page {
		self.trial_buttons(Page::new(text)).back("config")
	}
	pub(super) async fn timer_notifications(&self) {
		let mut events = self.control.as_ref().unwrap().notifications();
		loop {
			match events.recv().await {
				Ok((id, status)) => {
					self.language(id)
						.scope(async {
							let _ = self
								.send(
									id,
									self.changes(&tr!(
										"Сработал таймер возврата.\n{status}",
										"Rollback timer expired.\n{status}",
										"回滚倒计时已结束。\n{status}"
									)),
								)
								.await;
						})
						.await
				}
				Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
				Err(_) => return,
			}
		}
	}
	pub(super) async fn switch(
		self: &Arc<Self>,
		panel: Panel,
		revision: Option<u64>,
		command: Command,
	) -> Result<()> {
		let id = panel.chat;
		let Some(control) = &self.control else {
			return Ok(());
		};
		let Ok(reply) = control.submit(revision, command) else {
			return self
				.reply(
					panel,
					Page::new(t(
						"Службы уже переключаются. Дождитесь завершения.",
						"Services are already switching. Wait for completion.",
						"服务正在切换。请等待切换完成。",
					))
					.back("config"),
				)
				.await;
		};
		let bot = self.clone();
		let _ = bot
			.reply(
				panel,
				Page::new(t(
					"Переключение служб запущено. Результат придёт отдельным сообщением.",
					"Service switch started. Results will arrive in a separate message.",
					"已开始切换服务。结果将另行发送。",
				))
				.back("config"),
			)
			.await;
		tokio::spawn(Language::current().scope(async move {
			let result = reply.await;
			let text = result.map(|status| status.to_string()).unwrap_or_else(|_| {
				t(
					"Не удалось подтвердить переключение служб.",
					"Could not confirm the service switch.",
					"无法确认服务切换结果。",
				)
				.to_owned()
			});
			if bot.send(id, bot.changes(&text)).await.is_err() {
				tracing::warn!("could not send Telegram switch status");
			}
		}));
		Ok(())
	}
	pub(super) async fn apply_draft(
		self: &Arc<Self>,
		panel: Panel,
		dialog: &Dialog,
		timed: bool,
	) -> Result<()> {
		let id = panel.chat;
		let Some(document) = editor::draft(dialog).cloned() else {
			return self.reply(panel, editor::invalid(None)).await;
		};
		let trial = timed.then_some((id, self.rollback_timeout));
		self.switch(panel, dialog.context, Command::Apply { document, trial })
			.await
	}
	pub(super) async fn start_probe(
		self: &Arc<Self>,
		panel: Panel,
		dialog: &mut Dialog,
		apply: bool,
	) -> Result<()> {
		let id = panel.chat;
		dialog.probe = None;
		let Some(control) = &self.control else {
			return Ok(());
		};
		if apply && control.trial().is_some() {
			return self
				.reply(
					panel,
					self.changes(t(
						"Сначала завершите текущий пробный запуск.",
						"Finish the current trial first.",
						"请先结束当前试运行。",
					)),
				)
				.await;
		}
		let Some(doc) = editor::draft(dialog).cloned() else {
			return self.reply(panel, self.config_menu(dialog)).await;
		};
		let mut progress = Page::new(tr!(
			"Doctor проверяет выходы через {} и соединения turnUdp с приёмниками. Если в черновике есть приглашение, проверка может обратиться к площадке встречи. Текущие службы продолжают работать.",
			"Doctor is checking upstreams via {} and turnUdp connections to receivers. If the draft includes a meeting invitation, the check may contact the meeting provider. Current services keep running.",
			"Doctor 正在通过 {} 检查出口，并检查 turnUdp 与接收端的连接。如果草稿包含会议邀请，检查可能会访问会议平台。当前服务会继续运行。",
			self.doctor_url.host_str().unwrap_or_default()
		));
		progress = progress
			.row([(t("Отмена", "Cancel", "取消"), "config")])
			.back("draft-open");
		self.reply(panel, progress).await?;
		let approval = Arc::new(OnceLock::new());
		let control = control.clone();
		let complete = approval.clone();
		let version = dialog.context;
		let bot = self.clone();
		let task = tokio::spawn(Language::current().scope(async move {
			let diagnostic = tokio::task::spawn_blocking(move || control.diagnostic(doc))
				.await
				.map_err(anyhow::Error::from)
				.and_then(|r| r);
			let DraftDiagnostic {
				info,
				net,
				turn_udp,
			} = match diagnostic {
				Ok(value) => value,
				Err(error) => {
					let _ = bot.send(id, editor::invalid(Some(&error))).await;
					return;
				}
			};
			let (lines, message, allowed) =
				match check(net, turn_udp, bot.probe.as_ref(), &bot.doctor_url).await {
					Ok(v) => v,
					Err(error) => {
						let text = meeting_error(&error)
							.unwrap_or(t(
								"Doctor не смог завершить проверку. Службы не изменены.",
								"Doctor could not finish the check. Services are unchanged.",
								"Doctor 无法完成检查。服务未更改。"
							));
						let _ = bot.send(id, bot.changes(text)).await;
						return;
					}
				};
			for chunk in lines.chunks(8) {
				if bot.send(id, Page::new(chunk.join("\n"))).await.is_err() {
					return;
				}
			}
			if bot
				.control
				.as_ref()
				.and_then(|c| c.current())
				.map(|v| v.generation)
				!= version
			{
				let _ = bot.send(id, bot.changes(&Outcome::Stale.to_string())).await;
				return;
			}
			let mut page = Page::new(message);
			if apply && allowed {
				let Ok(nonce) = nonce() else { return };
				let key = format!("ok-{nonce}");
				let timed = version.map(|_| format!("{key}-t"));
				let notice = info.notice();
				page.text.push_str(&tr!(
					"\n\nПрименить черновик? Изменённые порты перезапустятся. Соединения на неизменённых маршрутах сохранятся. Администраторы смогут скачать применённые настройки со всеми секретами. Бот сохранит стартовый транспорт и права.{notice}\n\n{}",
					"\n\nApply the draft? Modified ports will restart. Connections on unchanged routes stay open. Administrators will be able to download the applied configuration with all secrets. The bot keeps its startup transport and permissions.{notice}\n\n{}",
					"\n\n应用草稿？已修改的端口将重启，未修改路由上的连接将保留。管理员可以下载包含所有敏感信息的生效配置。机器人将保留启动时的传输方式和权限。{notice}\n\n{}",
					info.summary()
				));
				page = page.row([(t("До перезапуска", "Until restart", "保留至重启"), &key)]);
				if let Some(timed) = &timed {
					page.rows.push(vec![(
						tr!("С откатом через {} с", "Roll back after {} s", "{} 秒后回滚", bot.rollback_timeout.as_secs()),
						timed.clone(),
					)]);
				}
				page = page.row([(t("Отмена", "Cancel", "取消"), "config")]);
				let _ = complete.set(Approval {
					key,
					timed,
					at: Instant::now(),
				});
			} else {
				if allowed {
					page = page.row([(t("Применить", "Apply", "应用"), "draft-apply")]);
				}
				page = page.row([(t("Настройки", "Settings", "设置"), "config")]);
			}
			if bot.send(id, page.back("draft-open")).await.is_err() {
				tracing::warn!("could not send Telegram doctor result");
			}
		}));
		dialog.probe = Some(Job {
			approval,
			_task: AbortOnDropHandle::new(task),
		});
		Ok(())
	}
}
