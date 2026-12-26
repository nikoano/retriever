mod fields;
mod templates;
#[cfg(test)]
mod tests;

use super::Page;
use anyhow::{Result, ensure};
use fields::{boolean, choices, empty, fields, number};
use noyalib::{DuplicateKeyPolicy, ParserConfig, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use templates::{TEMPLATES, Template};

pub(super) const MAX_BYTES: usize = 1 << 20;
const DEPTH: usize = 24;
const PER_PAGE: usize = 8;
const LIMIT: &str = "Изменение не сохранено. Максимум 1 МиБ и 24 уровня вложенности.";

pub(super) fn parse(text: &str) -> Result<Value> {
	ensure!(text.len() <= MAX_BYTES, "YAML больше 1 МиБ");
	let config = ParserConfig::new()
		.max_document_length(MAX_BYTES)
		.max_total_scalar_bytes(MAX_BYTES)
		.max_nodes(65536)
		.max_depth(DEPTH)
		.max_documents(1)
		.duplicate_key_policy(DuplicateKeyPolicy::Error);
	let value = noyalib::from_str_with_config(text, &config)
		.map_err(|e| anyhow::anyhow!("Ошибка YAML, позиция {:?}", e.location()))?;
	ensure!(
		fits(&value),
		"Превышены ограничения YAML или используются теги"
	);
	Ok(value)
}

fn fits(root: &Value) -> bool {
	fn within_depth(v: &Value, depth: usize) -> bool {
		depth <= DEPTH
			&& match v {
				Value::Mapping(m) => m.values().all(|v| within_depth(v, depth + 1)),
				Value::Sequence(items) => items.iter().all(|v| within_depth(v, depth + 1)),
				Value::Tagged(_) => false,
				_ => true,
			}
	}
	within_depth(root, 0) && noyalib::to_string(root).is_ok_and(|s| s.len() <= MAX_BYTES)
}

enum Screen {
	Browse,
	Templates,
	Replace(usize),
	Fill(Template),
	Add,
	Text,
	Yaml,
	Delete,
}

pub(super) struct Wizard {
	root: Value,
	path: Vec<usize>,
	offset: usize,
	screen: Screen,
	revision: u64,
}

fn next_revision() -> u64 {
	static REVISION: AtomicU64 = AtomicU64::new(1);
	REVISION.fetch_add(1, Ordering::Relaxed)
}

fn child(value: &Value, index: usize) -> (&str, &Value) {
	match value {
		Value::Mapping(map) => {
			let (key, v) = map.get_index(index).unwrap();
			(key, v)
		}
		Value::Sequence(items) => ("#", &items[index]),
		_ => unreachable!(),
	}
}

fn label(path: &[&str], key: &str, index: usize) -> String {
	if key == "#" {
		format!("Элемент {}", index + 1)
	} else if fields(path).split_whitespace().any(|field| field == key) {
		key.into()
	} else {
		format!("Поле {}", index + 1)
	}
}

fn buttons(page: &mut Page, prefix: &str, items: impl Iterator<Item = String>) {
	let mut row = vec![];
	for (i, label) in items.enumerate() {
		row.push((label, format!("{prefix}{i}")));
		if row.len() == 2 {
			page.rows.push(std::mem::take(&mut row));
		}
	}
	if !row.is_empty() {
		page.rows.push(row);
	}
}

impl Wizard {
	pub(super) fn new(value: Value) -> Self {
		Self {
			root: value,
			path: vec![],
			offset: 0,
			screen: Screen::Browse,
			revision: next_revision(),
		}
	}

	pub(super) fn value(&self) -> &Value {
		&self.root
	}

	pub(super) fn waiting(&self) -> bool {
		matches!(
			self.screen,
			Screen::Fill(_) | Screen::Add | Screen::Text | Screen::Yaml
		)
	}

	fn current(&self) -> (&Value, Vec<&str>, String) {
		let mut path = vec![];
		let mut title = String::from("Черновик");
		let mut value = &self.root;
		for &index in &self.path {
			let (key, next) = child(value, index);
			title.push_str(" › ");
			title.push_str(&label(&path, key, index));
			path.push(key);
			value = next;
		}
		(value, path, title)
	}

	fn current_mut(&mut self) -> &mut Value {
		let mut node = &mut self.root;
		for &i in &self.path {
			node = match node {
				Value::Mapping(m) => m.get_index_mut(i).unwrap().1,
				Value::Sequence(s) => &mut s[i],
				_ => unreachable!(),
			};
		}
		node
	}

	fn missing(&self) -> Vec<&'static str> {
		let (node, path, _) = self.current();
		fields(&path)
			.split_whitespace()
			.filter(|key| node.get(*key).is_none())
			.collect()
	}

	pub(super) fn page(&self) -> Page {
		let (node, path, title) = self.current();
		let mut page = match &self.screen {
			Screen::Browse => self.browse(node, &path, &title),
			Screen::Templates => {
				let mut p = Page::new("Выберите шаблон. Мастер запросит его параметры по очереди.");
				buttons(&mut p, "t", TEMPLATES.iter().map(|t| t.0.into()));
				p
			}
			Screen::Replace(i) => Page::new(format!(
				"Заменить весь черновик шаблоном «{}»? Действующая конфигурация сохранится.",
				TEMPLATES[*i].0
			))
			.row([("Заменить черновик", "replace")]),
			Screen::Fill(form) => Page::new(form.prompt()),
			Screen::Add => {
				let mut p = Page::new(format!("{title}\nВыберите поле или введите его имя."));
				buttons(&mut p, "k", self.missing().into_iter().map(String::from));
				p
			}
			Screen::Text => Page::new(format!(
				"{title}\nВведите значение без кавычек YAML. Текст останется в чате Telegram."
			)),
			Screen::Yaml => Page::new(format!(
				"{title}\nОтправьте фрагмент YAML для замены этого поля целиком. Переменные окружения не раскрываются."
			)),
			Screen::Delete => Page::new(format!(
				"{title}\nУдалить из черновика вместе со всем содержимым?"
			))
			.row([("Удалить", "remove")]),
		};
		if !matches!(self.screen, Screen::Browse) {
			page = page.row([("Отмена", "cancel")]);
		}
		for (_, key) in page.rows.iter_mut().flatten() {
			if key != "config" && !key.starts_with("draft-") {
				*key = format!("w-{:x}-{key}", self.revision);
			}
		}
		page
	}

	fn browse(&self, node: &Value, path: &[&str], title: &str) -> Page {
		let mut p = Page::new(title);
		let root = path.is_empty();
		if root {
			p = p.row([("Шаблоны", "templates"), ("Импорт YAML", "draft-import")]);
		}
		if node.is_mapping() || node.is_sequence() {
			let len = node
				.as_mapping()
				.map_or_else(|| node.as_sequence().unwrap().len(), |m| m.len());
			let end = (self.offset + PER_PAGE).min(len);
			buttons(
				&mut p,
				"i",
				(self.offset..end).map(|i| label(path, child(node, i).0, i)),
			);
			if len > PER_PAGE {
				p.text
					.push_str(&format!("\n{}–{} из {len}", self.offset + 1, end));
				if self.offset != 0 {
					p = p.row([("← Предыдущие", "prev")]);
				}
				if end < len {
					p = p.row([("Следующие →", "next")]);
				}
			}
			if path.len() < DEPTH {
				p = if node.is_mapping() {
					p.row([("＋ Поле", "field")])
				} else {
					p.row([("＋ Элемент", "append")])
				};
			}
		} else {
			buttons(
				&mut p,
				"v",
				choices(path).split_whitespace().map(String::from),
			);
			if node.is_bool() || boolean(path) || node.is_null() {
				p = p.row([("Да (true)", "yes"), ("Нет (false)", "no")]);
			}
			if node.is_null() && path.len() < DEPTH {
				p = p.row([("Раздел", "object"), ("Список", "list")]);
			}
			p = p.row([("Ввести значение", "text")]);
		}
		if root {
			p.row([
				("Проверить", "draft-check"),
				("Doctor", "draft-doctor"),
				("Применить", "draft-apply"),
			])
			.row([
				("Скачать YAML", "draft-download"),
				("Конфигурации", "config"),
			])
		} else {
			p.row([("Заменить YAML", "yaml"), ("Удалить", "delete")])
				.row([("← Назад", "back"), ("К началу", "root")])
		}
	}

	fn back(&mut self) {
		self.offset = self.path.pop().unwrap_or_default() / PER_PAGE * PER_PAGE;
	}

	fn add(&mut self, key: &str) -> Page {
		let (_, mut path, _) = self.current();
		path.push(key);
		let new = empty(&path);
		let index = match self.current_mut() {
			Value::Mapping(map) => {
				map.insert(key, new);
				map.len() - 1
			}
			Value::Sequence(items) => {
				items.push(new);
				items.len() - 1
			}
			_ => unreachable!(),
		};
		if !fits(&self.root) {
			match self.current_mut() {
				Value::Mapping(m) => {
					m.remove(key);
				}
				Value::Sequence(s) => {
					s.pop();
				}
				_ => unreachable!(),
			}
			return self.error(LIMIT);
		}
		self.path.push(index);
		self.offset = 0;
		self.screen = Screen::Browse;
		self.page()
	}

	fn replace(&mut self, value: Value) -> Page {
		let old = std::mem::replace(self.current_mut(), value);
		if !fits(&self.root) {
			*self.current_mut() = old;
			return self.error(LIMIT);
		}
		self.offset = 0;
		self.screen = Screen::Browse;
		self.page()
	}

	fn form(&mut self, form: Template) {
		if let Some(value) = form.complete() {
			*self = Self::new(value);
		} else {
			self.screen = Screen::Fill(form);
		}
	}

	pub(super) fn button(&mut self, key: &str) -> Page {
		let page = self.page();
		let Some(cmd) = key
			.strip_prefix(&format!("w-{:x}-", self.revision))
			.filter(|_| page.rows.iter().flatten().any(|(_, k)| k == key))
		else {
			return page;
		};
		self.revision = next_revision();
		let screen = std::mem::replace(&mut self.screen, Screen::Browse);
		match cmd {
			"templates" => self.screen = Screen::Templates,
			"replace" => {
				if let Screen::Replace(i) = screen {
					self.form(Template::new(i));
				}
			}
			"field" => self.screen = Screen::Add,
			"append" => return self.add("#"),
			"text" => self.screen = Screen::Text,
			"yaml" => self.screen = Screen::Yaml,
			"delete" => self.screen = Screen::Delete,
			"remove" => {
				let i = self.path.pop().unwrap();
				self.offset = 0;
				match self.current_mut() {
					Value::Mapping(map) => {
						let name = map.get_index(i).unwrap().0.clone();
						map.remove(&name);
					}
					Value::Sequence(s) => {
						s.remove(i);
					}
					_ => unreachable!(),
				}
			}
			"yes" | "no" => return self.replace(Value::Bool(cmd == "yes")),
			"list" => return self.replace(Value::Sequence(vec![])),
			"object" => return self.replace(Value::Mapping(Default::default())),
			"next" => self.offset += PER_PAGE,
			"prev" => self.offset -= PER_PAGE,
			"back" => self.back(),
			"root" => {
				self.path.clear();
				self.offset = 0;
			}
			"cancel" => (),
			_ => {
				let i = cmd[1..].parse::<usize>().unwrap();
				match cmd.as_bytes()[0] {
					b'i' => {
						self.path.push(self.offset + i);
						self.offset = 0;
					}
					b'k' => return self.add(self.missing()[i]),
					b'v' => {
						let choice = choices(&self.current().1)
							.split_whitespace()
							.nth(i)
							.unwrap();
						return self.replace(Value::String(choice.to_owned()));
					}
					b't' if self.root.as_mapping().is_some_and(|m| m.is_empty()) => {
						self.form(Template::new(i))
					}
					b't' => self.screen = Screen::Replace(i),
					_ => unreachable!(),
				}
			}
		}
		self.page()
	}

	pub(super) fn input(&mut self, text: &str) -> Page {
		self.revision = next_revision();
		if text.is_empty() || text.len() > MAX_BYTES {
			return self.error("Нужно непустое сообщение до 1 МиБ.");
		}
		match &mut self.screen {
			Screen::Fill(form) => {
				form.answer(text);
				if let Some(value) = form.complete() {
					if !fits(&value) {
						self.screen = Screen::Browse;
						return self.error(LIMIT);
					}
					*self = Self::new(value);
				}
				self.page()
			}
			Screen::Add => {
				let key = text.trim();
				if key.is_empty()
					|| key.len() > 128
					|| key.chars().any(char::is_control)
					|| self.current().0.get(key).is_some()
				{
					return self.error("Нужно новое имя поля длиной до 128 байт.");
				}
				self.add(key)
			}
			Screen::Text => {
				let (value, path, _) = self.current();
				let new = if value.is_number() || number(&path) {
					let Ok(n) = text.trim().parse::<u64>() else {
						return self.error("Нужно целое неотрицательное число.");
					};
					Value::from(n)
				} else {
					Value::String(text.to_owned())
				};
				self.replace(new)
			}
			Screen::Yaml => {
				let Ok(value) = parse(text) else {
					return self.error("Не удалось разобрать фрагмент YAML.");
				};
				self.replace(value)
			}
			_ => self.page(),
		}
	}

	fn error(&self, message: &str) -> Page {
		let mut p = self.page();
		p.text = format!("{message}\n{}", p.text);
		p
	}
}
