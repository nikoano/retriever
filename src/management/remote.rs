use super::*;
use crate::{
	engine,
	runtime::{Command, Control, Outcome, View},
};
use anyhow::Context;
use axum::body::{Body, to_bytes};
use hyper::{StatusCode, header};
use noyalib::Value;
use std::{collections::VecDeque, sync::Arc};
use tokio::time::{Instant, timeout};

// Полная исходная запись остаётся только на этой машине. Включение порта
// восстанавливает его из локального документа, адрес из сети не принимается.
pub(crate) struct Overlay {
	original: Arc<Value>,
	listeners: Vec<String>,
	disabled: Vec<String>,
	profile: bool,
}

fn capabilities(view: &View, agent: &Agent) -> Capabilities {
	let mut role = agent.role;
	let trial = view
		.trial
		.as_ref()
		.filter(|t| t.admin == 0)
		.map(|t| RemoteTrial {
			id: t.id,
			remaining_secs: t.until.saturating_duration_since(Instant::now()).as_secs(),
		});
	// У локальной пробы есть свой владелец, по сети её нельзя подтвердить или подменить.
	if (view.temporary && view.overlay.is_none()) || (view.trial.is_some() && trial.is_none()) {
		role = role.min(Role::Diagnostics);
	}
	let mut caps = Capabilities {
		role,
		revision: view.generation,
		temporary: view.overlay.is_some(),
		trial,
		..Default::default()
	};
	if role >= Role::Control {
		let (names, disabled) = view
			.overlay
			.as_ref()
			.map_or((agent.listeners.as_slice(), &[][..]), |o| {
				(o.listeners.as_slice(), o.disabled.as_slice())
			});
		caps.listeners = names
			.iter()
			.filter(|name| !agent.protected.contains(*name))
			.take(MAX_ENTRIES)
			.map(|name| Switch {
				name: name.clone(),
				enabled: !disabled.contains(name),
			})
			.collect();
		caps.ssh = view
			.net
			.upstream_stats()
			.enumerate()
			.filter(|(_, (_, _, pool))| pool.is_some())
			.take(MAX_ENTRIES)
			.map(|(i, _)| view.net.upstream_name(i).to_owned())
			.collect();
	}
	if role == Role::Admin {
		caps.profiles = agent.profiles.keys().cloned().collect();
	}
	caps
}

fn toggle(view: &View, agent: &Agent, name: &str, enabled: bool) -> Result<Command> {
	let mut overlay = if let Some(previous) = &view.overlay {
		Overlay {
			original: previous.original.clone(),
			listeners: previous.listeners.clone(),
			disabled: previous.disabled.clone(),
			profile: previous.profile,
		}
	} else {
		Overlay {
			original: view.document.clone(),
			listeners: agent.listeners.clone(),
			disabled: vec![],
			profile: false,
		}
	};
	if enabled {
		overlay.disabled.retain(|n| n != name);
	} else {
		overlay.disabled.push(name.into());
	}
	let document = engine::filter_listeners((*overlay.original).clone(), &overlay.disabled, true)?
		.context("no configuration")?;
	let changed = overlay.profile || !overlay.disabled.is_empty();
	Ok(Command::Remote {
		document: Arc::new(document),
		overlay: changed.then(|| Arc::new(overlay)),
		rollback: None,
	})
}

async fn profile(view: &View, agent: &Agent, name: &str) -> Result<Command> {
	let mut document = agent.profiles.get(name).context("unknown profile")?.clone();
	let root = document.as_mapping_mut().context("invalid profile")?;
	for key in ["management", "telegram"] {
		ensure!(!root.contains_key(key), "protected section");
		if let Some(value) = view.document.get(key) {
			root.insert(key, value.clone());
		}
	}
	let document = Arc::new(document);
	let candidate = document.clone();
	let (net, probe) = tokio::task::spawn_blocking(move || {
		let mut cfg = config::parse(&candidate)?;
		crate::runtime::disable_forwards(&mut cfg);
		let net = crate::prepare(&mut cfg)?;
		let probe = cfg
			.management
			.agent
			.take()
			.context("missing agent")?
			.prepare(&cfg, &net)?;
		Ok::<_, anyhow::Error>((net, probe))
	})
	.await??;
	// До замены проверяем доверенный адрес Hub по маршруту пробного профиля.
	// HEAD только проверяет вход, не забирая следующее задание.
	let reachable = timeout(Duration::from_secs(30), probe.check_hub()).await;
	net.retire(None, true);
	reachable??;
	let overlay = Overlay {
		original: document.clone(),
		listeners: probe.listeners,
		disabled: vec![],
		profile: true,
	};
	Ok(Command::Remote {
		document,
		overlay: Some(Arc::new(overlay)),
		rollback: Some(agent.rollback_timeout),
	})
}

fn outcome(action: &Operation, status: Outcome) -> (bool, String) {
	if matches!(action, Operation::Keep { .. })
		&& matches!(status, Outcome::RolledBack | Outcome::StartupRestored(_))
	{
		return (
			false,
			"Срок подтверждения прошёл. Восстановлены предыдущие настройки.".into(),
		);
	}
	let (ok, message) = match status {
		Outcome::Applied => (true, "Настройки применены в памяти."),
		Outcome::Kept => (
			true,
			"Проба подтверждена до перезапуска или возврата к исходным настройкам.",
		),
		Outcome::RolledBack => (true, "Восстановлена предыдущая конфигурация."),
		Outcome::StartupRestored(..) => (true, "Восстановлена стартовая конфигурация."),
		Outcome::Restored(..) => (
			false,
			"Запуск не удался. Предыдущие настройки восстановлены.",
		),
		Outcome::RetryFailed(..) => (false, "Не удалось вернуть предыдущие настройки."),
		Outcome::Stopped(..) => (false, "Не удалось запустить службы."),
		Outcome::Stale => (false, "Настройки изменились. Обновите карточку клиента."),
		Outcome::Invalid(..) => (false, "Клиент отклонил конфигурацию."),
	};
	(ok, message.into())
}

async fn execute(control: &Control, job: &Job) -> Result<(bool, String)> {
	let view = control.current().context("stopped")?;
	let agent = view.agent.as_ref().context("monitor")?;
	ensure!(
		job.valid()
			&& job.boot_id == agent.boot_id
			&& job.revision == view.generation
			&& capabilities(&view, agent).allows(&job.operation),
		"stale or forbidden"
	);
	let command = match &job.operation {
		Operation::Doctor => return Ok((true, diagnostics::doctor(&view.net).await?)),
		Operation::Route { domain } => {
			return Ok((
				true,
				diagnostics::route(
					&view.net,
					view.rules.as_deref(),
					domain,
					agent.domain.as_deref(),
				)
				.await?,
			));
		}
		Operation::Reconnect { upstream } => {
			let index = view
				.net
				.upstream_stats()
				.enumerate()
				.position(|(i, _)| view.net.upstream_name(i) == upstream)
				.context("missing upstream")?;
			view.net.reconnect_ssh(index)?;
			return Ok((true, "Запрошено переподключение SSH.".into()));
		}
		Operation::Listener { name, enabled } => toggle(&view, agent, name, *enabled)?,
		Operation::Apply { profile: name } => profile(&view, agent, name).await?,
		Operation::Keep { trial } => Command::Keep(*trial),
		Operation::Undo { trial } => Command::Undo(*trial),
		Operation::Restore => Command::Restore,
	};
	let result = control.submit(Some(job.revision), command)?.await?;
	Ok(outcome(&job.operation, result))
}

async fn exchange(agent: &Agent, poll: &ControlPoll) -> Result<Option<Job>> {
	let body = serde_json::to_vec(poll)?;
	ensure!(
		poll.valid() && body.len() <= MAX_BODY,
		"invalid control poll"
	);
	let Some(response) = agent.poll(body).await? else {
		return Err(anyhow::anyhow!("sleeping"));
	};
	match response.status() {
		StatusCode::NO_CONTENT => Ok(None),
		StatusCode::OK if poll.receipt.is_none() => {
			ensure!(
				response
					.headers()
					.get(header::CONTENT_TYPE)
					.and_then(|v| v.to_str().ok())
					.and_then(|s| s.split(';').next())
					== Some("application/json"),
				"expected JSON"
			);
			let data = to_bytes(Body::new(response.into_body()), 8192).await?;
			let job: Job = serde_json::from_slice(&data)?;
			ensure!(
				job.valid()
					&& job.boot_id == poll.boot_id
					&& job.revision == poll.capabilities.revision
					&& poll.capabilities.allows(&job.operation),
				"invalid job"
			);
			Ok(Some(job))
		}
		StatusCode::CONFLICT => {
			agent.refresh.notify_one();
			anyhow::bail!("report expired")
		}
		_ => anyhow::bail!("poll rejected"),
	}
}

// Запросы инициирует только клиент. Ожидание Hub и сетевые проверки живут
// вне цикла Supervisor, поэтому локальный таймер отката от них не зависит.
pub(crate) async fn supervise(control: Control) {
	let mut changes = control.changes();
	let mut receipt: Option<(Arc<Agent>, Receipt, Instant)> = None;
	let mut recent = VecDeque::new();
	let mut next = Instant::now();
	loop {
		let current = changes.borrow_and_update().clone();
		let Some((view, agent)) = current.as_ref().and_then(|v| {
			v.agent
				.as_ref()
				.filter(|a| a.role != Role::Monitor)
				.map(|a| (v, a))
		}) else {
			receipt = None;
			if changes.changed().await.is_err() {
				break;
			}
			next = Instant::now();
			continue;
		};
		if receipt.as_ref().is_some_and(|(previous, _, at)| {
			!agent.same_hub(previous) || at.elapsed() > Duration::from_secs(180)
		}) {
			receipt = None;
		}
		let mut ready = agent.ready.subscribe();
		let wait = async {
			let _ = ready.wait_for(|registered| *registered).await;
			tokio::time::sleep_until(next).await;
		};
		tokio::select! {
			biased;
			r=changes.changed()=>{if r.is_err(){break;}next=Instant::now();continue;}
			_=wait=>(),
		}
		let caps = capabilities(view, agent);
		let poll = ControlPoll {
			boot_id: agent.boot_id.clone(),
			capabilities: caps,
			receipt: receipt.as_ref().map(|(_, result, _)| result.clone()),
		};
		let result = tokio::select! {
			biased;
			r=changes.changed()=>{if r.is_err(){break;}next=Instant::now();continue;}
			r=timeout(Duration::from_secs(12),exchange(agent,&poll))=>r,
		};
		next = Instant::now() + agent.poll_interval;
		let Ok(Ok(response)) = result else {
			continue;
		};
		receipt = None;
		let Some(job) = response else {
			continue;
		};
		if recent.contains(&job.id) {
			continue;
		}
		if recent.len() >= 64 {
			recent.pop_front();
		}
		recent.push_back(job.id.clone());
		let (ok, message) = execute(&control, &job)
			.await
			.unwrap_or_else(|_| (false, "Проверка или операция отклонена на клиенте.".into()));
		receipt = Some((
			agent.clone(),
			Receipt {
				id: job.id,
				boot_id: job.boot_id,
				ok,
				message,
			},
			Instant::now(),
		));
		next = Instant::now();
	}
}

#[test]
fn late_keep_is_not_a_successful_confirmation() {
	for status in [
		Outcome::RolledBack,
		Outcome::StartupRestored(crate::runtime::Failure::Config),
	] {
		assert!(!outcome(&Operation::Keep { trial: 1 }, status).0);
		assert!(outcome(&Operation::Undo { trial: 1 }, status).0);
	}
}
