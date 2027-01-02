use super::{Action, Bot, Dialog, Page, nonce};
use crate::management::{Capabilities, Hub, Operation, Phase, RemoteState, Role, valid_domain};
use crate::{language::t, tr};
use anyhow::Result;
use std::{
	sync::Arc,
	time::{Duration, Instant},
};

const PER_PAGE: usize = 6;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Target {
	generation: u64,
	index: usize,
	name: String,
	boot_id: String,
	revision: u64,
}

impl Target {
	fn card(&self) -> String {
		format!("i-{:x}-{:x}-m-0", self.generation, self.index)
	}

	pub(super) fn refresh(&self) -> String {
		format!("agent-{:x}-{:x}", self.generation, self.index)
	}

	fn current(&self, bot: &Bot) -> Option<(Arc<Hub>, RemoteState)> {
		let (generation, hub) = bot.hub()?;
		if generation != self.generation {
			return None;
		}
		let state = hub.remote(&self.name)?;
		if state.boot_id != self.boot_id || state.capabilities.revision != self.revision {
			return None;
		}
		Some((hub, state))
	}

	pub(super) fn confirm(&self, operation: &Operation) -> String {
		let warning = match operation {
			Operation::Apply { .. } => t(
				"Перед пробой клиент проверит профиль. Чтобы отменить автооткат, выберите «Оставить пробный профиль» после запуска.",
				"The client will check the profile before the trial. Select “Keep trial profile” after startup to cancel automatic rollback.",
				"客户端将在试运行前检查配置。启动后选择“保留试运行配置”可取消自动回滚。",
			),
			Operation::Keep { .. } => t(
				"Таймер возврата будет отменён. Изменения останутся в памяти до перезапуска или ручного возврата.",
				"The rollback timer will be canceled. Changes stay in memory until a restart or manual rollback.",
				"回滚计时器将取消。更改将保留在内存中，直到重启或手动回滚。",
			),
			_ => t(
				"Активные соединения могут прерваться.",
				"Active connections may be interrupted.",
				"当前连接可能中断。",
			),
		};
		tr!(
			"Клиент «{}»\n{}?\n{warning}",
			"Client “{}”\n{}?\n{warning}",
			"客户端“{}”\n{}？\n{warning}",
			self.name,
			description(operation)
		)
	}

	pub(super) fn submit(&self, bot: &Bot, operation: Operation) -> Page {
		let Some((hub, _)) = self.current(bot) else {
			return stale();
		};
		let label = description(&operation);
		let result = match hub.enqueue(&self.name, &self.boot_id, self.revision, operation) {
			Ok(id) => tr!(
				"{label}\n\nЗадание {} в очереди. Клиент получит его при следующем опросе Hub. Нажмите «Обновить», чтобы увидеть результат.",
				"{label}\n\nJob {} queued. The client will receive it when it next polls the Hub. Tap “Refresh” to see the result.",
				"{label}\n\n任务 {} 已排队。客户端将在下次轮询 Hub 时收到任务。点击“刷新”可查看结果。",
				short(&id)
			),
			Err(_) => String::from(t(
				"Задание не принято. Проверьте состояние клиента, его права и наличие других заданий.",
				"Job rejected. Check the client status, permissions and other pending jobs.",
				"任务未被接受。请检查客户端状态、权限及其他待处理任务。",
			)),
		};
		Page::new(tr!(
			"Клиент «{}»\n{result}",
			"Client “{}”\n{result}",
			"客户端“{}”\n{result}",
			self.name
		))
		.row([
			(t("Обновить", "Refresh", "刷新"), &self.refresh()),
			(
				t("Сводка клиента", "Client summary", "客户端概览"),
				&self.card(),
			),
		])
		.back(&self.refresh())
	}
}

pub(crate) fn description(operation: &Operation) -> String {
	match operation {
		Operation::Doctor => t(
			"Проверить выходы · Doctor",
			"Check upstreams · Doctor",
			"检查出口 · Doctor",
		)
		.into(),
		Operation::Route { domain } => tr!(
			"Проверить маршрут до {domain}",
			"Check route to {domain}",
			"检查到 {domain} 的路由"
		),
		Operation::Reconnect { upstream } => tr!(
			"Переподключить SSH-выход «{upstream}»",
			"Reconnect SSH upstream “{upstream}”",
			"重新连接 SSH 出口“{upstream}”"
		),
		Operation::Listener { name, enabled } => tr!(
			"{} вход «{name}»",
			"{} listener “{name}”",
			"{}监听器“{name}”",
			if *enabled {
				t("Включить", "Enable", "启用")
			} else {
				t("Выключить", "Disable", "禁用")
			}
		),
		Operation::Apply { profile } => tr!(
			"Запустить пробный профиль «{profile}»",
			"Start trial profile “{profile}”",
			"试运行配置“{profile}”"
		),
		Operation::Keep { .. } => t(
			"Оставить пробный профиль",
			"Keep trial profile",
			"保留试运行配置",
		)
		.into(),
		Operation::Undo { .. } => t(
			"Откатить пробный профиль",
			"Roll back trial profile",
			"回滚试运行配置",
		)
		.into(),
		Operation::Restore => t(
			"Вернуть стартовую конфигурацию",
			"Restore startup configuration",
			"恢复启动配置",
		)
		.into(),
	}
}

fn short(id: &str) -> String {
	id.chars().take(8).collect()
}

fn stale() -> Page {
	Page::new(t(
		"Запрос устарел или клиент недоступен. Выберите его заново.",
		"Request expired or client unavailable. Select the client again.",
		"请求已过期或客户端不可用。请重新选择客户端。",
	))
	.back("instances")
}

#[derive(Clone, Copy)]
enum Section {
	Main,
	Ssh,
	Listeners,
	Profiles,
}
enum Choice {
	Open(Section, usize),
	Domain,
	Run(Operation),
}

pub(super) struct Menu {
	key: String,
	target: Target,
	at: Instant,
	choices: Vec<Choice>,
}

impl Menu {
	fn add(&mut self, page: &mut Page, title: &str, choice: Choice) {
		let code = format!("{}-{:x}", self.key, self.choices.len());
		page.rows.push(vec![(title.into(), code)]);
		self.choices.push(choice);
	}

	fn action(&mut self, page: &mut Page, caps: &Capabilities, operation: Operation) {
		if caps.allows(&operation) {
			self.add(page, &description(&operation), Choice::Run(operation));
		}
	}

	fn options(&mut self, page: &mut Page, caps: &Capabilities, section: Section, start: usize) {
		let n = match section {
			Section::Ssh => caps.ssh.len(),
			Section::Listeners => caps.listeners.len(),
			Section::Profiles => caps.profiles.len(),
			Section::Main => return,
		};
		for i in start..n.min(start + PER_PAGE) {
			let op = match section {
				Section::Ssh => Operation::Reconnect {
					upstream: caps.ssh[i].clone(),
				},
				Section::Listeners => {
					let item = &caps.listeners[i];
					Operation::Listener {
						name: item.name.clone(),
						enabled: !item.enabled,
					}
				}
				Section::Profiles => Operation::Apply {
					profile: caps.profiles[i].clone(),
				},
				Section::Main => return,
			};
			self.action(page, caps, op);
		}
		if start > 0 {
			self.add(
				page,
				t("← Предыдущие", "← Previous", "← 上一页"),
				Choice::Open(section, start.saturating_sub(PER_PAGE)),
			);
		}
		if start + PER_PAGE < n {
			self.add(
				page,
				t("Далее →", "Next →", "下一页 →"),
				Choice::Open(section, start + PER_PAGE),
			);
		}
	}
}

// В callback не попадают имена клиента, профиля или выхода. Каждый набор кнопок
// принадлежит одному диалогу, одному запуску агента и одной ревизии служб.
pub(super) enum Interaction {
	Menu(Menu),
	Domain(Target, Instant),
}

fn controls(
	dialog: &mut Dialog,
	target: Target,
	state: &RemoteState,
	section: Section,
	start: usize,
) -> Result<Page> {
	let caps = &state.capabilities;
	let mut page = Page::new(tr!(
		"Клиент «{}» · {}",
		"Client “{}” · {}",
		"客户端“{}” · {}",
		target.name,
		caps.role.as_str()
	));
	let mut menu = Menu {
		key: format!("r-{}", nonce()?),
		at: Instant::now(),
		target,
		choices: Vec::new(),
	};
	if let Some(trial) = &caps.trial {
		page.text.push_str(&tr!(
			"\nПробный профиль. До автоотката примерно {} с.",
			"\nTrial profile. Automatic rollback in about {} s.",
			"\n配置试运行中。约 {} 秒后自动回滚。",
			trial.remaining_secs
		));
	} else if caps.temporary {
		page.text.push_str(t(
			"\nДействуют временные настройки.",
			"\nTemporary settings active.",
			"\n正在使用临时设置。",
		));
	}
	if matches!(section, Section::Main) {
		let mut busy = false;
		if let Some(job) = &state.latest {
			let phase = match job.phase {
				Phase::Queued => t("в очереди", "queued", "已排队"),
				Phase::Sent => t("передано клиенту", "sent to client", "已发送给客户端"),
				Phase::Succeeded => t("выполнено", "completed", "已完成"),
				Phase::Failed => t("ошибка", "error", "错误"),
				Phase::Expired => t("время ожидания истекло", "timed out", "已超时"),
			};
			busy = matches!(job.phase, Phase::Queued | Phase::Sent);
			page.text.push_str(&tr!(
				"\n\nЗадание {} · {phase}\n{}",
				"\n\nJob {} · {phase}\n{}",
				"\n\n任务 {} · {phase}\n{}",
				short(&job.id),
				description(&job.operation)
			));
			if let Some(message) = &job.message {
				let heading = if job.phase == Phase::Expired {
					t("Причина", "Reason", "原因")
				} else {
					t("Ответ клиента", "Client response", "客户端回复")
				};
				page.text.push_str(&format!("\n\n{heading}\n{message}"));
			}
		}
		if !busy {
			menu.action(&mut page, caps, Operation::Doctor);
			if caps.role >= Role::Diagnostics {
				menu.add(
					&mut page,
					t("Проверить маршрут", "Check route", "检查路由"),
					Choice::Domain,
				);
			}
			if caps.trial.is_none() && caps.role >= Role::Control && !caps.ssh.is_empty() {
				menu.add(
					&mut page,
					t("Переподключить SSH", "Reconnect SSH", "重新连接 SSH"),
					Choice::Open(Section::Ssh, 0),
				);
			}
			if caps.trial.is_none() {
				if caps.role >= Role::Control && !caps.listeners.is_empty() {
					menu.add(
						&mut page,
						t("Управление входами", "Manage listeners", "管理监听器"),
						Choice::Open(Section::Listeners, 0),
					);
				}
				if caps.role == Role::Admin && !caps.profiles.is_empty() {
					menu.add(
						&mut page,
						t("Пробные профили", "Trial profiles", "试运行配置"),
						Choice::Open(Section::Profiles, 0),
					);
				}
				menu.action(&mut page, caps, Operation::Restore);
			} else if let Some(trial) = &caps.trial {
				menu.action(&mut page, caps, Operation::Keep { trial: trial.id });
				menu.action(&mut page, caps, Operation::Undo { trial: trial.id });
			}
		}
	} else {
		menu.options(&mut page, caps, section, start);
	}
	page = match section {
		Section::Main => page
			.row([(t("Обновить", "Refresh", "刷新"), &menu.target.refresh())])
			.back(&menu.target.card()),
		_ => page
			.row([(
				t("Сводка клиента", "Client summary", "客户端概览"),
				&menu.target.card(),
			)])
			.back(&menu.target.refresh()),
	};
	dialog.remote = Some(Interaction::Menu(menu));
	Ok(page)
}

impl Bot {
	pub(super) fn remote_menu(&self, dialog: &mut Dialog, key: &str) -> Result<Page> {
		let Some((generation, hub)) = self.hub() else {
			return Ok(stale());
		};
		let Some((revision, index)) = key.split_once('-') else {
			return Ok(stale());
		};
		if u64::from_str_radix(revision, 16).ok() != Some(generation) {
			return Ok(stale());
		}
		let Ok(index) = usize::from_str_radix(index, 16) else {
			return Ok(stale());
		};
		let Some(instance) = hub.instances().into_iter().nth(index) else {
			return Ok(stale());
		};
		let Some(state) = hub.remote(&instance.name) else {
			return Ok(stale());
		};
		let target = Target {
			generation,
			index,
			name: instance.name,
			boot_id: state.boot_id.clone(),
			revision: state.capabilities.revision,
		};
		controls(dialog, target, &state, Section::Main, 0)
	}

	pub(super) fn remote_click(
		&self,
		dialog: &mut Dialog,
		interaction: Option<Interaction>,
		key: &str,
	) -> Result<Page> {
		let Some(Interaction::Menu(mut menu)) = interaction else {
			return Ok(stale());
		};
		let Some((id, i)) = key.rsplit_once('-') else {
			return Ok(stale());
		};
		let Ok(i) = usize::from_str_radix(i, 16) else {
			return Ok(stale());
		};
		if menu.key != id || menu.at.elapsed() >= Duration::from_secs(90) || i >= menu.choices.len()
		{
			return Ok(stale());
		}
		let target = menu.target;
		let Some((_, state)) = target.current(self) else {
			return Ok(stale());
		};
		match menu.choices.swap_remove(i) {
			Choice::Open(section, start) => controls(dialog, target, &state, section, start),
			Choice::Domain => {
				let page = Page::new(tr!(
					"Клиент «{}»\nОтправьте домен без пути и учётных данных. Проверка будет выполнена на этом клиенте.",
					"Client “{}”\nSend a domain without a path or credentials. The check will run on this client.",
					"客户端“{}”\n请发送不含路径和凭据的域名。检查将在此客户端上执行。",
					target.name
				)).row([(t("Отмена", "Cancel", "取消"),&target.refresh())]).back(&target.refresh());
				dialog.remote = Some(Interaction::Domain(target, Instant::now()));
				Ok(page)
			}
			Choice::Run(operation) if state.capabilities.allows(&operation) => {
				if matches!(operation, Operation::Doctor) {
					Ok(target.submit(self, operation))
				} else {
					dialog.confirm(Action::Remote { target, operation })
				}
			}
			_ => Ok(stale()),
		}
	}

	pub(super) fn remote_domain(&self, target: Target, at: Instant, text: &str) -> Page {
		if at.elapsed() >= Duration::from_secs(90) || target.current(self).is_none() {
			return stale();
		}
		let Some(domain) =
			crate::smart_dns::rules::normalize(text.trim()).filter(|domain| valid_domain(domain))
		else {
			return Page::new(tr!(
				"Клиент «{}»\nДомен не принят. Откройте проверку маршрута заново.",
				"Client “{}”\nDomain rejected. Reopen the route check.",
				"客户端“{}”\n域名无效。请重新打开路由检查。",
				target.name
			))
			.back(&target.refresh());
		};
		target.submit(self, Operation::Route { domain })
	}
}
