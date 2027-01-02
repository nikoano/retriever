mod file;
mod form;

use super::{
	Ui,
	stats::bytes,
	ui::{column, page},
};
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
use retriever_core::{language::t, tr};
use serde_json::Value;
use std::{
	io::{self, Write},
	path::Path,
};
use zeroize::Zeroizing;

fn document(yaml: &str) -> Result<Value> {
	let root: Value = noyalib::from_str(yaml).map_err(|e| {
		anyhow::anyhow!(tr!(
			"Ошибка YAML · {:?}",
			"YAML error · {:?}",
			"YAML 错误 · {:?}",
			e.location()
		))
	})?;
	ensure!(
		root.is_object(),
		t(
			"Ожидается конфигурация YAML",
			"Expected a YAML configuration",
			"需要 YAML 配置"
		)
	);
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
		lines.push(tr!(
			"Доступны из сети · {}\nНужна проверка авторизации и сетевых ограничений.",
			"Network access · {}\nCheck authentication and network restrictions.",
			"网络可访问 · {}\n请检查身份验证和网络限制。",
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
		lines.push(tr!(
			"Выход · {name} · {kind}",
			"Upstream · {name} · {kind}",
			"出口 · {name} · {kind}"
		));
	}
	if value.get("telegram").is_some_and(|bot| !bot.is_null()) {
		lines.push(
			t(
				"Администраторы бота Telegram получат управление и доступ к секретам.",
				"Telegram bot admins will gain control and access to secrets.",
				"Telegram 机器人管理员将拥有控制权并能访问机密信息。",
			)
			.into(),
		);
	}
	Ok(lines.join("\n"))
}

pub(super) fn doctor(ui: &mut Ui, yaml: &str) -> Result<()> {
	let value = engine::document(yaml)?;
	ui.status(t(
		"Doctor · проверка выходов через сеть…",
		"Doctor · testing upstream connections…",
		"Doctor · 正在测试出口连接…",
	))?;
	let results = ui.block_on(engine::diagnose(&value))?;
	ui.show("Doctor", &results.join("\n"))
}

fn review(ui: &mut Ui, yaml: &str, path: &Path, check: bool) -> Result<String> {
	ui.status(t(
		"Проверка конфигурации…",
		"Checking configuration…",
		"正在检查配置…",
	))?;
	let result = ui.block_on(async { summary(yaml, check) });
	if path.starts_with("/etc/retriever") {
		result.map_err(|e| {
			e.context(t(
				"Проверка в текущем каталоге. Для файлов службы рекомендуются абсолютные пути",
				"Checking in the current directory. Absolute paths are recommended for service files",
				"检查在当前目录中进行。建议服务文件使用绝对路径",
			))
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
	ensure!(
		changed || install,
		t("Изменений нет", "No changes", "没有更改")
	);
	let info = review(ui, draft, path, changed)?;
	let mut details = format!("{}\n{info}", path.display());
	if changed && before.is_some() {
		details.push_str(&tr!(
			"\nПредыдущая версия заменит копию {}.",
			"\nThe previous version will replace backup {}.",
			"\n之前的版本将替换备份 {}。",
			file::backup_path(path).display()
		));
	}
	if install {
		details.push_str(t(
			"\nУстановщик проверит YAML от имени пользователя службы и запустит экземпляр.",
			"\nThe installer will check the YAML as the service user and start the instance.",
			"\n安装程序将以服务用户身份检查 YAML 并启动实例。",
		));
	}
	let title = match (install, changed) {
		(true, false) => t(
			"Установить с действующим YAML?",
			"Install with the current YAML?",
			"使用当前 YAML 安装？",
		),
		(true, true) => t(
			"Сохранить YAML и установить службу?",
			"Save the YAML and install the service?",
			"保存 YAML 并安装服务？",
		),
		(false, _) => t("Сохранить YAML?", "Save YAML?", "保存 YAML？"),
	};
	if !ui.confirm(title, &details)? {
		return Ok(false);
	}
	if changed {
		file::save(path, before, draft)?;
	} else {
		ensure!(
			file::read(path)?.as_deref() == before,
			t(
				"Файл изменился во время настройки",
				"File changed during setup",
				"配置过程中文件已更改"
			)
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
		frame.render_widget(
			t(
				" Tab ссылка   C копировать   Esc скрыть",
				" Tab link   C copy   Esc hide",
				" Tab 链接   C 复制   Esc 隐藏",
			)
			.cyan(),
			help,
		);
		area
	} else {
		let area = page(
			frame,
			title,
			t(
				"C копировать   Tab QR на весь экран   Enter / Esc скрыть",
				"C copy   Tab full-screen QR code   Enter / Esc hide",
				"C 复制   Tab 全屏二维码   Enter / Esc 隐藏",
			),
		);
		let text = Paragraph::new(link).wrap(Wrap { trim: false }).centered();
		let lines = text.line_count(area.width) as u16;
		let [warning, url, area] = Layout::vertical([Length(1), Length(lines), Min(0)]).areas(area);
		frame.render_widget(
			Paragraph::new(t(
				"Ссылка содержит секрет доступа",
				"The link contains an access secret",
				"链接包含访问密钥",
			))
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
			t(
				"Tab открывает QR-код на весь экран",
				"Press Tab for a full-screen QR code",
				"按 Tab 全屏显示二维码",
			)
			.to_string()
		} else {
			tr!(
				"Для QR-кода нужен терминал от {width} × {} символов",
				"The QR code needs a terminal of at least {width} × {} characters",
				"显示二维码至少需要 {width} × {} 的终端",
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
		t("Включён", "Enabled", "已启用")
	} else {
		t("Отключён", "Disabled", "已禁用")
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
			anyhow::anyhow!(t(
				"Проверьте конфигурацию Telegram WEB и список ключей в YAML.",
				"Check the Telegram WEB configuration and key list in the YAML.",
				"请检查 YAML 中的 Telegram WEB 配置和密钥列表。"
			))
		})?
		.into_iter()
		.map(WebAccess::local)
		.collect::<Vec<_>>();
	let index = match inputs.len() {
		0 => {
			return ui.show(
				"Telegram WEB",
				t(
					"В черновике нет входов Telegram WEB. Такой вход доступен в меню «Добавить вход или выход».",
					"No Telegram WEB listeners in the draft. Use “Add a listener or upstream” to add one.",
					"草稿中没有 Telegram WEB 入口。可通过“添加入口或出口”添加。",
				),
			);
		}
		1 => 0,
		_ => {
			let names: Vec<_> = inputs
				.iter()
				.map(|web| format!("{} · {}", web.name, web.domain))
				.collect();
			let Some(index) = ui.menu(
				t(
					"Telegram WEB · выбор входа",
					"Telegram WEB · select a listener",
					"Telegram WEB · 选择入口",
				),
				&names,
				0,
			)?
			else {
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
				t(
					"В действующей конфигурации нет входов Telegram WEB.",
					"No Telegram WEB listeners in the active configuration.",
					"当前配置中没有 Telegram WEB 入口。",
				),
			);
		}
		1 => 0,
		_ => {
			let Some(index) = ui.menu(
				t(
					"Telegram WEB · действующий вход",
					"Telegram WEB · active listener",
					"Telegram WEB · 当前入口",
				),
				names,
				0,
			)?
			else {
				return Ok(());
			};
			index
		}
	};
	let name = &names[index];
	let Reply::Web { domain, .. } = ui.block_on(client.call(Request::Web(name.clone())))? else {
		anyhow::bail!(t("Вход недоступен", "Listener unavailable", "入口不可用"))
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
				anyhow::anyhow!(t(
					"Проверьте выбранный YAML. Не удалось подтвердить совпадение ключей с работающим входом.",
					"Check the selected YAML. Could not verify that its keys match the running listener.",
					"请检查所选 YAML。无法确认其密钥与运行中的入口一致。"
				))
			})?,
			Access::Live(client) => {
				let Reply::Web { keys, .. } =
					ui.block_on(client.call(Request::Web(name.into())))?
				else {
					anyhow::bail!(t("Вход недоступен", "Listener unavailable", "入口不可用"))
				};
				keys
			}
		};
		let mut rows = Vec::new();
		for key in &keys {
			rows.push(if online {
				tr!(
					"{}  {}  ↑ {:>10}   ↓ {:>10}   Сеансов {}   IP {}",
					"{}  {}  ↑ {:>10}   ↓ {:>10}   Sessions {}   IP {}",
					"{}  {}  ↑ {:>10}   ↓ {:>10}   会话 {}   IP {}",
					column(&key.name, 20),
					column(access_state(key), 8),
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
			rows.push(t("Обновить список", "Refresh list", "刷新列表").to_owned());
			t(
				"Работающий вход. Отключение действует до перезапуска.\nДля постоянного отзыва ключ удаляется из YAML.\n\n↑ к Telegram    ↓ от Telegram",
				"Active listener. Keys stay disabled until restart.\nRemove a key from the YAML to revoke it permanently.\n\n↑ to Telegram    ↓ from Telegram",
				"入口正在运行。禁用密钥仅在重启前有效。\n要永久撤销密钥，请从 YAML 中删除。\n\n↑ 发往 Telegram    ↓ 来自 Telegram",
			)
		} else {
			t(
				"Ключи из черновика YAML. Вход недоступен для управления.\nСтатистика и временное отключение доступны при подключении к процессу.\n\nEnter открывает ссылку и QR-код после подтверждения.",
				"Keys from the YAML draft. Listener management is unavailable.\nConnect to the process to view statistics or temporarily disable keys.\n\nEnter shows the link and QR code after confirmation.",
				"密钥来自 YAML 草稿。目前无法管理入口。\n连接进程后可以查看统计数据和临时禁用密钥。\n\n按 Enter 并确认后显示链接和二维码。",
			)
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
			&[
				t("Ссылка и QR-код", "Link and QR code", "链接和二维码"),
				t("Отключить", "Disable", "禁用"),
			]
		} else {
			&[t("Включить", "Enable", "启用")]
		};
		let Some(choice) = ui.detail_menu(&title, &info, actions, 0)? else {
			return Ok(());
		};
		if !key.enabled || choice == 1 {
			let (title, note) = if key.enabled {
				(
					t(
						"Отключить ключ до перезапуска?",
						"Disable the key until restart?",
						"禁用密钥直到重启？",
					),
					t(
						"Текущие сеансы этого ключа будут закрыты. Для постоянного отзыва удалите ключ из YAML и перезапустите Retriever.",
						"Active sessions for this key will close. To revoke it permanently, remove it from the YAML and restart Retriever.",
						"使用此密钥的当前会话将关闭。要永久撤销密钥，请从 YAML 中删除并重启 Retriever。",
					),
				)
			} else {
				(
					t("Включить ключ?", "Enable the key?", "启用密钥？"),
					t(
						"Ссылка снова будет принимать подключения. После перезапуска действуют ключи из YAML.",
						"The link will accept connections again. Restarting restores the keys from the YAML.",
						"此链接将重新接受连接。重启后将使用 YAML 中的密钥。",
					),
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
							anyhow::anyhow!(t(
								"Не удалось изменить состояние ключа. Обновите список и проверьте доступность входа.",
								"Could not change the key status. Refresh the list and check the listener.",
								"无法更改密钥状态。请刷新列表并检查入口是否可用。"
							))
						})?;
					}
				}
			}
			return Ok(());
		}
	}
	let warning = tr!(
		"{owner}\nСсылка и QR-код содержат секрет и дают доступ к прокси. Они будут видны всем, кто видит терминал.",
		"{owner}\nThe link and QR code contain a secret and grant proxy access. Anyone viewing the terminal will see them.",
		"{owner}\n链接和二维码包含密钥并允许访问代理。任何能看到终端的人都能看到这些信息。"
	);
	if ui.confirm(
		t(
			"Показать ссылку и QR-код?",
			"Show the link and QR code?",
			"显示链接和二维码？",
		),
		&warning,
	)? {
		let title = format!("Telegram WEB · {name} · {}", key.name);
		connection(ui, &title, online, |ui| match access {
			Access::Draft(web) => web.link(&key.id).map_err(|_| {
				anyhow::anyhow!(t(
					"Ссылка недоступна. Обновите список.",
					"Link unavailable. Refresh the list.",
					"链接不可用。请刷新列表。"
				))
			}),
			Access::Live(client) => Ok(Zeroizing::new(
				ui.block_on(client.call(Request::Link(name.into(), key.id.clone())))?
					.text()?,
			)),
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
	let code = QrCode::new(link.as_bytes()).map_err(|_| {
		anyhow::anyhow!(t(
			"Ссылка не помещается в QR-код",
			"Link too long for a QR code",
			"链接过长，无法生成二维码"
		))
	})?;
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
					t("Ссылка скрыта", "Link hidden", "链接已隐藏"),
					t(
						"Запрос на копирование отправлен через OSC 52. Если терминал его не поддерживает, ссылку можно выделить вручную. После переноса очистите буфер обмена и его историю.",
						"Copy requested via OSC 52. If your terminal does not support it, select the link manually. Clear the clipboard and its history after transfer.",
						"已通过 OSC 52 请求复制。若终端不支持，可手动选择链接。传输后请清空剪贴板及其历史记录。",
					),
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
			t("Выходы", "Upstreams", "出口"),
			t(
				"Нет выходов для переноса. Проверьте тип подключения, реквизиты и ссылки на файлы.",
				"No upstreams to export. Check connection types, credentials and file references.",
				"没有可导出的出口。请检查连接类型、凭据和文件引用。",
			),
		);
	}
	let labels: Vec<_> = exits.iter().map(|e| &e.label).collect();
	let Some(i) = ui.menu(
		t(
			"Перенос выхода из черновика",
			"Export an upstream from the draft",
			"从草稿导出出口",
		),
		&labels,
		0,
	)?
	else {
		return Ok(());
	};
	let exit = &exits[i];
	if ui.confirm(
		t(
			"Показать ссылку и QR-код?",
			"Show the link and QR code?",
			"显示链接和二维码？",
		),
		&tr!(
			"{}\nДанные могут содержать пароль, UUID или закрытый ключ.",
			"{}\nThis may contain a password, UUID or private key.",
			"{}\n数据可能包含密码、UUID 或私钥。",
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
	let title = tr!("Настройка · {}", "Setup · {}", "配置 · {}", path.display());
	let mut selected = usize::from(!install && before == Some(draft.as_str()));
	loop {
		let mut items = vec![
			if install {
				t("Проверить и установить", "Check and install", "检查并安装")
			} else {
				t("Проверить и сохранить", "Check and save", "检查并保存")
			},
			t(
				"Редактировать YAML с секретами в $EDITOR",
				"Edit YAML with secrets in $EDITOR",
				"在 $EDITOR 中编辑包含机密信息的 YAML",
			),
			t(
				"Добавить вход или выход",
				"Add a listener or upstream",
				"添加入口或出口",
			),
			t(
				"Веб-статистика, Prometheus и Telegram",
				"Web dashboard, Prometheus and Telegram",
				"网页统计面板、Prometheus 和 Telegram",
			),
			t(
				"Предпросмотр YAML со скрытыми секретами",
				"Preview YAML with secrets hidden",
				"预览已隐藏机密信息的 YAML",
			),
			t("Проверить конфигурацию", "Check configuration", "检查配置"),
			t(
				"Doctor · проверить выходы через сеть",
				"Doctor · test upstream connections",
				"Doctor · 测试出口连接",
			),
			t("Создать заново", "Start over", "重新创建"),
			t(
				"Шаблоны и редактор полей",
				"Templates and field editor",
				"模板与字段编辑器",
			),
			t(
				"Выходы · ссылка и QR-код",
				"Upstreams · link and QR code",
				"出口 · 链接和二维码",
			),
			t(
				"Временно применить · Doctor и откат",
				"Apply temporarily · Doctor and rollback",
				"临时应用 · Doctor 和回滚",
			),
			t(
				"Загрузить настройки процесса в черновик",
				"Load process settings into the draft",
				"将进程设置载入草稿",
			),
			t(
				"Telegram WEB · доступы и QR-коды",
				"Telegram WEB · access and QR codes",
				"Telegram WEB · 访问权限与二维码",
			),
		];
		if before.is_some() && file::backup_path(path).exists() {
			items.push(t(
				"Загрузить резервную копию в черновик",
				"Load backup into the draft",
				"将备份载入草稿",
			));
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
				if !ui.confirm(
					t("Дополнить черновик?", "Extend the draft?", "补充草稿？"),
					t(
						"Мастер пересоберёт YAML. Комментарии и форматирование не сохранятся. Для точечной правки доступен редактор.",
						"The wizard will rebuild the YAML, discarding comments and formatting. Use the editor for targeted changes.",
						"向导将重新生成 YAML，注释和格式将丢失。若要局部修改，可使用编辑器。",
					),
				)? {
					continue;
				}
				if index == 2 {
					form::scenario(ui, &draft)
				} else {
					form::extras(ui, &draft)
				}
			}
			4 => preview(&draft)
				.and_then(|text| {
					ui.show(t("Предпросмотр YAML", "YAML preview", "YAML 预览"), &text)
				})
				.map(|_| None),
			5 => review(ui, &draft, path, true)
				.and_then(|text| ui.show(t("Проверка пройдена", "Check passed", "检查通过"), &text))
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
