use anyhow::{Context, Result, ensure};
use crossterm::{
	cursor::Show,
	event::{
		self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEvent, KeyEventKind,
		KeyModifiers,
	},
	execute,
	terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{
	Frame, Terminal,
	backend::CrosstermBackend,
	layout::{Constraint::*, Layout, Rect},
	style::{Color, Stylize},
	text::Line,
	widgets::{Block, List, ListItem, ListState, Paragraph, Wrap},
};
use retriever_core::{language::t, tr};
use std::{
	env, fmt, fs,
	future::Future,
	io::{self, IsTerminal, Write},
	process::Command,
	time::Duration,
};
use unicode_width::UnicodeWidthStr;

#[derive(Debug)]
pub(super) struct Cancelled;
impl fmt::Display for Cancelled {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str(t("Действие отменено", "Action cancelled", "操作已取消"))
	}
}
impl std::error::Error for Cancelled {}

pub(super) struct Ui {
	terminal: Terminal<CrosstermBackend<io::Stdout>>,
	pub(super) runtime: tokio::runtime::Runtime,
}

fn leave() {
	let _ = execute!(
		io::stdout(),
		DisableBracketedPaste,
		Show,
		LeaveAlternateScreen
	);
	let _ = disable_raw_mode();
}

impl Drop for Ui {
	fn drop(&mut self) {
		leave();
	}
}

// Для CJK длина в символах отличается от ширины столбца терминала.
pub(super) fn column(text: &str, width: usize) -> String {
	let padding = width.saturating_sub(text.width());
	format!("{text}{:padding$}", "")
}

pub(super) fn page(frame: &mut Frame, title: &str, keys: &str) -> Rect {
	let hints = Paragraph::new(format!(" {keys}"))
		.cyan()
		.wrap(Wrap { trim: false });
	let lines = hints.line_count(frame.area().width).clamp(1, 2) as u16;
	let [heading, content, help] =
		Layout::vertical([Length(1), Min(1), Length(lines)]).areas(frame.area());
	let header = Line::from(vec![
		" Retriever ".black().on_cyan().bold(),
		format!(" {}  ", env!("CARGO_PKG_VERSION")).dark_gray(),
		title.replace(['\n', '\r'], "  ").bold(),
	]);
	frame.render_widget(header, heading);
	let block = Block::bordered().border_style(Color::DarkGray);
	let inner = block.inner(content);
	frame.render_widget(block, content);
	frame.render_widget(hints, help);
	inner
}

pub(super) fn moved(code: KeyCode, at: usize, last: usize, step: usize) -> usize {
	match code {
		KeyCode::Up | KeyCode::Char('k') => at.saturating_sub(1),
		KeyCode::Down | KeyCode::Char('j') => (at + 1).min(last),
		KeyCode::Home => 0,
		KeyCode::End => last,
		KeyCode::PageUp => at.saturating_sub(step),
		KeyCode::PageDown => (at + step).min(last),
		_ => at,
	}
}

impl Ui {
	pub(super) fn new() -> Result<Self> {
		ensure!(
			io::stdin().is_terminal() && io::stdout().is_terminal(),
			t(
				"Для мастера нужен интерактивный терминал (TTY)",
				"Setup requires an interactive terminal (TTY)",
				"配置向导需要交互式终端 (TTY)"
			)
		);
		let mut ui = Self {
			terminal: Terminal::new(CrosstermBackend::new(io::stdout()))?,
			runtime: tokio::runtime::Runtime::new()?,
		};
		ui.enter()?;
		Ok(ui)
	}

	fn enter(&mut self) -> Result<()> {
		enable_raw_mode()?;
		execute!(io::stdout(), EnterAlternateScreen, EnableBracketedPaste)?;
		// clear() запрашивает позицию курсора. Некоторые PTY не отвечают на этот запрос.
		self.terminal.resize(self.terminal.size()?.into())?;
		Ok(())
	}

	pub(super) fn outside<T>(&mut self, f: impl FnOnce() -> Result<T>) -> Result<T> {
		leave();
		let result = f();
		self.enter()?;
		result
	}

	pub(super) fn edit(&mut self, text: &str) -> Result<String> {
		let mut tmp = tempfile::Builder::new().suffix(".yaml").tempfile()?;
		tmp.write_all(text.as_bytes())?;
		let editor = env::var_os("EDITOR")
			.filter(|v| !v.is_empty())
			.unwrap_or_else(|| "vi".into());
		self.outside(|| {
			let result = Command::new(&editor)
				.arg(tmp.path())
				.status()
				.with_context(|| {
					tr!(
						"Не удалось открыть {editor:?}. В EDITOR нужен путь к программе",
						"Could not open {editor:?}. Set EDITOR to an executable path",
						"无法打开 {editor:?}。请将 EDITOR 设为可执行文件的路径"
					)
				})?;
			ensure!(
				result.success(),
				t(
					"Редактор завершился с ошибкой",
					"Editor exited with an error",
					"编辑器异常退出"
				)
			);
			Ok(fs::read_to_string(tmp.path())?)
		})
	}

	pub(super) fn block_on<T>(&self, future: impl Future<Output = T>) -> T {
		self.runtime.block_on(future)
	}

	pub(super) fn draw(&mut self, f: impl FnOnce(&mut Frame)) -> Result<()> {
		self.terminal.draw(f)?;
		Ok(())
	}

	fn event(&self, timeout: Option<Duration>) -> Result<Option<Event>> {
		if let Some(wait) = timeout
			&& !event::poll(wait)?
		{
			return Ok(None);
		}
		match event::read()? {
			Event::Key(k) if k.kind == KeyEventKind::Release => Ok(None),
			Event::Key(k)
				if k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL) =>
			{
				Err(Cancelled.into())
			}
			e => Ok(Some(e)),
		}
	}

	pub(super) fn key(&self, timeout: Option<Duration>) -> Result<Option<KeyEvent>> {
		Ok(match self.event(timeout)? {
			Some(Event::Key(key)) => Some(key),
			_ => None,
		})
	}

	pub(super) fn status(&mut self, message: &str) -> Result<()> {
		self.draw(|frame| {
			let rect = page(frame, t("Выполняется", "In progress", "正在执行"), "");
			frame.render_widget(Paragraph::new(message).wrap(Wrap { trim: false }), rect);
		})
	}

	pub(super) fn error(&mut self, error: anyhow::Error) -> Result<()> {
		if error.is::<Cancelled>() {
			return Err(error);
		}
		self.show(t("Ошибка", "Error", "错误"), &format!("{error:#}"))
	}

	pub(super) fn menu(
		&mut self,
		title: &str,
		items: &[impl AsRef<str>],
		selected: usize,
	) -> Result<Option<usize>> {
		self.list(title, "", items, selected, None, None)
	}

	pub(super) fn detail_menu(
		&mut self,
		title: &str,
		details: &str,
		items: &[impl AsRef<str>],
		selected: usize,
	) -> Result<Option<usize>> {
		self.list(title, details, items, selected, None, None)
	}

	pub(super) fn select(
		&mut self,
		title: &str,
		items: &[impl AsRef<str>],
		checked: &mut [bool],
	) -> Result<bool> {
		ensure!(
			items.len() == checked.len(),
			t(
				"Размер списка не совпадает с числом отметок",
				"List length does not match the number of checkboxes",
				"列表长度与复选框数量不符"
			)
		);
		Ok(self
			.list(title, "", items, 0, Some(checked), None)?
			.is_some())
	}

	pub(super) fn trial_menu(&mut self, seconds: u64) -> Result<Option<usize>> {
		self.list(
			t(
				"До автоотката",
				"Time to automatic rollback",
				"自动回滚倒计时",
			),
			"",
			&[
				t(
					"Оставить до перезапуска",
					"Keep until restart",
					"保留到重启",
				),
				t("Откатить сейчас", "Roll back now", "立即回滚"),
			],
			0,
			None,
			Some(Duration::from_secs(seconds)),
		)
	}

	fn list(
		&mut self,
		title: &str,
		details: &str,
		items: &[impl AsRef<str>],
		selected: usize,
		mut checked: Option<&mut [bool]>,
		countdown: Option<Duration>,
	) -> Result<Option<usize>> {
		if items.is_empty() {
			self.show(title, t("Список пуст", "Empty list", "列表为空"))?;
			return Ok(None);
		}
		let last = items.len() - 1;
		let mut at = selected.min(last);
		let mut state = ListState::default();
		let mut step = 1;
		let opened = std::time::Instant::now();
		loop {
			let timer;
			let title = if let Some(limit) = countdown {
				let left = limit.saturating_sub(opened.elapsed());
				if left.is_zero() {
					self.show(
						t("Таймер истёк", "Timer expired", "倒计时结束"),
						t(
							"Проверьте результат возврата в разделе управления процессом.",
							"Check the rollback result under Process and agent management.",
							"请在“进程与 Agent 管理”中查看回滚结果。",
						),
					)?;
					return Ok(None);
				}
				timer = tr!(
					"{title} · {} с",
					"{title} · {} s",
					"{title} · {} 秒",
					left.as_secs() + 1
				);
				&timer
			} else {
				title
			};
			state.select(Some(at));
			self.draw(|frame| {
				let toggle = if checked.is_some() {
					t("Пробел выбор   ", "Space select   ", "空格 选择   ")
				} else {
					""
				};
				let help = tr!(
					"↑↓ {}/{}   {toggle}Enter далее   → подробнее   Esc назад",
					"↑↓ {}/{}   {toggle}Enter next   → details   Esc back",
					"↑↓ {}/{}   {toggle}Enter 下一步   → 详情   Esc 返回",
					at + 1,
					items.len()
				);
				let mut rect = page(frame, title, &help);
				if !details.is_empty() && rect.height > 3 {
					let text = Paragraph::new(details).wrap(Wrap { trim: false });
					let lines = text
						.line_count(rect.width)
						.min(usize::from(rect.height - 2));
					let [info, _, list] =
						Layout::vertical([Length(lines as u16), Length(1), Min(1)]).areas(rect);
					frame.render_widget(text, info);
					rect = list;
				}
				step = usize::from(rect.height.saturating_sub(1).max(1));
				let rows = items.iter().enumerate().map(|(i, item)| {
					let prefix = match &checked {
						Some(flags) if flags[i] => "[✓] ",
						Some(_) => "[ ] ",
						None => "",
					};
					ListItem::new(format!("{prefix}{}", item.as_ref()))
				});
				let list = List::new(rows)
					.highlight_symbol(" ❯ ")
					.highlight_style(ratatui::style::Style::new().black().on_cyan().bold());
				frame.render_stateful_widget(list, rect, &mut state);
			})?;
			let Some(key) = self.key(countdown.map(|_| Duration::from_secs(1)))? else {
				continue;
			};
			match key.code {
				KeyCode::Enter => return Ok(Some(at)),
				KeyCode::Right => self.show(title, items[at].as_ref())?,
				KeyCode::Esc | KeyCode::Char('q') => return Ok(None),
				KeyCode::Char(' ') if let Some(flags) = &mut checked => flags[at] = !flags[at],
				code => at = moved(code, at, last, step),
			}
		}
	}

	pub(super) fn show(&mut self, title: &str, text: &str) -> Result<()> {
		self.read(title, text, false).map(|_| ())
	}

	pub(super) fn confirm(&mut self, title: &str, details: &str) -> Result<bool> {
		self.read(title, details, true)
	}

	fn read(&mut self, title: &str, text: &str, confirm: bool) -> Result<bool> {
		let keys = if confirm {
			t(
				"Y / Д подтвердить   N / Esc отменить   ↑↓ PgUp PgDn",
				"Y confirm   N / Esc cancel   ↑↓ PgUp PgDn",
				"Y 确认   N / Esc 取消   ↑↓ PgUp PgDn",
			)
		} else {
			t(
				"Enter / Esc назад   ↑↓ PgUp PgDn прокрутка",
				"Enter / Esc back   ↑↓ PgUp PgDn scroll",
				"Enter / Esc 返回   ↑↓ PgUp PgDn 滚动",
			)
		};
		let (mut top, mut last, mut step) = (0, 0, 1);
		let text = text.replace('\t', "    ");
		let paragraph = Paragraph::new(text).wrap(Wrap { trim: false });
		loop {
			self.draw(|frame| {
				let rect = page(frame, title, keys);
				let lines = paragraph.line_count(rect.width);
				step = usize::from(rect.height.max(1));
				last = lines.saturating_sub(step).min(u16::MAX as usize);
				top = top.min(last);
				frame.render_widget(paragraph.clone().scroll((top as u16, 0)), rect);
			})?;
			let Some(key) = self.key(None)? else { continue };
			match key.code {
				KeyCode::Esc | KeyCode::Char('q' | 'n' | 'N' | 'н' | 'Н') => return Ok(false),
				KeyCode::Enter if !confirm => return Ok(true),
				KeyCode::Char('y' | 'Y' | 'д' | 'Д') if confirm => return Ok(true),
				code => top = moved(code, top, last, step),
			}
		}
	}

	pub(super) fn path(
		&mut self,
		title: &str,
		current: &str,
		directory: bool,
	) -> Result<Option<String>> {
		let options = [
			if directory {
				t("Выбрать каталог", "Choose directory", "选择目录")
			} else {
				t("Выбрать файл", "Choose file", "选择文件")
			},
			t("Ввести путь", "Enter path", "输入路径"),
		];
		let (label, hint) = title.split_once('\n').unwrap_or((title, ""));
		match self.detail_menu(label, hint, &options, 0)? {
			Some(0) => self.browse(current, directory),
			Some(_) => self.edit_input(title, current, false, true),
			None => Ok(None),
		}
	}

	pub(super) fn save_path(&mut self) -> Result<Option<String>> {
		let title = t("Путь к новому файлу", "New file path", "新文件路径");
		let choices = [
			t("Выбрать каталог", "Choose directory", "选择目录"),
			t("Ввести путь", "Enter path", "输入路径"),
		];
		let base = match self.menu(title, &choices, 0)? {
			Some(0) => match self.browse("", true)? {
				Some(dir) => format!("{}/", dir.trim_end_matches('/')),
				None => return Ok(None),
			},
			Some(_) => String::new(),
			None => return Ok(None),
		};
		self.input(title, &base, false)
	}

	fn browse(&mut self, current: &str, directory: bool) -> Result<Option<String>> {
		let mut dir = env::current_dir()?.join(current);
		while !dir.is_dir() && dir.pop() {}
		let mut filter = String::new();
		loop {
			let mut entries = fs::read_dir(&dir)?
				.filter_map(Result::ok)
				.filter_map(|entry| {
					let name = entry.file_name().into_string().ok()?;
					if name.chars().any(char::is_control) {
						return None;
					}
					let path = entry.path();
					if path.is_dir() {
						Some((false, name))
					} else if !directory && path.is_file() {
						Some((true, name))
					} else {
						None
					}
				})
				.collect::<Vec<_>>();
			entries.sort_unstable();
			let mut index = 0;
			let mut state = ListState::default();
			let mut step = 1;
			let names = entries
				.into_iter()
				.map(|(file, name)| if file { name } else { format!("{name}/") })
				.collect::<Vec<_>>();
			let mut filtered = vec!["../"];
			if directory {
				filtered.push("./");
			}
			let fixed = filtered.len();
			filtered.extend(names.iter().map(String::as_str));
			loop {
				let title = if filter.is_empty() {
					dir.display().to_string()
				} else {
					format!("{} · /{filter}", dir.display())
				};
				state.select(Some(index));
				self.draw(|frame| {
					let area = page(
						frame,
						&title,
						t(
							"↑↓ выбор   Enter открыть   Backspace вверх   / поиск   Esc назад",
							"↑↓ select   Enter open   Backspace up   / search   Esc back",
							"↑↓ 选择   Enter 打开   Backspace 上级   / 搜索   Esc 返回",
						),
					);
					step = usize::from(area.height.saturating_sub(1).max(1));
					let list = List::new(filtered.iter().copied().map(ListItem::new))
						.highlight_symbol(" ❯ ")
						.highlight_style(ratatui::style::Style::new().black().on_cyan().bold());
					frame.render_stateful_widget(list, area, &mut state);
				})?;
				let Some(key) = self.key(None)? else { continue };
				match key.code {
					KeyCode::Esc | KeyCode::Char('q') => return Ok(None),
					KeyCode::Char('/') => {
						if let Some(query) = self.input(
							t("Поиск по имени", "Search by name", "按名称搜索"),
							&filter,
							false,
						)? {
							filter = query.to_lowercase();
							filtered.truncate(fixed);
							filtered.extend(
								names
									.iter()
									.map(String::as_str)
									.filter(|name| name.to_lowercase().contains(&filter)),
							);
							index = if !filter.is_empty() && filtered.len() > fixed {
								fixed
							} else {
								0
							};
						}
					}
					KeyCode::Backspace | KeyCode::Enter
						if key.code == KeyCode::Backspace || index == 0 =>
					{
						dir.pop();
						break;
					}
					KeyCode::Enter => {
						let next = dir.join(filtered[index].trim_end_matches('/'));
						if directory && index == 1 {
							return Ok(Some(dir.display().to_string()));
						}
						if next.is_dir() {
							if let Err(e) = fs::read_dir(&next) {
								self.error(e.into())?;
								continue;
							}
							dir = next;
							break;
						}
						if !directory && next.is_file() {
							return Ok(Some(next.display().to_string()));
						}
					}
					code => index = moved(code, index, filtered.len() - 1, step),
				}
			}
			filter.clear();
		}
	}

	pub(super) fn input(
		&mut self,
		title: &str,
		value: &str,
		multiline: bool,
	) -> Result<Option<String>> {
		self.edit_input(title, value, multiline, false)
	}

	fn edit_input(
		&mut self,
		title: &str,
		value: &str,
		multiline: bool,
		path: bool,
	) -> Result<Option<String>> {
		let mut text = value.to_owned();
		let mut at = text.len();
		loop {
			self.draw(|frame| {
				let area = page(
					frame,
					t("Ввод", "Input", "输入"),
					t(
						"Enter принять   Esc назад   Ctrl+U очистить   ← → курсор",
						"Enter accept   Esc back   Ctrl+U clear   ← → move cursor",
						"Enter 确认   Esc 返回   Ctrl+U 清空   ← → 移动光标",
					),
				);
				let prompt = Paragraph::new(title).wrap(Wrap { trim: false });
				let n = prompt
					.line_count(area.width)
					.min(area.height.saturating_sub(1) as usize);
				let [label, field] = Layout::vertical([Length(n as u16), Min(1)]).areas(area);
				frame.render_widget(prompt, label);
				let line = &text[..at];
				let left = line.rsplit('\n').next().unwrap_or("").width();
				let row = line.matches('\n').count();
				let x = left.saturating_sub(usize::from(field.width.saturating_sub(1)));
				let y = row.saturating_sub(usize::from(field.height.saturating_sub(1)));
				frame.render_widget(
					Paragraph::new(text.as_str())
						.cyan()
						.scroll((y as u16, x as u16)),
					field,
				);
				if !field.is_empty() {
					frame.set_cursor_position((
						field.x + (left - x) as u16,
						field.y + (row - y) as u16,
					));
				}
			})?;
			let Some(event) = self.event(None)? else {
				continue;
			};
			let key = match event {
				Event::Paste(paste) => {
					if path && let Err(e) = crate::wizard::check_path(&paste) {
						self.error(e)?;
						continue;
					}
					let pasted: String = paste
						.replace("\r\n", "\n")
						.replace('\r', "\n")
						.chars()
						.filter(|ch| !ch.is_control() || (multiline && matches!(ch, '\n' | '\t')))
						.collect();
					text.insert_str(at, &pasted);
					at += pasted.len();
					continue;
				}
				Event::Key(key) => key,
				_ => continue,
			};
			let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
			let prev = text[..at]
				.char_indices()
				.next_back()
				.map(|(i, _)| i)
				.unwrap_or(0);
			match key.code {
				KeyCode::Esc => return Ok(None),
				KeyCode::Enter => {
					if path && let Err(e) = crate::wizard::check_path(&text) {
						self.error(e)?;
						continue;
					}
					return Ok(Some(text));
				}
				KeyCode::Char('n') if ctrl && multiline => {
					text.insert(at, '\n');
					at += 1;
				}
				KeyCode::Up | KeyCode::Down if multiline => {
					let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
					let col = text[start..at].chars().count();
					let next = if key.code == KeyCode::Up {
						if start == 0 {
							continue;
						}
						text[..start - 1].rfind('\n').map_or(0, |i| i + 1)
					} else {
						let Some(i) = text[at..].find('\n') else {
							continue;
						};
						at + i + 1
					};
					at = next
						+ text[next..]
							.split('\n')
							.next()
							.unwrap()
							.chars()
							.take(col)
							.map(char::len_utf8)
							.sum::<usize>();
				}
				KeyCode::Char('u') if ctrl => {
					text.clear();
					at = 0;
				}
				KeyCode::Char(ch) if !ctrl && !ch.is_control() => {
					text.insert(at, ch);
					at += ch.len_utf8();
				}
				KeyCode::Backspace => {
					text.replace_range(prev..at, "");
					at = prev;
				}
				KeyCode::Delete if at < text.len() => {
					text.remove(at);
				}
				KeyCode::Left => at = prev,
				KeyCode::Right if let Some(ch) = text[at..].chars().next() => at += ch.len_utf8(),
				KeyCode::Home => at = 0,
				KeyCode::End => at = text.len(),
				_ => {}
			}
		}
	}
}
