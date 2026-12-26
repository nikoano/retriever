use super::*;
use crate::{
	net::doctor::Probe,
	runtime::{Command, Outcome},
};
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

fn result(probe: &Probe) -> String {
	match &probe.response {
		Ok(status) => format!("HTTP {}", status.as_u16()),
		Err(e) if e.is::<tokio::time::error::Elapsed>() => "таймаут".into(),
		Err(e) if e.is::<tokio_rustls::rustls::Error>() => "ошибка TLS".into(),
		Err(_) => "сбой подключения, DNS или TLS".into(),
	}
}

fn summary(probes: &[Probe]) -> (String, bool) {
	if probes.is_empty() {
		return (
			"Выходов нет. Сетевая проверка не требуется.".to_owned(),
			true,
		);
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
		self.trial_buttons(Page::new(text))
			.row([("Конфигурации", "config")])
			.home()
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
		id: i64,
		revision: Option<Instant>,
		command: Command,
	) -> Result<()> {
		let Some(control) = &self.control else {
			return Ok(());
		};
		let Ok(mut reply) = control.submit(revision, command) else {
			return self
				.send(
					id,
					Page::new("Службы уже переключаются. Дождитесь завершения.").home(),
				)
				.await;
		};
		let bot = self.clone();
		tokio::spawn(async move {
			let progress = async {
				sleep(Duration::from_secs(1)).await;
				let _ = bot
					.send(
						id,
						Page::new(
							"Переключение служб продолжается. Результат придёт отдельным сообщением.",
						)
						.home(),
					)
					.await;
			};
			let result = tokio::select! {
				biased;
				done=&mut reply=>done,
				_=progress=>reply.await,
			};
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
		id: i64,
		dialog: &Dialog,
		timed: bool,
	) -> Result<()> {
		let Some(document) = editor::draft(dialog).cloned() else {
			return self.send(id, editor::invalid()).await;
		};
		let trial = timed.then_some((id, self.rollback_timeout));
		self.switch(id, dialog.context, Command::Apply { document, trial })
			.await
	}
	pub(super) async fn start_probe(
		self: &Arc<Self>,
		id: i64,
		dialog: &mut Dialog,
		apply: bool,
	) -> Result<()> {
		dialog.probe = None;
		let Some(control) = &self.control else {
			return Ok(());
		};
		if apply && control.trial().is_some() {
			return self
				.send(
					id,
					self.changes("Сначала завершите текущий пробный запуск."),
				)
				.await;
		}
		let Some(doc) = editor::draft(dialog).cloned() else {
			return self.send(id, self.config_menu(dialog)).await;
		};
		let site = doc
			.get("http")
			.and_then(|v| v.get("site"))
			.filter(|v| !v.is_null());
		let notice = match site {
			Some(site) if site.get("directory").is_some_and(|v| !v.is_null()) => {
				"\nСайт будет доступен публично. Проверьте каталог."
			}
			Some(_) => "\nВстроенный сайт будет доступен публично.",
			None => "",
		};
		let mut progress = Page::new(format!(
			"Doctor проверяет черновик и каждый выход через {}. Текущие службы продолжают работать.",
			self.doctor_url.host_str().unwrap_or_default()
		));
		progress = progress.row([("Отмена", "config")]);
		self.send(id, progress).await?;
		let approval = Arc::new(OnceLock::new());
		let control = control.clone();
		let complete = approval.clone();
		let version = dialog.context;
		let bot = self.clone();
		let task = tokio::spawn(async move {
			let Ok(Ok((info, net))) =
				tokio::task::spawn_blocking(move || control.diagnostic(doc)).await
			else {
				let _ = bot.send(id, editor::invalid()).await;
				return;
			};
			// Закрываем отдельный диагностический SSH-пул и при отмене задания.
			let cleanup = net.shutdown.stop.clone().drop_guard();
			let report = bot.probe.run(&net, &bot.doctor_url).await;
			drop(cleanup);
			drop(net);
			let Ok(probes) = report else {
				let _ = bot
					.send(
						id,
						bot.changes("Doctor не смог завершить проверку. Службы не изменены."),
					)
					.await;
				return;
			};
			let mut lines = Vec::new();
			for (i, probe) in probes.iter().enumerate() {
				let mark = if probe.passed() { "✅" } else { "❌" };
				lines.push(format!(
					"{mark} №{} {} · {}",
					i + 1,
					probe.kind,
					result(probe)
				));
			}
			for chunk in lines.chunks(16) {
				if bot.send(id, Page::new(chunk.join("\n"))).await.is_err() {
					return;
				}
			}
			if bot
				.control
				.as_ref()
				.and_then(|c| c.current())
				.map(|v| v.started)
				!= version
			{
				let _ = bot.send(id, bot.changes(outcome(Outcome::Stale))).await;
				return;
			}
			let (message, allowed) = summary(&probes);
			let mut page = Page::new(message);
			if apply && allowed {
				let Ok(nonce) = nonce() else { return };
				let key = format!("ok-{nonce}");
				let timed = version.map(|_| format!("{key}-t"));
				page.text.push_str(&format!("\n\nПрименить черновик? Активные соединения закроются, счётчики служб обнулятся. Администраторы смогут скачать применённые настройки со всеми секретами. Бот сохранит стартовый транспорт и права.{notice}\n\n{}",info.summary));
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
				page = page.row([("Изменить", "draft-open"), ("Конфигурации", "config")]);
			}
			if bot.send(id, page).await.is_err() {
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
