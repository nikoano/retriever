use super::{Ui, setup, stats};
use anyhow::{Result, bail};
use crossterm::event::KeyCode;
use retriever_core::{
	credentials,
	local::{Client, Reply, Request, State},
};
use std::{path::Path, time::Duration};
use zeroize::Zeroizing;

pub(super) fn generate(ui: &mut Ui) -> Result<()> {
	if ui.confirm(
		"Создать и показать UUID и ключи REALITY?",
		"Закрытый ключ будет виден в терминале. Настройки не изменятся.",
	)? {
		let text = Zeroizing::new(format!(
			"VLESS_UUID={}\n{}",
			credentials::uuid()?.as_str(),
			credentials::reality()?.as_str()
		));
		ui.show("Новые реквизиты · закрытый ключ только для сервера", &text)?;
	}
	Ok(())
}

pub(super) fn load(ui: &mut Ui, path: &Path) -> Result<Option<String>> {
	let mut client = ui.block_on(Client::connect(path))?;
	let state = ui.block_on(client.state())?;
	let mut options = vec!["Стартовые настройки"];
	if state.temporary {
		options.push("Действующие временные настройки");
	}
	let Some(index) = ui.menu("Копия настроек процесса", &options, 0)? else {
		return Ok(None);
	};
	let warning = "Копия содержит секреты из окружения и параметров запуска. Файл останется прежним до отдельного сохранения.";
	if !ui.confirm("Заменить черновик?", warning)? {
		return Ok(None);
	}
	Ok(Some(
		ui.block_on(client.call(Request::Export { base: index == 0 }))?
			.text()?,
	))
}

// Прерывание ожидания закрывает сеанс вместе с незавершённой проверкой.
fn wait(ui: &mut Ui, client: &mut Client, request: Request, title: &str) -> Result<Option<Reply>> {
	ui.status(&format!("{title}…\nEsc · отменить"))?;
	let mut pending = std::pin::pin!(client.call(request));
	loop {
		if let Ok(result) = ui.block_on(async {
			tokio::time::timeout(Duration::from_millis(100), &mut pending).await
		}) {
			return result.map(Some);
		}
		if ui
			.key(Some(Duration::ZERO))?
			.is_some_and(|k| matches!(k.code, KeyCode::Esc | KeyCode::Char('q')))
		{
			return Ok(None);
		}
	}
}

pub(super) fn apply(ui: &mut Ui, path: &Path, draft: &str) -> Result<()> {
	let mut client = ui.block_on(Client::connect(path))?;
	let state = ui.block_on(client.state())?;
	if state.trial.is_some() {
		return ui.show(
			"Проба уже идёт",
			"Сначала оставьте настройки или выполните откат в разделе управления процессом.",
		);
	}
	let notice = format!(
		"{}\nПроверка использует права и окружение службы. Возможны сетевые запросы и вход во встречу. Текущие настройки бота сохранятся.",
		path.display()
	);
	if !ui.confirm("Запустить Doctor в процессе Retriever?", &notice)? {
		return Ok(());
	}
	let Some(Reply::Checked {
		report,
		allowed,
		seconds,
	}) = wait(
		ui,
		&mut client,
		Request::Check(draft.into()),
		"Doctor · проверка маршрутов и TURN",
	)?
	else {
		return Ok(());
	};
	if !allowed {
		return ui.show("Применение заблокировано", &report);
	}
	let mut options = vec![];
	if state.active {
		options.push(format!("С автооткатом через {seconds} с"));
	}
	options.push("До перезапуска без таймера".into());
	ui.show("Doctor · результаты проверки", &report)?;
	let Some(i) = ui.menu("Временная конфигурация · выбор на 90 с", &options, 0)?
	else {
		return Ok(());
	};
	let warning = format!(
		"{}\n{}\nИзменённые входы закроют соединения. Администраторы бота смогут скачать YAML со всеми секретами. Файл на диске не изменится.",
		path.display(),
		options[i]
	);
	if ui.confirm("Временно применить настройки?", &warning)? {
		let timed = state.active && i == 0;
		let reply = ui.block_on(client.call(Request::Apply { timed }))?.text()?;
		ui.show("Результат применения", &reply)?;
		if timed
			&& let Ok(state) = ui.block_on(client.state())
			&& state.trial.is_some()
		{
			trial(ui, &mut client, &state)?;
		}
	}
	Ok(())
}

fn trial(ui: &mut Ui, client: &mut Client, state: &State) -> Result<()> {
	let (request, question, note) = if let Some((id, left)) = state.trial {
		let Some(i) = ui.trial_menu(left)? else {
			return Ok(());
		};
		if i == 0 {
			(
				Request::Keep(id),
				"Отменить таймер возврата?",
				"Настройки останутся только в памяти.",
			)
		} else {
			(
				Request::Undo(id),
				"Вернуть предыдущие настройки?",
				"Изменённые входы закроют соединения.",
			)
		}
	} else if state.temporary || !state.active {
		(
			Request::Restore,
			"Вернуть стартовую конфигурацию?",
			"Изменённые входы закроют соединения.",
		)
	} else {
		return ui.show(
			"Конфигурация",
			"Действуют стартовые настройки. Пробный запуск доступен в мастере.",
		);
	};
	if ui.confirm(question, note)? {
		result(ui, client, request, "Конфигурация")?;
	}
	Ok(())
}

fn result(ui: &mut Ui, client: &mut Client, req: Request, title: &str) -> Result<()> {
	ui.status(title)?;
	let text = ui.block_on(client.call(req))?.text()?;
	ui.show(title, &text)
}

fn agents(ui: &mut Ui, client: &mut Client, state: &State) -> Result<()> {
	let items: Vec<_> = state
		.agents
		.iter()
		.map(|(name, state)| format!("{name} · {state}"))
		.collect();
	if items.is_empty() {
		return ui.show("Hub", "В экземпляре нет агентов Hub.");
	}
	let Some(index) = ui.menu("Hub · выбор агента", &items, 0)? else {
		return Ok(());
	};
	let name = &state.agents[index].0;
	let title = format!("Агент · {name}");
	loop {
		let Reply::Agent { summary, actions } =
			ui.block_on(client.call(Request::Agent(name.clone())))?
		else {
			bail!("Карточка недоступна")
		};
		let mut labels = vec!["Обновить", "Статистика", "Состояние и результат задания"];
		labels.extend(actions.iter().map(|(label, _)| label.as_str()));
		let Some(i) = ui.detail_menu(&title, &summary, &labels, 0)? else {
			return Ok(());
		};
		match i {
			0 => continue,
			1 => {
				stats::local(ui, client, Some(name.clone()))?;
				continue;
			}
			2 => {
				ui.show(&title, &summary)?;
				continue;
			}
			_ => (),
		}
		let index = i - 3;
		let (label, route) = &actions[index];
		let domain = if *route {
			let Some(domain) = ui.input("Публичное доменное имя без пути", "", false)?
			else {
				continue;
			};
			Some(domain)
		} else {
			None
		};
		let notice = format!(
			"Агент · {name}\n{}\nИзменение входов, SSH или профиля может прервать соединения. Команду выполнит агент при следующем опросе.",
			domain.as_deref().unwrap_or_default()
		);
		if ui.confirm(&format!("{label}?"), &notice)? {
			result(ui, client, Request::Dispatch { index, domain }, &title)?;
		}
	}
}

fn action(ui: &mut Ui, path: &Path, client: &mut Client, state: &State, i: usize) -> Result<()> {
	match i {
		0 => stats::local(ui, client, None),
		1 => ui.show("Действующая конфигурация", &state.summary),
		2 => setup::active_web(ui, client, &state.web),
		3 => trial(ui, client, state),
		4 => agents(ui, client, state),
		5 => result(
			ui,
			client,
			Request::Services,
			"DNS · зеркало · источники SmartDNS и GeoIP",
		),
		6 | 7 => {
			let (req, title) = if i == 6 {
				let Some(input) = ui.input(
					"Домен или ссылка HTTP(S) · проверяется только имя",
					"",
					false,
				)?
				else {
					return Ok(());
				};
				(Request::Diagnose(input), "Диагностика домена")
			} else {
				if !ui.confirm(
					"Обновить SmartDNS и GeoIP?",
					"Будут перечитаны настроенные источники.",
				)? {
					return Ok(());
				}
				(Request::Refresh, "Обновление SmartDNS и GeoIP")
			};
			if let Some(reply) = wait(ui, client, req, title)? {
				ui.show(title, &reply.text()?)?;
			}
			Ok(())
		}
		8..=10 => {
			let (req, label) = match i {
				8 => (Request::ClearDns, "Очистить кеш DNS".to_owned()),
				9 => (
					Request::ClearMirror,
					"Удалить завершённые объекты кеша зеркала".to_owned(),
				),
				_ => {
					if state.ssh.is_empty() {
						return ui.show("SSH", "Нет работающих SSH-выходов.");
					}
					let Some(index) = ui.menu("Выберите SSH-выход", &state.ssh, 0)?
					else {
						return Ok(());
					};
					let name = &state.ssh[index];
					(
						Request::Reconnect(name.clone()),
						format!("Переподключить SSH-выход «{name}»"),
					)
				}
			};
			let note = if i == 10 {
				"\nАктивные соединения могут прерваться."
			} else {
				""
			};
			if ui.confirm(&format!("{label}?"), &format!("{}{note}", path.display()))? {
				result(ui, client, req, &label)?;
			}
			Ok(())
		}
		_ => Ok(()),
	}
}

pub(super) fn run(ui: &mut Ui, path: &Path) -> Result<()> {
	let mut selected = 0;
	loop {
		let mut client = ui.block_on(Client::connect(path))?;
		let mut state = ui.block_on(client.state())?;
		let opened = std::time::Instant::now();
		let status = if let Some((_, secs)) = state.trial {
			format!("Проба · до отката {secs} с на момент обновления")
		} else if state.temporary {
			"Временная конфигурация".into()
		} else if state.active {
			"Стартовая конфигурация".into()
		} else {
			"Службы остановлены".into()
		};
		let items = [
			"Статистика входов и выходов",
			"Действующая конфигурация",
			"Telegram WEB · доступы и QR-коды",
			"Пробный запуск · оставить или откатить",
			"Hub · управление агентами",
			"DNS, зеркало и источники SmartDNS",
			"Проверить домен",
			"Обновить SmartDNS и GeoIP",
			"Очистить кеш DNS",
			"Очистить кеш зеркала",
			"Переподключить SSH-выход",
			"Обновить состояние",
		];
		let Some(i) = ui.detail_menu(
			"Управление процессом",
			&format!("{}\n{status}", path.display()),
			&items,
			selected,
		)?
		else {
			return Ok(());
		};
		selected = i;
		if let Some((_, left)) = &mut state.trial {
			*left = left.saturating_sub(opened.elapsed().as_secs());
		}
		if let Err(e) = action(ui, path, &mut client, &state, i) {
			ui.error(e)?;
		}
	}
}
