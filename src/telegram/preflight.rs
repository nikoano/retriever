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
pub(super) trait Doctor: Send + Sync {
	async fn run(&self, net: &Network, url: &Url) -> Result<Vec<Probe>>;
}
pub(super) struct Https;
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
		Error::Unavailable => "В этой сборке нет адаптера выбранной площадки встреч.",
		Error::TemporarilyUnavailable => "Сервис встреч временно недоступен. Повторите позже.",
		Error::ConfirmationRequired => "Подтвердите вход во встречу на стороне площадки.",
		Error::Denied => "Площадка не разрешила подключение к приёмнику.",
		Error::Ended => "Встреча завершена.",
		Error::Expired => "Срок действия приглашения или доступа истёк.",
		Error::InvalidSession => "Площадка вернула некорректные данные сеанса.",
	})
}

fn failure(error: &anyhow::Error) -> &'static str {
	if error.is::<tokio::time::error::Elapsed>() {
		"таймаут"
	} else if error.is::<tokio_rustls::rustls::Error>() {
		"ошибка TLS"
	} else {
		meeting_error(error).unwrap_or("сбой подключения, DNS или TLS")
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
			"Проверка одного или нескольких входов turnUdp не прошла. Изменения заблокированы."
				.to_owned(),
			false,
		);
	}
	if probes.is_empty() {
		let text = if turns.is_empty() {
			"Выходов нет. Сетевая проверка не требуется."
		} else {
			"Все входы turnUdp прошли проверку."
		};
		return (text.to_owned(), true);
	}
	let good = probes.iter().filter(|p| p.passed()).count();
	let text = if good == 0 {
		"Нет доступных выходов. Изменения заблокированы."
	} else if good < probes.len() {
		"Часть выходов недоступна. Проверьте порядок резервирования."
	} else {
		"Все выходы прошли проверку."
	};
	(
		format!("{text}\nУспешно · {good} из {}", probes.len()),
		good > 0,
	)
}

fn outcome(status: Outcome) -> &'static str {
	match status {
		Outcome::Invalid => "Проверка не прошла. Настройки не изменены.",
		Outcome::Applied => "Службы запущены с выбранными настройками.",
		Outcome::Stale => "Состояние уже изменилось. Откройте настройки заново.",
		Outcome::Kept => {
			"Таймер отменён. Временная конфигурация сохранится до перезапуска процесса или ручного возврата."
		}
		Outcome::RolledBack => "Предыдущая рабочая конфигурация восстановлена.",
		Outcome::StartupRestored => {
			"Предыдущая конфигурация не запустилась. Восстановлены стартовые настройки."
		}
		Outcome::RetryFailed => {
			"Не удалось вернуть предыдущую конфигурацию. Проверьте активные службы. Таймер больше не действует."
		}
		Outcome::Restored => {
			"Запуск не удался. Проверьте порты, каталоги и источники. Предыдущие настройки восстановлены."
		}
		Outcome::Stopped => {
			"Службы остановлены. Исправьте черновик или верните стартовые настройки."
		}
	}
}

impl Bot {
	pub(super) fn trial_buttons(&self, page: Page) -> Page {
		match self.control.as_ref().and_then(|c| c.trial()) {
			Some(trial) => page
				.row([(
					"Оставить конфигурацию",
					&format!("config-keep-{}", trial.id),
				)])
				.row([("Откатить сейчас", &format!("config-undo-{}", trial.id))]),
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
					let _ = self
						.send(
							id,
							self.changes(&format!(
								"Сработал таймер возврата.\n{}",
								outcome(status)
							)),
						)
						.await;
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
					Page::new("Службы уже переключаются. Дождитесь завершения.").back("config"),
				)
				.await;
		};
		let bot = self.clone();
		let _ = bot
			.reply(
				panel,
				Page::new("Переключение служб запущено. Результат придёт отдельным сообщением.")
					.back("config"),
			)
			.await;
		tokio::spawn(async move {
			let result = reply.await;
			let text = result
				.map(outcome)
				.unwrap_or("Не удалось подтвердить переключение служб.");
			if bot.send(id, bot.changes(text)).await.is_err() {
				tracing::warn!("could not send Telegram switch status");
			}
		});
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
					self.changes("Сначала завершите текущий пробный запуск."),
				)
				.await;
		}
		let Some(doc) = editor::draft(dialog).cloned() else {
			return self.reply(panel, self.config_menu(dialog)).await;
		};
		let mut progress = Page::new(format!(
			"Doctor проверяет выходы через {} и соединения turnUdp с приёмниками. Если в черновике есть приглашение, проверка может обратиться к площадке встречи. Текущие службы продолжают работать.",
			self.doctor_url.host_str().unwrap_or_default()
		));
		progress = progress.row([("Отмена", "config")]).back("draft-open");
		self.reply(panel, progress).await?;
		let approval = Arc::new(OnceLock::new());
		let control = control.clone();
		let complete = approval.clone();
		let version = dialog.context;
		let bot = self.clone();
		let task = tokio::spawn(async move {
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
			// Закрываем отдельный диагностический SSH-пул и при отмене задания.
			let cleanup = net.shutdown.stop.clone().drop_guard();
			let checks = stream::iter(turn_udp)
				.map(|(name, local)| async move { (name, local.check().await) })
				.buffered(8)
				.collect::<Vec<_>>();
			let (report, turns) = tokio::join!(bot.probe.run(&net, &bot.doctor_url), checks);
			drop(cleanup);
			let probes = match report {
				Ok(probes) => probes,
				Err(error) => {
					let text = meeting_error(&error)
						.unwrap_or("Doctor не смог завершить проверку. Службы не изменены.");
					let _ = bot.send(id, bot.changes(text)).await;
					return;
				}
			};
			let (labels, routes) = net.describe_checks(&probes);
			drop(net);
			let mut lines = Vec::new();
			for (name, status) in &turns {
				lines.push(match status {
					Ok(()) => format!("✅ {name} · Приёмник TURN доступен"),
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
					via.as_deref().unwrap_or("❌ нет рабочего выхода")
				));
			}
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
				let _ = bot.send(id, bot.changes(outcome(Outcome::Stale))).await;
				return;
			}
			let (message, allowed) = if blocked && probes.iter().any(Probe::passed) {
				("У одного или нескольких входов нет доступного выхода. Изменения заблокированы.".to_owned(),false)
			} else {
				summary(&probes, &turns)
			};
			let mut page = Page::new(message);
			if apply && allowed {
				let Ok(nonce) = nonce() else { return };
				let key = format!("ok-{nonce}");
				let timed = version.map(|_| format!("{key}-t"));
				let notice = &info.notice;
				page.text.push_str(&format!("\n\nПрименить черновик? Изменённые порты перезапустятся. Соединения на неизменённых маршрутах сохранятся. Администраторы смогут скачать применённые настройки со всеми секретами. Бот сохранит стартовый транспорт и права.{notice}\n\n{}",info.summary));
				page = page.row([("До перезапуска", &key)]);
				if let Some(timed) = &timed {
					page.rows.push(vec![(
						format!("С откатом через {} с", bot.rollback_timeout.as_secs()),
						timed.clone(),
					)]);
				}
				page = page.row([("Отмена", "config")]);
				let _ = complete.set(Approval {
					key,
					timed,
					at: Instant::now(),
				});
			} else {
				if allowed {
					page = page.row([("Применить", "draft-apply")]);
				}
				page = page.row([("Настройки", "config")]);
			}
			if bot.send(id, page.back("draft-open")).await.is_err() {
				tracing::warn!("could not send Telegram doctor result");
			}
		});
		dialog.probe = Some(Job {
			approval,
			_task: AbortOnDropHandle::new(task),
		});
		Ok(())
	}
}
