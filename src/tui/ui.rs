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
		f.write_str("Действие отменено")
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

pub(super) fn page(frame: &mut Frame, title: &str, keys: &str) -> Rect {
	let [heading, content, help] =
		Layout::vertical([Length(1), Min(1), Length(1)]).areas(frame.area());
	let header = Line::from(vec![
		" Retriever ".black().on_cyan().bold(),
		format!(" {}  ", env!("CARGO_PKG_VERSION")).dark_gray(),
		title.replace(['\n', '\r'], "  ").bold(),
	]);
	frame.render_widget(header, heading);
	let block = Block::bordered().border_style(Color::DarkGray);
	let inner = block.inner(content);
	frame.render_widget(block, content);
	frame.render_widget(Line::from(format!(" {keys}")).cyan(), help);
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
			"Для мастера нужен интерактивный терминал (TTY)"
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
					format!("Не удалось открыть {editor:?}. В EDITOR нужен путь к программе")
				})?;
			ensure!(result.success(), "Редактор завершился с ошибкой");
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
			let rect = page(frame, "Выполняется", "");
			frame.render_widget(Paragraph::new(message).wrap(Wrap { trim: false }), rect);
		})
	}

	pub(super) fn error(&mut self, error: anyhow::Error) -> Result<()> {
		if error.is::<Cancelled>() {
			return Err(error);
		}
		self.show("Ошибка", &format!("{error:#}"))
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
			"Размер списка не совпадает с числом отметок"
		);
		Ok(self
			.list(title, "", items, 0, Some(checked), None)?
			.is_some())
	}

	pub(super) fn trial_menu(&mut self, seconds: u64) -> Result<Option<usize>> {
		self.list(
			"До автоотката",
			"",
			&["Оставить до перезапуска", "Откатить сейчас"],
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
			self.show(title, "Список пуст")?;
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
						"Таймер истёк",
						"Проверьте результат возврата в разделе управления процессом.",
					)?;
					return Ok(None);
				}
				timer = format!("{title} · {} с", left.as_secs() + 1);
				&timer
			} else {
				title
			};
			state.select(Some(at));
			self.draw(|frame| {
				let toggle = if checked.is_some() {
					"Пробел выбор   "
				} else {
					""
				};
				let help = format!(
					"↑↓ {}/{}   {toggle}Enter далее   → подробнее   Esc назад",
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
			"Y / Д подтвердить   N / Esc отменить   ↑↓ PgUp PgDn"
		} else {
			"Enter / Esc назад   ↑↓ PgUp PgDn прокрутка"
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

	pub(super) fn input(
		&mut self,
		title: &str,
		value: &str,
		secret: bool,
	) -> Result<Option<String>> {
		let mut text = value.to_owned();
		let mut at = text.len();
		loop {
			self.draw(|frame| {
				let area = page(
					frame,
					"Ввод",
					"Enter принять   Esc назад   Ctrl+U очистить   ← → курсор",
				);
				let prompt = Paragraph::new(title).wrap(Wrap { trim: false });
				let n = prompt
					.line_count(area.width)
					.min(area.height.saturating_sub(1) as usize);
				let [label, field] = Layout::vertical([Length(n as u16), Min(1)]).areas(area);
				frame.render_widget(prompt, label);
				let display = |s: &str| {
					if secret {
						"•".repeat(s.chars().count())
					} else {
						s.to_string()
					}
				};
				let left = display(&text[..at]).width();
				let width = usize::from(field.width.saturating_sub(1));
				let offset = left.saturating_sub(width);
				frame.render_widget(
					Paragraph::new(display(&text))
						.cyan()
						.scroll((0, offset as u16)),
					field,
				);
				if !field.is_empty() {
					frame.set_cursor_position((field.x + left.min(width) as u16, field.y));
				}
			})?;
			let Some(event) = self.event(None)? else {
				continue;
			};
			let key = match event {
				Event::Paste(paste) => {
					let pasted: String = paste.chars().filter(|ch| !ch.is_control()).collect();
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
				KeyCode::Enter => return Ok(Some(text)),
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
