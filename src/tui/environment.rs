mod changes;
mod fields;
mod sources;

use super::Ui;
use crate::clients::{
	Form, TOOLS, Tool,
	templates::{TARGETS, Target},
};
use anyhow::{Context, Result, ensure};
use changes::Store;
use crossterm::event::KeyCode;
use ratatui::{
	layout::Constraint,
	style::Stylize,
	widgets::{Cell, Row, Table, TableState},
};
use retriever_core::{language::t, tr};
use sources::Sources;
use std::{
	env, fs,
	path::{Path, PathBuf},
};

struct Session<'a> {
	store: Store,
	sources: Sources<'a>,
	common: Form,
}

#[derive(Clone, Copy)]
enum Scope<'a> {
	Batch(&'a [Client]),
	Tool(Tool),
	Template(Target),
}

#[derive(Clone, Copy, Default)]
struct Selection {
	mirror: bool,
	proxy: bool,
}

impl Selection {
	fn selected(self) -> bool {
		self.mirror || self.proxy
	}

	fn restrict(self, form: &mut Form) {
		if !self.mirror {
			form.mirror.clear();
			form.password.clear();
		}
		if !self.proxy {
			form.proxy.clear();
			form.proxy_user.clear();
			form.proxy_password.clear();
			form.exclude.clear();
			form.docker_mixed = false;
		}
	}

	fn apply(self, src: &Form, tool: Tool, form: &mut Form) {
		if self.mirror && !src.mirror.is_empty() {
			form.mirror.clone_from(&src.mirror);
			form.password.clone_from(&src.password);
		}
		if self.proxy && !src.proxy.is_empty() {
			if src.proxy != form.proxy {
				form.docker_mixed = false;
			}
			form.proxy = if tool == Tool::Gradle {
				src.proxy.replacen("socks5h://", "socks5://", 1)
			} else {
				src.proxy.clone()
			};
			form.proxy_user.clone_from(&src.proxy_user);
			form.proxy_password.clone_from(&src.proxy_password);
			if tool.exceptions() && !src.exclude.is_empty() {
				form.exclude.clone_from(&src.exclude);
			}
		}
	}
}

pub(super) fn run(ui: &mut Ui, config: &Path) -> Result<()> {
	let elevated = nix::unistd::Uid::effective().is_root() && env::var_os("SUDO_USER").is_some();
	if elevated && !ui.confirm(
		t("Открыть окружение с правами root?", "Open the environment as root?", "以 root 身份打开环境？"),
		&tr!(
			"Домашний каталог процесса · {}\nДля личных инструментов нужен запуск retr env от обычного пользователя.",
			"Process home directory · {}\nFor personal tools, run retr env as a regular user.",
			"进程主目录 · {}\n如要配置个人工具，请以普通用户身份运行 retr env。",
			env::home_dir().context(t("Нет домашнего каталога", "Home directory not found", "找不到主目录"))?.display()
		),
	)? {
		return Ok(());
	}
	let store = Store::open()?;
	let previous = store.saved.hub.clone();
	let connection = previous
		.as_ref()
		.map(|s| s.connection.clone())
		.unwrap_or_default();
	let mut session = Session {
		store,
		sources: Sources {
			config,
			current: None,
			previous,
			connection,
		},
		common: Form::default(),
	};
	let rows = [
		t(
			"Клиенты · выбор зеркала и прокси",
			"Clients · select mirror and proxy",
			"客户端 · 选择镜像和代理",
		),
		t(
			"Шаблоны · подготовка файлов",
			"Templates · prepare files",
			"模板 · 准备文件",
		),
		t("Каталог Hub", "Hub catalog", "Hub 目录"),
		t("Обнаружить инструменты", "Detect tools", "检测工具"),
		t("Откат", "Rollback", "回滚"),
	];
	let mut index = 0;
	while let Some(i) = ui.menu(t("Окружение", "Environment", "环境"), &rows, index)? {
		index = i;
		let result = match i {
			0 => session.clients(ui),
			1 => session.templates(ui),
			2 => session.sources.hub(ui, &mut session.store),
			3 => session.detect(ui),
			_ => session.store.undo(ui),
		};
		if let Err(error) = result {
			ui.error(error)?;
		}
	}
	Ok(())
}

fn masked(value: &str) -> &'static str {
	if value.is_empty() {
		"—"
	} else {
		"••••••"
	}
}

fn table(ui: &mut Ui, picks: &mut [Selection]) -> Result<bool> {
	let mut index = 0;
	let mut column = 1;
	let mut state = TableState::default();
	loop {
		ui.draw(|frame| {
			let area = super::ui::page(
				frame,
				t(
					"Окружение · клиенты",
					"Environment · clients",
					"环境 · 客户端",
				),
				t(
					"↑↓ клиент   ←→ / Tab столбец   Пробел выбор   Enter далее   Esc назад",
					"↑↓ client   ←→ / Tab column   Space select   Enter next   Esc back",
					"↑↓ 客户端   ←→ / Tab 列   空格 选择   Enter 下一步   Esc 返回",
				),
			);
			let rows = TOOLS
				.iter()
				.zip(picks.iter())
				.enumerate()
				.map(|(i, (tool, selection))| {
					let mark = |col, allowed, checked| {
						let cell = Cell::from(match (allowed, checked) {
							(false, _) => " — ",
							(true, false) => "[ ]",
							_ => "[✓]",
						});
						if i == index && col == column {
							cell.black().on_cyan()
						} else if checked {
							cell.green()
						} else {
							cell
						}
					};
					Row::new([
						Cell::from(tool.name()),
						mark(0, tool.mirror(), selection.mirror),
						mark(1, tool.proxy(), selection.proxy),
					])
				});
			let table = Table::new(
				rows,
				[
					Constraint::Length(16),
					Constraint::Length(10),
					Constraint::Length(9),
				],
			)
			.header(
				Row::new([
					t("Клиенты", "Clients", "客户端"),
					t("Зеркало", "Mirror", "镜像"),
					t("Прокси", "Proxy", "代理"),
				])
				.cyan()
				.bold(),
			)
			.row_highlight_style(ratatui::style::Style::new().bold())
			.highlight_symbol("› ");
			state.select(Some(index));
			frame.render_stateful_widget(table, area, &mut state);
		})?;
		let Some(key) = ui.key(None)? else { continue };
		match key.code {
			KeyCode::Esc | KeyCode::Char('q') => return Ok(false),
			KeyCode::Up | KeyCode::Char('k') => index = (index + TOOLS.len() - 1) % TOOLS.len(),
			KeyCode::Down | KeyCode::Char('j') => index = (index + 1) % TOOLS.len(),
			KeyCode::Home => index = 0,
			KeyCode::End => index = TOOLS.len() - 1,
			KeyCode::Left => column = 0,
			KeyCode::Right => column = 1,
			KeyCode::Tab | KeyCode::BackTab => column ^= 1,
			KeyCode::Char(' ') if column == 0 && TOOLS[index].mirror() => {
				picks[index].mirror ^= true
			}
			KeyCode::Char(' ') if column == 1 && TOOLS[index].proxy() => picks[index].proxy ^= true,
			KeyCode::Enter if picks.iter().any(|s| s.selected()) => return Ok(true),
			KeyCode::Enter => ui.show(
				t("Клиенты", "Clients", "客户端"),
				t(
					"Пробел выбирает зеркало или прокси для клиента. Прочерк означает, что вариант недоступен.",
					"Press Space to select a mirror or proxy for a client. A dash means the option is unavailable.",
					"按空格为客户端选择镜像或代理。短横线表示该选项不可用。",
				),
			)?,
			_ => continue,
		}
	}
}

struct Client {
	tool: Tool,
	pick: Selection,
	form: Form,
}

impl Session<'_> {
	fn detect(&self, ui: &mut Ui) -> Result<()> {
		let mut lines = vec![];
		for tool in TOOLS {
			let form = self
				.store
				.saved
				.forms
				.get(&tool)
				.cloned()
				.unwrap_or_default();
			match tool.detect(&form) {
				Ok(p) => {
					let binary = p
						.binary
						.map(|p| p.display().to_string())
						.unwrap_or_else(|| t("не найден", "not found", "未找到").into());
					lines.push(format!(
						"{} · {binary}\n  {}  {}",
						tool.name(),
						p.config.display(),
						p.origin
					));
				}
				Err(e) => lines.push(format!("{} · {e}", tool.name())),
			}
		}
		ui.show(
			t(
				"Пути к программам и настройкам",
				"Executable and configuration paths",
				"程序和配置路径",
			),
			&lines.join("\n"),
		)
	}

	fn clients(&mut self, ui: &mut Ui) -> Result<()> {
		let mut picks = [Selection::default(); TOOLS.len()];
		let mut forms = self.store.saved.forms.clone();
		while table(ui, &mut picks)? {
			let mut clients = vec![];
			for (tool, pick) in TOOLS.into_iter().zip(picks).filter(|(_, s)| s.selected()) {
				let mut form = forms.get(&tool).cloned().unwrap_or_default();
				pick.restrict(&mut form);
				clients.push(Client { tool, pick, form });
			}
			let batch = clients.len() > 1;
			let mut index = 0;

			loop {
				let mut rows = vec![];
				if batch {
					rows.push(
						t(
							"Задать общие адреса и реквизиты",
							"Set shared addresses and credentials",
							"设置共用地址和凭据",
						)
						.to_owned(),
					);
				}
				for c in &clients {
					let label = |chosen: bool, value: &str| {
						if !chosen {
							"—".to_owned()
						} else if value.is_empty() {
							t("не задано", "not set", "未设置").to_owned()
						} else {
							value.to_owned()
						}
					};
					rows.push(format!(
						"{} · {} · {}",
						c.tool.name(),
						label(c.pick.mirror, &c.form.mirror),
						label(c.pick.proxy, &c.form.proxy)
					));
				}
				let actions = rows.len();
				rows.extend([
					t(
						"Текущие и предлагаемые настройки",
						"Current and proposed settings",
						"当前设置与建议设置",
					)
					.into(),
					t("Проверить адреса", "Check addresses", "检查地址").into(),
					t(
						"Просмотр изменений и запись",
						"Review and save changes",
						"预览并保存更改",
					)
					.into(),
				]);
				let Some(i) = ui.menu(
					t(
						"Клиенты · зеркало / прокси",
						"Clients · mirror / proxy",
						"客户端 · 镜像 / 代理",
					),
					&rows,
					index,
				)?
				else {
					break;
				};
				index = i;
				if i == 0 && batch {
					let pick = Selection {
						mirror: clients.iter().any(|c| c.pick.mirror),
						proxy: clients.iter().any(|c| c.pick.proxy),
					};
					let mut form = self.common.clone();
					if self.fields(ui, Scope::Batch(&clients), pick, &mut form)? {
						for c in &mut clients {
							c.pick.apply(&form, c.tool, &mut c.form);
						}
						self.common = form;
					}
				} else if i < actions {
					let c = &mut clients[i - usize::from(batch)];
					let mut form = c.form.clone();
					if self.fields(ui, Scope::Tool(c.tool), c.pick, &mut form)? {
						c.form = form;
					}
				} else {
					match i - actions {
						0 => settings(ui, &clients)?,
						1 => probe(ui, &clients)?,
						_ => {
							let reviews = clients
								.iter()
								.map(|c| c.form.preview(c.tool).context(c.tool.name()))
								.collect::<Result<Vec<_>>>();
							match reviews.and_then(|reviews| self.store.review(ui, reviews, false))
							{
								Ok(true) => return Ok(()),
								Ok(false) => {}
								Err(e) => ui.error(e)?,
							}
						}
					}
				}
			}
			forms.extend(clients.into_iter().map(|c| (c.tool, c.form)));
		}
		Ok(())
	}

	fn templates(&mut self, ui: &mut Ui) -> Result<()> {
		let targets = TARGETS.map(|(_, label)| label);
		let mut index = 0;
		while let Some(i) = ui.menu(
			t(
				"Шаблоны · без применения на хосте",
				"Templates · no changes to the host",
				"模板 · 不更改主机配置",
			),
			&targets,
			index,
		)? {
			index = i;
			let (target, title) = TARGETS[i];
			let pick = Selection {
				mirror: target != Target::Environment,
				proxy: target.proxy(),
			};
			let mut form = self.common.clone();
			while self.fields(ui, Scope::Template(target), pick, &mut form)? {
				let label = match target {
					Target::Helm | Target::Argo => t(
						"Имя источника mirror.sources.helm",
						"Source name in mirror.sources.helm",
						"mirror.sources.helm 中的来源名称",
					),
					Target::Debian | Target::Ubuntu => {
						t("Кодовое имя выпуска", "Release codename", "发行版代号")
					}
					Target::Apk => t(
						"Версия Alpine · например 3.24",
						"Alpine version · e.g. 3.24",
						"Alpine 版本 · 例如 3.24",
					),
					_ => "",
				};
				let param = if !label.is_empty() {
					let Some(text) = ui.input(label, "", false)? else {
						continue;
					};
					text
				} else {
					String::new()
				};
				let outputs = match target.generate(&form, &param) {
					Ok(outputs) => outputs,
					Err(e) => {
						ui.error(e)?;
						continue;
					}
				};
				let items = outputs.iter().map(|o| &o.path).collect::<Vec<_>>();
				while let Some(j) = ui.menu(title, &items, 0)? {
					let output = &outputs[j];
					let message = if output.private() {
						t(
							"Сохранить полный текст с секретами в новый файл?",
							"Save full text including secrets to a new file?",
							"将包含机密信息的完整内容保存到新文件？",
						)
					} else {
						t(
							"Сохранить в новый файл?",
							"Save to a new file?",
							"保存到新文件？",
						)
					};
					if ui.confirm(
						message,
						&tr!(
							"{}\n\n{}\nКоманды не выполняются. Файлы не заменяются.",
							"{}\n\n{}\nNo commands will run or files be replaced.",
							"{}\n\n{}\n不会执行命令或替换文件。",
							output.path,
							output.preview
						),
					)? && let Some(path) = ui.input(
						t("Путь к новому файлу", "New file path", "新文件路径"),
						"",
						false,
					)? {
						match output.save(&env::current_dir()?.join(path)) {
							Ok(()) => {
								ui.show(title, t("Файл сохранён", "File saved", "文件已保存"))?
							}
							Err(e) => ui.error(e)?,
						}
					}
				}
				break;
			}
		}
		Ok(())
	}
}

fn settings(ui: &mut Ui, clients: &[Client]) -> Result<()> {
	let mut lines = vec![];
	for c in clients {
		lines.push(c.tool.name().to_owned());
		match c.form.settings(c.tool) {
			Ok(view) => {
				for (path, rows) in view.files {
					lines.push(path.display().to_string());
					for (key, s) in rows {
						let mut row = format!("  {key} · {}", s.current.as_deref().unwrap_or("—"));
						if let Some(value) = s.proposed {
							row.push_str(&format!(" → {value}"));
						}
						lines.push(row);
					}
				}
				if let Some(error) = view.error {
					lines.push(error);
				}
			}
			Err(e) => lines.push(e.to_string()),
		}
		lines.push(String::new());
	}
	ui.show(
		t("Сейчас → предлагается", "Current → proposed", "当前 → 建议"),
		&lines.join("\n"),
	)
}

fn probe(ui: &mut Ui, clients: &[Client]) -> Result<()> {
	ui.status(t(
		"Проверка выбранных адресов…",
		"Checking selected addresses…",
		"正在检查所选地址…",
	))?;
	let checks = clients.iter().map(|c| async move {
		let result = match c.form.probe(c.tool).await {
			Ok(()) => "OK".to_owned(),
			Err(e) => e.to_string(),
		};
		format!("{} · {result}", c.tool.name())
	});
	let lines = ui.block_on(futures_util::future::join_all(checks));
	ui.show(
		t("Проверка адресов", "Address check", "地址检查"),
		&lines.join("\n"),
	)
}
