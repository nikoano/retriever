mod file;
mod form;

use super::{Ui, stats::bytes, ui::page};
use crate::wizard;
use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use crossterm::event::KeyCode;
use qrcode::{QrCode, render::unicode::Dense1x2};
use ratatui::{
	Frame,
	layout::{Constraint::*, Layout, Rect},
	style::Stylize,
	widgets::{Paragraph, Wrap},
};
use retriever_core::{
	engine::{self, WebAccess, WebKey},
	fields,
	local::{Client, Reply, Request},
};
use serde_json::Value;
use std::{
	io::{self, Write},
	path::Path,
};
use zeroize::Zeroizing;

fn document(yaml: &str) -> Result<Value> {
	let root: Value =
		noyalib::from_str(yaml).map_err(|e| anyhow::anyhow!("Ошибка YAML · {:?}", e.location()))?;
	ensure!(root.is_object(), "Ожидается конфигурация YAML");
	Ok(root)
}

fn preview(yaml: &str) -> Result<String> {
	fn hide(value: &mut Value, parent: &str) {
		match value {
			Value::Object(entries) => {
				for (name, field) in entries {
					if fields::secret(&[parent, name]) {
						*field = Value::String("••••••".into());
					} else {
						hide(field, name);
					}
				}
			}
			Value::Array(items) => {
				for item in items {
					hide(item, parent);
				}
			}
			_ => (),
		}
	}
	let mut root = document(yaml)?;
	hide(&mut root, "");
	Ok(noyalib::to_string(&root)?)
}

fn summary(yaml: &str, check: bool) -> Result<String> {
	let value = engine::document(yaml)?;
	let layout = engine::describe(&value)?;
	if check {
		engine::validate(&value)?;
	}
	let mut lines = Vec::new();
	let external = wizard::external(yaml)?;
	if !external.is_empty() {
		lines.push(format!(
			"Доступны из сети · {}\nНужна проверка авторизации и сетевых ограничений.",
			external.join(", ")
		));
	}
	for entry in layout.entries {
		let mut line = format!("{} · {} · {}", entry.name, entry.kind, entry.listen);
		if !entry.via.is_empty() {
			line.push_str(&format!(" → {}", entry.via.join(", ")));
		}
		lines.push(line);
	}
	for (name, kind) in layout.exits {
		lines.push(format!("Выход · {name} · {kind}"));
	}
	if value.get("telegram").is_some_and(|bot| !bot.is_null()) {
		lines.push("Администраторы бота Telegram получат управление и доступ к секретам.".into());
	}
	Ok(lines.join("\n"))
}

pub(super) fn doctor(ui: &mut Ui, yaml: &str) -> Result<()> {
	let value = engine::document(yaml)?;
	ui.status("Doctor · проверка выходов через сеть…")?;
	let results = ui.block_on(engine::diagnose(&value))?;
	ui.show("Doctor", &results.join("\n"))
}

fn review(ui: &mut Ui, yaml: &str, path: &Path, check: bool) -> Result<String> {
	ui.status("Проверка конфигурации…")?;
	let result = ui.block_on(async { summary(yaml, check) });
	if path.starts_with("/etc/retriever") {
		result.map_err(|e| {
			e.context(
				"Проверка в текущем каталоге. Для файлов службы рекомендуются абсолютные пути",
			)
		})
	} else {
		result
	}
}

fn approve(
	ui: &mut Ui,
	path: &Path,
	install: bool,
	before: Option<&str>,
	draft: &str,
) -> Result<bool> {
	let changed = before != Some(draft);
	ensure!(changed || install, "Изменений нет");
	let info = review(ui, draft, path, changed)?;
	let mut details = format!("{}\n{info}", path.display());
	if changed && before.is_some() {
		details.push_str(&format!(
			"\nПредыдущая версия заменит копию {}.",
			file::backup_path(path).display()
		));
	}
	if install {
		details.push_str(
			"\nУстановщик проверит YAML от имени пользователя службы и запустит экземпляр.",
		);
	}
	let title = match (install, changed) {
		(true, false) => "Установить с действующим YAML?",
		(true, true) => "Сохранить YAML и установить службу?",
		(false, _) => "Сохранить YAML?",
	};
	if !ui.confirm(title, &details)? {
		return Ok(false);
	}
	if changed {
		file::save(path, before, draft)?;
	} else {
		ensure!(
			file::read(path)?.as_deref() == before,
			"Файл изменился во время настройки"
		);
	}
	Ok(true)
}

fn new_draft(ui: &mut Ui) -> Result<Option<String>> {
	while let Some(yaml) = form::scenario(ui, "")? {
		match form::extras(ui, &yaml) {
			Ok(Some(draft)) => return Ok(Some(draft)),
			Ok(None) => (),
			Err(error) => {
				ui.error(error)?;
				return Ok(Some(yaml));
			}
		}
	}
	Ok(None)
}

fn connection_frame(frame: &mut Frame, title: &str, link: &str, qr: &str, full: bool) {
	let width = qr.lines().next().unwrap_or_default().chars().count() as u16;
	let height = qr.lines().count() as u16;
	let area = if full {
		let [area, help] = Layout::vertical([Min(1), Length(1)]).areas(frame.area());
		frame.render_widget(" Tab ссылка   C копировать   Esc скрыть".cyan(), help);
		area
	} else {
		let area = page(
			frame,
			title,
			"C копировать   Tab QR на весь экран   Enter / Esc скрыть",
		);
		let text = Paragraph::new(link).wrap(Wrap { trim: false }).centered();
		let lines = text.line_count(area.width) as u16;
		let [warning, url, area] = Layout::vertical([Length(1), Length(lines), Min(0)]).areas(area);
		frame.render_widget(
			Paragraph::new("Ссылка содержит секрет доступа")
				.yellow()
				.centered(),
			warning,
		);
		frame.render_widget(text, url);
		area
	};
	if width <= area.width && height <= area.height {
		let qr_area = Rect::new(
			area.x + (area.width - width) / 2,
			area.y + (area.height - height) / 2,
			width,
			height,
		);
		frame.render_widget(Paragraph::new(qr).black().on_white(), qr_area);
	} else {
		let hint = if !full && width <= frame.area().width && height < frame.area().height {
			"Tab открывает QR-код на весь экран".to_string()
		} else {
			format!(
				"Для QR-кода нужен терминал от {width} × {} символов",
				height + 1
			)
		};
		frame.render_widget(
			Paragraph::new(hint).wrap(Wrap { trim: false }).centered(),
			area,
		);
	}
}

fn access_state(key: &WebKey) -> &'static str {
	if key.enabled {
		"Включён"
	} else {
		"Отключён"
	}
}

fn telegram_web(ui: &mut Ui, path: &Path, yaml: &str) -> Result<()> {
	if let Ok(mut client) = ui.block_on(Client::connect(path)) {
		let state = ui.block_on(client.state())?;
		return active_web(ui, &mut client, &state.web);
	}

	let inputs = ui
		.block_on(async { engine::telegram_web_access(&engine::document(yaml)?) })
		.map_err(|_| {
			anyhow::anyhow!("Проверьте конфигурацию Telegram WEB и список ключей в YAML.")
		})?
		.into_iter()
		.map(WebAccess::local)
		.collect::<Vec<_>>();
	let index = match inputs.len() {
		0 => {
			return ui.show(
				"Telegram WEB",
				"В черновике нет входов Telegram WEB. Такой вход доступен в меню «Добавить вход или выход».",
			);
		}
		1 => 0,
		_ => {
			let names: Vec<_> = inputs
				.iter()
				.map(|web| format!("{} · {}", web.name, web.domain))
				.collect();
			let Some(index) = ui.menu("Telegram WEB · выбор входа", &names, 0)? else {
				return Ok(());
			};
			index
		}
	};
	let web = &inputs[index];
	let online = web.online();
	access_menu(ui, &web.name, &web.domain, Access::Draft(web), online)
}

pub(super) fn active_web(ui: &mut Ui, client: &mut Client, names: &[String]) -> Result<()> {
	let index = match names.len() {
		0 => {
			return ui.show(
				"Telegram WEB",
				"В действующей конфигурации нет входов Telegram WEB.",
			);
		}
		1 => 0,
		_ => {
			let Some(index) = ui.menu("Telegram WEB · действующий вход", names, 0)?
			else {
				return Ok(());
			};
			index
		}
	};
	let name = &names[index];
	let Reply::Web { domain, .. } = ui.block_on(client.call(Request::Web(name.clone())))? else {
		anyhow::bail!("Вход недоступен")
	};
	access_menu(ui, name, &domain, Access::Live(client), true)
}

enum Access<'a> {
	Draft(&'a WebAccess),
	Live(&'a mut Client),
}

fn access_menu(
	ui: &mut Ui,
	name: &str,
	domain: &str,
	mut access: Access<'_>,
	online: bool,
) -> Result<()> {
	let title = format!("Telegram WEB · {name} · {domain}");
	let mut selected = 0;
	loop {
		let keys = match &mut access {
			Access::Draft(web) => web.list().map_err(|_| {
				anyhow::anyhow!(
					"Проверьте выбранный YAML. Не удалось подтвердить совпадение ключей с работающим входом."
				)
			})?,
			Access::Live(client) => {
				let Reply::Web { keys, .. } =
					ui.block_on(client.call(Request::Web(name.into())))?
				else {
					anyhow::bail!("Вход недоступен")
				};
				keys
			}
		};
		let mut rows = Vec::new();
		for key in &keys {
			rows.push(if online {
				format!(
					"{:<20}  {:<8}  ↑ {:>10}   ↓ {:>10}   Сеансов {}   IP {}",
					key.name,
					access_state(key),
					bytes(key.upload),
					bytes(key.download),
					key.sessions,
					key.ips
				)
			} else {
				key.name.clone()
			});
		}
		let details = if online {
			rows.push("Обновить список".to_owned());
			"Работающий вход. Отключение действует до перезапуска.\nДля постоянного отзыва ключ удаляется из YAML.\n\n↑ к Telegram    ↓ от Telegram"
		} else {
			"Ключи из черновика YAML. Вход недоступен для управления.\nСтатистика и временное отключение доступны при подключении к процессу.\n\nEnter открывает ссылку и QR-код после подтверждения."
		};
		let Some(row) = ui.detail_menu(&title, details, &rows, selected)? else {
			return Ok(());
		};
		let Some(key) = keys.get(row) else {
			continue;
		};
		selected = row;
		if let Err(error) = key_action(ui, &mut access, name, domain, key, online) {
			ui.error(error)?;
		}
	}
}

fn key_action(
	ui: &mut Ui,
	access: &mut Access<'_>,
	name: &str,
	domain: &str,
	key: &WebKey,
	online: bool,
) -> Result<()> {
	let owner = format!("«{}» · {domain}", key.name);
	if online {
		let title = format!("Telegram WEB · {name}");
		let info = format!("{owner} · {}\n{}", access_state(key), key.summary());
		let actions: &[&str] = if key.enabled {
			&["Ссылка и QR-код", "Отключить"]
		} else {
			&["Включить"]
		};
		let Some(choice) = ui.detail_menu(&title, &info, actions, 0)? else {
			return Ok(());
		};
		if !key.enabled || choice == 1 {
			let (title, note) = if key.enabled {
				(
					"Отключить ключ до перезапуска?",
					"Текущие сеансы этого ключа будут закрыты. Для постоянного отзыва удалите ключ из YAML и перезапустите Retriever.",
				)
			} else {
				(
					"Включить ключ?",
					"Ссылка снова будет принимать подключения. После перезапуска действуют ключи из YAML.",
				)
			};
			if ui.confirm(title, &format!("{owner}\n{note}"))? {
				match access {
					Access::Live(client) => {
						ui.block_on(client.call(Request::Enable(
							name.into(),
							key.id.clone(),
							!key.enabled,
						)))?;
					}
					Access::Draft(web) => {
						web.set_enabled(&key.id, !key.enabled).map_err(|_| {
							anyhow::anyhow!(
								"Не удалось изменить состояние ключа. Обновите список и проверьте доступность входа."
							)
						})?;
					}
				}
			}
			return Ok(());
		}
	}
	if ui.confirm("Показать ссылку и QR-код?", &format!(
		"{owner}\nСсылка и QR-код содержат секрет и дают доступ к прокси. Они будут видны всем, кто видит терминал."
	))? {
let title=format!("Telegram WEB · {name} · {}",key.name);
 connection(ui,&title,online,|ui|match access{
 Access::Draft(web)=>web.link(&key.id).map_err(|_|anyhow::anyhow!("Ссылка недоступна. Обновите список.")),
 Access::Live(client)=>Ok(Zeroizing::new(ui.block_on(client.call(Request::Link(name.into(),key.id.clone())))?.text()?)),
 })?;
 }
	Ok(())
}

fn connection(
	ui: &mut Ui,
	title: &str,
	online: bool,
	mut current: impl FnMut(&Ui) -> Result<Zeroizing<String>>,
) -> Result<()> {
	let link = current(ui)?;
	let code = QrCode::new(link.as_bytes())
		.map_err(|_| anyhow::anyhow!("Ссылка не помещается в QR-код"))?;
	let qr = Zeroizing::new(code.render::<Dense1x2>().build());
	let mut full = false;
	let refresh = online.then_some(std::time::Duration::from_millis(500));
	loop {
		ui.draw(|frame| connection_frame(frame, title, &link, &qr, full))?;
		match ui.key(refresh)?.map(|key| key.code) {
			Some(KeyCode::Enter | KeyCode::Esc | KeyCode::Char('q')) => return Ok(()),
			Some(KeyCode::Tab) => full = !full,
			Some(KeyCode::Char('c' | 'C' | 'с' | 'С')) => {
				// Копирование в терминале, в том числе через SSH, без внешнего процесса.
				let text = Zeroizing::new(STANDARD.encode(current(ui)?.as_bytes()));
				let mut output = io::stdout().lock();
				write!(output, "\x1b]52;c;{}\x07", text.as_str())?;
				output.flush()?;
				drop(output);
				return ui.show(
					"Ссылка скрыта",
					"Запрос на копирование отправлен через OSC 52. Если терминал его не поддерживает, ссылку можно выделить вручную. После переноса очистите буфер обмена и его историю.",
				);
			}
			_ => (),
		}
		if online {
			// Ключ могли отключить из Desktop или бота, пока QR оставался на экране.
			current(ui)?;
		}
	}
}

fn upstream(ui: &mut Ui, yaml: &str) -> Result<()> {
	let exits = retriever_core::profile::exports(yaml)?;
	if exits.is_empty() {
		return ui.show(
			"Выходы",
			"Нет выходов для переноса. Проверьте тип подключения, реквизиты и ссылки на файлы.",
		);
	}
	let labels: Vec<_> = exits.iter().map(|e| &e.label).collect();
	let Some(i) = ui.menu("Перенос выхода из черновика", &labels, 0)?
	else {
		return Ok(());
	};
	let exit = &exits[i];
	if ui.confirm(
		"Показать ссылку и QR-код?",
		&format!(
			"{}\nДанные могут содержать пароль, UUID или закрытый ключ.",
			exit.label
		),
	)? {
		connection(ui, &exit.label, false, |_| {
			Ok(Zeroizing::new(exit.link.to_string()))
		})?;
	}
	Ok(())
}

pub(super) fn run(ui: &mut Ui, path: &Path, install: bool) -> Result<bool> {
	let original = file::read(path)?;
	let before = original.as_deref();
	let mut draft = match before {
		Some(yaml) if !yaml.trim().is_empty() => yaml.to_owned(),
		_ => {
			let Some(yaml) = new_draft(ui)? else {
				return Ok(false);
			};
			yaml
		}
	};
	let title = format!("Настройка · {}", path.display());
	let mut selected = usize::from(!install && before == Some(draft.as_str()));
	loop {
		let mut items = vec![
			if install {
				"Проверить и установить"
			} else {
				"Проверить и сохранить"
			},
			"Редактировать YAML с секретами в $EDITOR",
			"Добавить вход или выход",
			"Веб-статистика, Prometheus и Telegram",
			"Предпросмотр YAML со скрытыми секретами",
			"Проверить конфигурацию",
			"Doctor · проверить выходы через сеть",
			"Создать заново",
			"Шаблоны и редактор полей",
			"Выходы · ссылка и QR-код",
			"Временно применить · Doctor и откат",
			"Загрузить настройки процесса в черновик",
			"Telegram WEB · доступы и QR-коды",
		];
		if before.is_some() && file::backup_path(path).exists() {
			items.push("Загрузить резервную копию в черновик");
		}
		let Some(index) = ui.menu(&title, &items, selected.min(items.len() - 1))? else {
			return Ok(false);
		};
		selected = index;
		let result = match index {
			0 => match approve(ui, path, install, before, &draft) {
				Ok(true) => return Ok(true),
				Ok(false) => continue,
				Err(e) => Err(e),
			},
			1 => ui.edit(&draft).map(Some),
			2 | 3 => {
				if !ui.confirm("Дополнить черновик?", "Мастер пересоберёт YAML. Комментарии и форматирование не сохранятся. Для точечной правки доступен редактор.")? {
					continue;
				}
				if index == 2 {
					form::scenario(ui, &draft)
				} else {
					form::extras(ui, &draft)
				}
			}
			4 => preview(&draft)
				.and_then(|text| ui.show("Предпросмотр YAML", &text))
				.map(|_| None),
			5 => review(ui, &draft, path, true)
				.and_then(|text| ui.show("Проверка пройдена", &text))
				.map(|_| None),
			6 => doctor(ui, &draft).map(|_| None),
			7 => new_draft(ui),
			8 => form::editor(ui, &draft),
			9 => upstream(ui, &draft).map(|_| None),
			10 => super::live::apply(ui, path, &draft).map(|_| None),
			11 => super::live::load(ui, path),
			12 => telegram_web(ui, path, &draft).map(|_| None),
			_ => file::restore(path, before.unwrap_or_default()).map(Some),
		};
		match result {
			Ok(Some(next)) => {
				draft = next;
				selected = 0;
			}
			Ok(None) => (),
			Err(e) => ui.error(e)?,
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn preview_masks_nested_credentials_and_does_not_expand_environment() -> Result<()> {
		let yaml = "listeners: [{name: '${NAME}', auth: {password: 'one'}, reality: {privateKey: 'two'}}, {type: telegramWeb,keys: [{name: demo,secret: 'four'}]}]\nmanagement: {hub: {readers: [{token: 'three'}]}}";
		let text = preview(yaml)?;
		assert!(text.contains("${NAME}"));
		for secret in ["one", "two", "three", "four"] {
			assert!(!text.contains(secret));
		}
		Ok(())
	}

	#[test]
	fn connection_view_keeps_the_whole_qr_or_shows_a_hint() -> Result<()> {
		let link =
			"tg://webproxy?server=proxy.example.com&secret=dd000102030405060708090a0b0c0d0e0f";
		let qr = QrCode::new(link).unwrap().render::<Dense1x2>().build();
		for (cols, rows, full, show_code) in [
			(100, 34, false, true),
			(80, 24, false, false),
			(80, 24, true, true),
			(40, 16, true, false),
		] {
			let mut terminal =
				ratatui::Terminal::new(ratatui::backend::TestBackend::new(cols, rows))?;
			terminal.draw(|frame| connection_frame(frame, "Telegram WEB", link, &qr, full))?;
			let text: String = terminal
				.backend()
				.buffer()
				.content()
				.iter()
				.map(|c| c.symbol())
				.collect();
			assert_eq!(text.contains("tg://webproxy"), !full);
			if show_code {
				assert!(qr.lines().all(|row| text.contains(row)));
			} else {
				assert!(!text.contains(['▀', '▄', '█']));
				assert!(text.contains("QR-код"));
			}
		}
		Ok(())
	}

	#[test]
	fn review_identifies_network_exposure_and_rejects_open_proxy() -> Result<()> {
		let yaml = "upstreams: [{type: direct}]\nsocks: {listen: '0.0.0.0:1080', auth: {username: reader,password: secret}}";
		let text = summary(yaml, false)?;
		assert_eq!(summary(&format!("{yaml}\ntelegram: null"), false)?, text);
		assert!(text.contains("Доступны из сети"));
		assert!(!text.contains("secret"));
		assert!(
			summary(
				&retriever_core::SAMPLE.replace("127.0.0.1", "0.0.0.0"),
				false
			)
			.is_err()
		);
		Ok(())
	}
}
