use super::{Ui, setup, stats};
use anyhow::{Result, bail};
use crossterm::event::KeyCode;
use retriever_core::{
	credentials,
	local::{Client, Reply, Request, State},
};
use retriever_core::{language::t, tr};
use std::{path::Path, time::Duration};
use zeroize::Zeroizing;

pub(super) fn generate(ui: &mut Ui) -> Result<()> {
	if ui.confirm(
		t(
			"Создать и показать UUID и ключи REALITY?",
			"Generate and display a UUID and REALITY keys?",
			"生成并显示 UUID 和 REALITY 密钥？",
		),
		t(
			"Закрытый ключ будет виден в терминале. Настройки не изменятся.",
			"The private key will be visible in the terminal. Settings will not change.",
			"私钥将显示在终端中。设置不会更改。",
		),
	)? {
		let text = Zeroizing::new(format!(
			"VLESS_UUID={}\n{}",
			credentials::uuid()?.as_str(),
			credentials::reality()?.as_str()
		));
		ui.show(
			t(
				"Новые реквизиты · закрытый ключ только для сервера",
				"New credentials · private key for the server only",
				"新凭据 · 私钥仅供服务器使用",
			),
			&text,
		)?;
	}
	Ok(())
}

pub(super) fn load(ui: &mut Ui, path: &Path) -> Result<Option<String>> {
	let mut client = ui.block_on(Client::connect(path))?;
	let state = ui.block_on(client.state())?;
	let mut options = vec![t("Стартовые настройки", "Startup settings", "启动时的设置")];
	if state.temporary {
		options.push(t(
			"Действующие временные настройки",
			"Active temporary settings",
			"当前临时设置",
		));
	}
	let Some(index) = ui.menu(
		t(
			"Копия настроек процесса",
			"Copy process settings",
			"复制进程设置",
		),
		&options,
		0,
	)?
	else {
		return Ok(None);
	};
	let warning = t(
		"Копия содержит секреты из окружения и параметров запуска. Файл останется прежним до отдельного сохранения.",
		"The copy includes secrets from the environment and startup options. The file stays unchanged until you save it.",
		"副本包含环境变量和启动参数中的机密信息。另行保存前不会更改文件。",
	);
	if !ui.confirm(
		t("Заменить черновик?", "Replace the draft?", "替换草稿？"),
		warning,
	)? {
		return Ok(None);
	}
	Ok(Some(
		ui.block_on(client.call(Request::Export { base: index == 0 }))?
			.text()?,
	))
}

// Прерывание ожидания закрывает сеанс вместе с незавершённой проверкой.
fn wait(ui: &mut Ui, client: &mut Client, request: Request, title: &str) -> Result<Option<Reply>> {
	ui.status(&tr!(
		"{title}…\nEsc · отменить",
		"{title}…\nEsc · cancel",
		"{title}…\nEsc · 取消"
	))?;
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
			t("Проба уже идёт", "Trial already running", "正在试运行"),
			t(
				"Сначала оставьте настройки или выполните откат в разделе управления процессом.",
				"Keep or roll back the current settings under Process management first.",
				"请先在“进程管理”中保留或回滚当前设置。",
			),
		);
	}
	let notice = tr!(
		"{}\nПроверка использует права и окружение службы. Возможны сетевые запросы и вход во встречу. Текущие настройки бота сохранятся.",
		"{}\nThe check uses the service permissions and environment. It may make network requests and join a meeting. Current bot settings will be kept.",
		"{}\n检查使用服务的权限和环境，可能发起网络请求并加入会议。当前机器人设置将保留。",
		path.display()
	);
	if !ui.confirm(
		t(
			"Запустить Doctor в процессе Retriever?",
			"Run Doctor in the Retriever process?",
			"在 Retriever 进程中运行 Doctor？",
		),
		&notice,
	)? {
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
		t(
			"Doctor · проверка маршрутов и TURN",
			"Doctor · checking routes and TURN",
			"Doctor · 检查路由和 TURN",
		),
	)?
	else {
		return Ok(());
	};
	if !allowed {
		return ui.show(
			t(
				"Применение заблокировано",
				"Cannot apply settings",
				"无法应用设置",
			),
			&report,
		);
	}
	let mut options = vec![];
	if state.active {
		options.push(tr!(
			"С автооткатом через {seconds} с",
			"Roll back automatically in {seconds} s",
			"{seconds} 秒后自动回滚"
		));
	}
	options.push(
		t(
			"До перезапуска без таймера",
			"Until restart without a timer",
			"保留到重启，不设定时器",
		)
		.into(),
	);
	ui.show(
		t(
			"Doctor · результаты проверки",
			"Doctor · check results",
			"Doctor · 检查结果",
		),
		&report,
	)?;
	let Some(i) = ui.menu(
		t(
			"Временная конфигурация · выбор на 90 с",
			"Temporary configuration · choose within 90 s",
			"临时配置 · 请在 90 秒内选择",
		),
		&options,
		0,
	)?
	else {
		return Ok(());
	};
	let warning = tr!(
		"{}\n{}\nИзменённые входы закроют соединения. Администраторы бота смогут скачать YAML со всеми секретами. Файл на диске не изменится.",
		"{}\n{}\nModified listeners will close their connections. Bot admins will be able to download the YAML with all secrets. The file on disk will not change.",
		"{}\n{}\n更改的入口将关闭连接。机器人管理员将能下载包含全部机密信息的 YAML。磁盘文件不会更改。",
		path.display(),
		options[i]
	);
	if ui.confirm(
		t(
			"Временно применить настройки?",
			"Apply these settings temporarily?",
			"临时应用这些设置？",
		),
		&warning,
	)? {
		let timed = state.active && i == 0;
		let reply = ui.block_on(client.call(Request::Apply { timed }))?.text()?;
		ui.show(
			t("Результат применения", "Configuration result", "应用结果"),
			&reply,
		)?;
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
				t(
					"Отменить таймер возврата?",
					"Cancel the rollback timer?",
					"取消回滚定时器？",
				),
				t(
					"Настройки останутся только в памяти.",
					"Settings will stay in memory only.",
					"设置将仅保留在内存中。",
				),
			)
		} else {
			(
				Request::Undo(id),
				t(
					"Вернуть предыдущие настройки?",
					"Restore the previous settings?",
					"恢复之前的设置？",
				),
				t(
					"Изменённые входы закроют соединения.",
					"Modified listeners will close their connections.",
					"更改的入口将关闭连接。",
				),
			)
		}
	} else if state.temporary || !state.active {
		(
			Request::Restore,
			t(
				"Вернуть стартовую конфигурацию?",
				"Restore the startup configuration?",
				"恢复启动时的配置？",
			),
			t(
				"Изменённые входы закроют соединения.",
				"Modified listeners will close their connections.",
				"更改的入口将关闭连接。",
			),
		)
	} else {
		return ui.show(
			t("Конфигурация", "Configuration", "配置"),
			t(
				"Действуют стартовые настройки. Пробный запуск доступен в мастере.",
				"Startup settings are active. A trial is available in the wizard.",
				"当前使用启动时的设置。可以在向导中试运行。",
			),
		);
	};
	if ui.confirm(question, note)? {
		result(
			ui,
			client,
			request,
			t("Конфигурация", "Configuration", "配置"),
		)?;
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
		.map(|(name, state)| format!("{name} · {}", stats::status(state)))
		.collect();
	if items.is_empty() {
		return ui.show(
			"Hub",
			t(
				"В экземпляре нет агентов Hub.",
				"This instance has no Hub agents.",
				"此实例没有 Hub Agent。",
			),
		);
	}
	let Some(index) = ui.menu(
		t(
			"Hub · выбор агента",
			"Hub · select an agent",
			"Hub · 选择 Agent",
		),
		&items,
		0,
	)?
	else {
		return Ok(());
	};
	let name = &state.agents[index].0;
	let title = tr!("Агент · {name}", "Agent · {name}", "Agent · {name}");
	loop {
		let Reply::Agent { summary, actions } =
			ui.block_on(client.call(Request::Agent(name.clone())))?
		else {
			bail!(t(
				"Карточка недоступна",
				"Agent details unavailable",
				"无法获取 Agent 详情"
			))
		};
		let mut labels = vec![
			t("Обновить", "Refresh", "刷新"),
			t("Статистика", "Statistics", "统计"),
			t(
				"Состояние и результат задания",
				"Status and task result",
				"状态与任务结果",
			),
		];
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
			let Some(domain) = ui.input(
				t(
					"Публичное доменное имя без пути",
					"Public domain name without a path",
					"公共域名，不含路径",
				),
				"",
				false,
			)?
			else {
				continue;
			};
			Some(domain)
		} else {
			None
		};
		let notice = tr!(
			"Агент · {name}\n{}\nИзменение входов, SSH или профиля может прервать соединения. Команду выполнит агент при следующем опросе.",
			"Agent · {name}\n{}\nChanges to listeners, SSH or the profile may interrupt connections. The agent will run the command on its next poll.",
			"Agent · {name}\n{}\n更改入口、SSH 或配置文件可能中断连接。Agent 将在下次轮询时执行命令。",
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
		1 => ui.show(
			t(
				"Действующая конфигурация",
				"Active configuration",
				"当前配置",
			),
			&state.summary,
		),
		2 => setup::active_web(ui, client, &state.web),
		3 => trial(ui, client, state),
		4 => agents(ui, client, state),
		5 => result(
			ui,
			client,
			Request::Services,
			t(
				"DNS · зеркало · источники SmartDNS и GeoIP",
				"DNS · mirror · SmartDNS and GeoIP sources",
				"DNS · 镜像 · SmartDNS 和 GeoIP 来源",
			),
		),
		6 | 7 => {
			let (req, title) = if i == 6 {
				let Some(input) = ui.input(
					t(
						"Домен или ссылка HTTP(S) · проверяется только имя",
						"Domain or HTTP(S) URL · only the name is checked",
						"域名或 HTTP(S) 链接 · 仅检查域名",
					),
					"",
					false,
				)?
				else {
					return Ok(());
				};
				(
					Request::Diagnose(input),
					t("Диагностика домена", "Domain diagnostics", "域名诊断"),
				)
			} else {
				if !ui.confirm(
					t(
						"Обновить SmartDNS и GeoIP?",
						"Update SmartDNS and GeoIP?",
						"更新 SmartDNS 和 GeoIP？",
					),
					t(
						"Будут перечитаны настроенные источники.",
						"The configured sources will be reloaded.",
						"将重新加载已配置的来源。",
					),
				)? {
					return Ok(());
				}
				(
					Request::Refresh,
					t(
						"Обновление SmartDNS и GeoIP",
						"Updating SmartDNS and GeoIP",
						"正在更新 SmartDNS 和 GeoIP",
					),
				)
			};
			if let Some(reply) = wait(ui, client, req, title)? {
				ui.show(title, &reply.text()?)?;
			}
			Ok(())
		}
		8..=10 => {
			let (req, label) = match i {
				8 => (
					Request::ClearDns,
					t("Очистить кеш DNS", "Clear DNS cache", "清空 DNS 缓存").to_owned(),
				),
				9 => (
					Request::ClearMirror,
					t(
						"Удалить завершённые объекты кеша зеркала",
						"Remove complete objects from the mirror cache",
						"删除镜像缓存中的完整对象",
					)
					.to_owned(),
				),
				_ => {
					if state.ssh.is_empty() {
						return ui.show(
							"SSH",
							t(
								"Нет работающих SSH-выходов.",
								"No active SSH upstreams.",
								"没有运行中的 SSH 出口。",
							),
						);
					}
					let Some(index) = ui.menu(
						t(
							"Выберите SSH-выход",
							"Select an SSH upstream",
							"选择 SSH 出口",
						),
						&state.ssh,
						0,
					)?
					else {
						return Ok(());
					};
					let name = &state.ssh[index];
					(
						Request::Reconnect(name.clone()),
						tr!(
							"Переподключить SSH-выход «{name}»",
							"Reconnect SSH upstream “{name}”",
							"重新连接 SSH 出口“{name}”"
						),
					)
				}
			};
			let note = if i == 10 {
				t(
					"\nАктивные соединения могут прерваться.",
					"\nActive connections may be interrupted.",
					"\n可能中断现有连接。",
				)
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
			tr!(
				"Проба · до отката {secs} с на момент обновления",
				"Trial · {secs} s to rollback at last refresh",
				"试运行 · 上次刷新时距回滚还有 {secs} 秒"
			)
		} else if state.temporary {
			t(
				"Временная конфигурация",
				"Temporary configuration",
				"临时配置",
			)
			.into()
		} else if state.active {
			t(
				"Стартовая конфигурация",
				"Startup configuration",
				"启动时的配置",
			)
			.into()
		} else {
			t("Службы остановлены", "Services stopped", "服务已停止").into()
		};
		let items = [
			t(
				"Статистика входов и выходов",
				"Listener and upstream statistics",
				"入口和出口统计",
			),
			t(
				"Действующая конфигурация",
				"Active configuration",
				"当前配置",
			),
			t(
				"Telegram WEB · доступы и QR-коды",
				"Telegram WEB · access and QR codes",
				"Telegram WEB · 访问权限与二维码",
			),
			t(
				"Пробный запуск · оставить или откатить",
				"Trial · keep or roll back",
				"试运行 · 保留或回滚",
			),
			t(
				"Hub · управление агентами",
				"Hub · manage agents",
				"Hub · 管理 Agent",
			),
			t(
				"DNS, зеркало и источники SmartDNS",
				"DNS, mirror and SmartDNS sources",
				"DNS、镜像和 SmartDNS 来源",
			),
			t("Проверить домен", "Check domain", "检查域名"),
			t(
				"Обновить SmartDNS и GeoIP",
				"Update SmartDNS and GeoIP",
				"更新 SmartDNS 和 GeoIP",
			),
			t("Очистить кеш DNS", "Clear DNS cache", "清空 DNS 缓存"),
			t("Очистить кеш зеркала", "Clear mirror cache", "清空镜像缓存"),
			t(
				"Переподключить SSH-выход",
				"Reconnect SSH upstream",
				"重新连接 SSH 出口",
			),
			t("Обновить состояние", "Refresh status", "刷新状态"),
		];
		let Some(i) = ui.detail_menu(
			t("Управление процессом", "Process management", "进程管理"),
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
