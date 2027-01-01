use super::{Action, Bot, Dialog, Page, nonce};
use crate::management::{Capabilities, Hub, Operation, Phase, RemoteState, Role, valid_domain};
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
			Operation::Apply { .. } => {
				"Перед пробой клиент проверит профиль. Чтобы отменить автооткат, выберите «Оставить пробный профиль» после запуска."
			}
			Operation::Keep { .. } => {
				"Таймер возврата будет отменён. Изменения останутся в памяти до перезапуска или ручного возврата."
			}
			_ => "Активные соединения могут прерваться.",
		};
		format!(
			"Клиент «{}»\n{}?\n{warning}",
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
			Ok(id) => format!(
				"{label}\n\nЗадание {} в очереди. Клиент получит его при следующем опросе Hub. Нажмите «Обновить», чтобы увидеть результат.",
				short(&id)
			),
			Err(_) => String::from(
				"Задание не принято. Проверьте состояние клиента, его права и наличие других заданий.",
			),
		};
		Page::new(format!("Клиент «{}»\n{result}", self.name))
			.row([
				("Обновить", &self.refresh()),
				("Сводка клиента", &self.card()),
			])
			.back(&self.refresh())
	}
}

pub(crate) fn description(operation: &Operation) -> String {
	match operation {
		Operation::Doctor => "Проверить выходы · Doctor".into(),
		Operation::Route { domain } => format!("Проверить маршрут до {domain}"),
		Operation::Reconnect { upstream } => format!("Переподключить SSH-выход «{upstream}»"),
		Operation::Listener { name, enabled } => format!(
			"{} вход «{name}»",
			if *enabled {
				"Включить"
			} else {
				"Выключить"
			}
		),
		Operation::Apply { profile } => format!("Запустить пробный профиль «{profile}»"),
		Operation::Keep { .. } => "Оставить пробный профиль".into(),
		Operation::Undo { .. } => "Откатить пробный профиль".into(),
		Operation::Restore => "Вернуть стартовую конфигурацию".into(),
	}
}

fn short(id: &str) -> String {
	id.chars().take(8).collect()
}

fn stale() -> Page {
	Page::new("Запрос устарел или клиент недоступен. Выберите его заново.").back("instances")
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
				"← Предыдущие",
				Choice::Open(section, start.saturating_sub(PER_PAGE)),
			);
		}
		if start + PER_PAGE < n {
			self.add(page, "Далее →", Choice::Open(section, start + PER_PAGE));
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
	let mut page = Page::new(format!("Клиент «{}» · {}", target.name, caps.role.as_str()));
	let mut menu = Menu {
		key: format!("r-{}", nonce()?),
		at: Instant::now(),
		target,
		choices: Vec::new(),
	};
	if let Some(trial) = &caps.trial {
		page.text.push_str(&format!(
			"\nПробный профиль. До автоотката примерно {} с.",
			trial.remaining_secs
		));
	} else if caps.temporary {
		page.text.push_str("\nДействуют временные настройки.");
	}
	if matches!(section, Section::Main) {
		let mut busy = false;
		if let Some(job) = &state.latest {
			let phase = match job.phase {
				Phase::Queued => "в очереди",
				Phase::Sent => "передано клиенту",
				Phase::Succeeded => "выполнено",
				Phase::Failed => "ошибка",
				Phase::Expired => "время ожидания истекло",
			};
			busy = matches!(job.phase, Phase::Queued | Phase::Sent);
			page.text.push_str(&format!(
				"\n\nЗадание {} · {phase}\n{}",
				short(&job.id),
				description(&job.operation)
			));
			if let Some(message) = &job.message {
				let heading = if job.phase == Phase::Expired {
					"Причина"
				} else {
					"Ответ клиента"
				};
				page.text.push_str(&format!("\n\n{heading}\n{message}"));
			}
		}
		if !busy {
			menu.action(&mut page, caps, Operation::Doctor);
			if caps.role >= Role::Diagnostics {
				menu.add(&mut page, "Проверить маршрут", Choice::Domain);
			}
			if caps.trial.is_none() && caps.role >= Role::Control && !caps.ssh.is_empty() {
				menu.add(
					&mut page,
					"Переподключить SSH",
					Choice::Open(Section::Ssh, 0),
				);
			}
			if caps.trial.is_none() {
				if caps.role >= Role::Control && !caps.listeners.is_empty() {
					menu.add(
						&mut page,
						"Управление входами",
						Choice::Open(Section::Listeners, 0),
					);
				}
				if caps.role == Role::Admin && !caps.profiles.is_empty() {
					menu.add(
						&mut page,
						"Пробные профили",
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
			.row([("Обновить", &menu.target.refresh())])
			.back(&menu.target.card()),
		_ => page
			.row([("Сводка клиента", &menu.target.card())])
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
				let page = Page::new(format!(
					"Клиент «{}»\nОтправьте домен без пути и учётных данных. Проверка будет выполнена на этом клиенте.",
					target.name
				)).row([("Отмена",&target.refresh())]).back(&target.refresh());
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
			return Page::new(format!(
				"Клиент «{}»\nДомен не принят. Откройте проверку маршрута заново.",
				target.name
			))
			.back(&target.refresh());
		};
		target.submit(self, Operation::Route { domain })
	}
}
