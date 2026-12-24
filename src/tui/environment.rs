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
		"Открыть окружение с правами root?",
		&format!(
			"Домашний каталог процесса · {}\nДля личных инструментов нужен запуск retr env от обычного пользователя.",
			env::home_dir().context("Нет домашнего каталога")?.display()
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
		"Клиенты · выбор зеркала и прокси",
		"Шаблоны · подготовка файлов",
		"Каталог Hub",
		"Обнаружить инструменты",
		"Откат",
	];
	let mut index = 0;
	while let Some(i) = ui.menu("Окружение", &rows, index)? {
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
				"Окружение · клиенты",
				"↑↓ клиент   ←→ / Tab столбец   Пробел выбор   Enter далее   Esc назад",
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
			.header(Row::new(["Клиенты", "Зеркало", "Прокси"]).cyan().bold())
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
				"Клиенты",
				"Пробел выбирает зеркало или прокси для клиента. Прочерк означает, что вариант недоступен.",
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
						.unwrap_or_else(|| "не найден".into());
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
		ui.show("Пути к программам и настройкам", &lines.join("\n"))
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
					rows.push("Задать общие адреса и реквизиты".to_owned());
				}
				for c in &clients {
					let label = |chosen: bool, value: &str| {
						if !chosen {
							"—".to_owned()
						} else if value.is_empty() {
							"не задано".to_owned()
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
					"Текущие и предлагаемые настройки".into(),
					"Проверить адреса".into(),
					"Просмотр изменений и запись".into(),
				]);
				let Some(i) = ui.menu("Клиенты · зеркало / прокси", &rows, index)?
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
		while let Some(i) = ui.menu("Шаблоны · без применения на хосте", &targets, index)?
		{
			index = i;
			let (target, title) = TARGETS[i];
			let pick = Selection {
				mirror: target != Target::Environment,
				proxy: target.proxy(),
			};
			let mut form = self.common.clone();
			while self.fields(ui, Scope::Template(target), pick, &mut form)? {
				let label = match target {
					Target::Helm | Target::Argo => "Имя источника mirror.sources.helm",
					Target::Debian | Target::Ubuntu => "Кодовое имя выпуска",
					Target::Apk => "Версия Alpine · например 3.24",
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
						"Сохранить полный текст с секретами в новый файл?"
					} else {
						"Сохранить в новый файл?"
					};
					if ui.confirm(
						message,
						&format!(
							"{}\n\n{}\nКоманды не выполняются. Файлы не заменяются.",
							output.path, output.preview
						),
					)? && let Some(path) = ui.input("Путь к новому файлу", "", false)?
					{
						match output.save(&env::current_dir()?.join(path)) {
							Ok(()) => ui.show(title, "Файл сохранён")?,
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
	ui.show("Сейчас → предлагается", &lines.join("\n"))
}

fn probe(ui: &mut Ui, clients: &[Client]) -> Result<()> {
	ui.status("Проверка выбранных адресов…")?;
	let checks = clients.iter().map(|c| async move {
		let result = match c.form.probe(c.tool).await {
			Ok(()) => "OK".to_owned(),
			Err(e) => e.to_string(),
		};
		format!("{} · {result}", c.tool.name())
	});
	let lines = ui.block_on(futures_util::future::join_all(checks));
	ui.show("Проверка адресов", &lines.join("\n"))
}
