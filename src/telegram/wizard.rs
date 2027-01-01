mod fields;
mod templates;
#[cfg(test)]
mod tests;

use super::Page;
use crate::config::fields::{Kind, choices, fields, kind, ssh_text};
use anyhow::{Result, ensure};
use fields::{available, empty, profile_path, ssh_conflict};
use noyalib::{DuplicateKeyPolicy, ParserConfig, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use templates::{TEMPLATES, Template};

pub(super) const MAX_BYTES: usize = 1 << 20;
const DEPTH: usize = 24;
const PER_PAGE: usize = 8;
const LIMIT: &str = "Изменение не сохранено. Максимум 1 МиБ и 24 уровня вложенности.";

pub(crate) fn parse(text: &str) -> Result<Value> {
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

fn public_name(item: &Value) -> Option<&str> {
	item.get("name")?.as_str().filter(|name| {
		(1..=64).contains(&name.len())
			&& name
				.bytes()
				.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
	})
}

fn label(path: &[&str], (key, value): (&str, &Value), index: usize) -> String {
	if key == "#" {
		if matches!(path, ["listeners" | "upstreams"])
			&& let Some(name) = public_name(value)
		{
			return format!("{} · {name}", index + 1);
		}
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

	pub(super) fn revision(&self) -> u64 {
		self.revision
	}

	pub(super) fn waiting(&self) -> bool {
		matches!(
			self.screen,
			Screen::Fill(_) | Screen::Add | Screen::Text | Screen::Yaml
		)
	}

	pub(super) fn cancel_input(&mut self) {
		if self.waiting() {
			self.screen = Screen::Browse;
			self.revision = next_revision();
		}
	}

	fn current(&self) -> (&Value, Vec<&str>, String) {
		let mut path = vec![];
		let mut title = String::from("Черновик");
		let mut value = &self.root;
		for &index in &self.path {
			let (key, next) = child(value, index);
			title.push_str(" › ");
			title.push_str(&label(&path, (key, next), index));
			// Для обычных массивов индекс не влияет на поля. Для входа и выхода схему задаёт type.
			if key == "#"
				&& matches!(
					path.as_slice(),
					["listeners" | "upstreams"]
						| [
							"management",
							"agent",
							"profiles",
							_,
							"listeners" | "upstreams"
						]
				) {
				path.push(next.get("type").and_then(Value::as_str).unwrap_or("#"));
			} else {
				path.push(key);
			}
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
			.filter(|key| available(&path, node, key))
			.collect()
	}

	fn options(&self, path: &[&str]) -> Vec<&str> {
		if matches!(path, [.., "via", "#"]) {
			let root = match path {
				["management", "agent", "profiles", name, ..] => {
					&self.root["management"]["agent"]["profiles"][*name]
				}
				_ => &self.root,
			};
			return root
				.get("upstreams")
				.and_then(Value::as_sequence)
				.into_iter()
				.flatten()
				.filter_map(public_name)
				.take(PER_PAGE)
				.collect();
		}
		choices(path).to_vec()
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
			Screen::Fill(form) => {
				let mut p = Page::new(form.prompt());
				buttons(&mut p, "a", form.options().into_iter().map(String::from));
				p
			}
			Screen::Add => {
				let mut p = Page::new(format!("{title}\nВыберите поле или введите его имя."));
				buttons(&mut p, "k", self.missing().into_iter().map(String::from));
				p
			}
			Screen::Text => Page::new(format!(
				"{title}\nВведите значение без кавычек YAML. При вводе через Telegram текст останется в чате."
			)),
			Screen::Yaml => Page::new(format!(
				"{title}\nОтправьте фрагмент YAML для замены этого поля целиком. Переменные окружения не раскрываются."
			)),
			Screen::Delete => Page::new(format!(
				"{title}\nУдалить из черновика вместе со всем содержимым?"
			))
			.row([("Удалить", "remove")]),
		};
		if self.waiting() || matches!(self.screen, Screen::Replace(_) | Screen::Delete) {
			page = page.row([("Отмена", "cancel")]);
		}
		page = page.back(
			if self.path.is_empty() && matches!(self.screen, Screen::Browse) {
				"config"
			} else {
				"back"
			},
		);
		for (_, key) in page.rows.iter_mut().flatten() {
			if key != "config" && key != "menu" && !key.starts_with("draft-") {
				*key = format!("w-{:x}-{key}", self.revision);
			}
		}
		page
	}

	fn browse(&self, node: &Value, path: &[&str], title: &str) -> Page {
		let mut p = Page::new(title);
		let root = path.is_empty();
		match profile_path(path) {
			["socks", "auth"] | ["listeners", "socks5", "auth"] => p.text.push_str("\nДля входа по паролю нужны username и password. Для доступа без пароля замените раздел целиком на {enabled: false}. При возврате к паролю удалите enabled или задайте true."),
			["dashboard", "auth"] => p.text.push_str("\nДля защиты панели достаточно password. С ним можно указать username. Для доступа без пароля удалите раздел auth целиком."),
			["upstreams", "ssh"] => p.text.push_str("\nУкажите privateKey (путь) или privateKeyContent (текст ключа). Для зашифрованного ключа добавьте privateKeyPassphrase. Для входа через SSH-агент удалите эти поля и включите agent. Проверка ключа сервера нужна в обоих случаях."),
			["upstreams", "ssh", "agent"] => p.text.push_str("\nИспользовать SSH-агент на машине, где работает Retriever? Для проверки соединения запустите Doctor."),
			["upstreams", "ssh", "privateKeyPassphrase"] => p.text.push_str("\nПарольная фраза закрытого ключа клиента. Фраза попадёт в экспорт YAML и при вводе через Telegram останется в чате."),
			[.., "turnRelay"] => p.text.push_str("\nУкажите address и auth для своего TURN или provider и meetingLink для приглашения. Для приглашения нужен встроенный адаптер площадки. В peer укажите IP и UDP-порт приёмника Retriever, в publicKey — его открытый ключ. При вводе через Telegram ссылка и закрытый ключ клиента останутся в чате."),
			["listeners", "turnServer"] => p.text.push_str("\nУкажите IP и порт службы в target. Поместите закрытый ключ приёмника в privateKeyContent, а открытый ключ клиента в publicKey."),
			["listeners", "telegramWeb"] => p.text.push_str("\nДля Telegram WEB нужны отдельный домен, публичный TCP 443 и TLS. Сайт виден всем. Выходы к ЦОДам задаются в via. Именные доступы действующего входа находятся в настройках."),
			["listeners", "telegramWeb", "keys", ..] => p.text.push_str("\nУ каждого ключа своё имя и секрет dd. Секреты попадут в экспорт YAML и при вводе через Telegram останутся в чате. Постоянные изменения вносятся в YAML."),
			["upstreams", _, "httpsRelay"] => p.text.push_str("\nУкажите адрес доверенного HTTPS-прокси в виде имя:порт. Поле ip заменяет только DNS, сертификат проверяется по имени из address. Через CONNECT идут только TCP-соединения."),
			[..,"via","#"] => p.text.push_str("\nВыберите выход или введите его имя."),
			_=>(),
		}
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
				(self.offset..end).map(|i| label(path, child(node, i), i)),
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
				self.options(path).into_iter().map(String::from),
			);
			let agent = matches!(profile_path(path), ["upstreams", "ssh", "agent"]);
			let text = ssh_text(profile_path(path));
			let generic = node.is_null()
				&& !agent
				&& !text
				&& !matches!(profile_path(path), ["listeners", "telegramWeb", ..])
				&& !matches!(path, [.., "auth", _] | [.., "via", "#"]);
			if !text && (node.is_bool() || kind(path) == Kind::Boolean || agent || generic) {
				p = p.row([("Да (true)", "yes"), ("Нет (false)", "no")]);
			}
			if generic && path.len() < DEPTH {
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
			.row([("Скачать YAML", "draft-download"), ("QR-код", "draft-qr")])
		} else {
			p.row([("Заменить YAML", "yaml"), ("Удалить", "delete")])
				.row([("К началу", "root")])
		}
	}

	fn back(&mut self) {
		self.offset = self.path.pop().unwrap_or_default() / PER_PAGE * PER_PAGE;
	}

	fn add(&mut self, key: &str) -> Page {
		let (node, mut path, _) = self.current();
		if profile_path(&path) == ["upstreams", "ssh"]
			&& let Some(message) = ssh_conflict(node, key)
		{
			return self.error(message);
		}
		if !available(&path, node, key) {
			if matches!(profile_path(&path), [.., "turnRelay"]) {
				return self.error("Выберите либо address и auth, либо provider и meetingLink.");
			}
			if matches!(profile_path(&path), ["upstreams", _]) {
				return self.error("Выберите один из вариантов подключения — httpsRelay или turnRelay. Оба несовместимы с Vision и REALITY.");
			}
			return self.error("Укажите либо host, либо port.");
		}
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
		let (_, path, _) = self.current();
		let path = profile_path(&path);
		if path == ["upstreams", "ssh", "agent"] {
			let Some(enabled) = value.as_bool() else {
				return self.error("Для agent нужно true или false.");
			};
			if enabled {
				let parent = self.path[..self.path.len() - 1]
					.iter()
					.fold(&self.root, |node, &i| child(node, i).1);
				if let Some(message) = ssh_conflict(parent, "agent") {
					return self.error(message);
				}
			}
		} else if ssh_text(path) && !value.is_string() {
			return self.error("Нужна строка. В YAML заключите её в кавычки.");
		}
		let old = std::mem::replace(self.current_mut(), value);
		if !fits(&self.root) {
			*self.current_mut() = old;
			return self.error(LIMIT);
		}
		self.offset = 0;
		self.screen = Screen::Browse;
		self.page()
	}

	fn complete(&mut self) -> Page {
		if let Screen::Fill(form) = &mut self.screen {
			match form.complete() {
				Ok(Some(value)) if fits(&value) => *self = Self::new(value),
				Ok(Some(_)) => {
					self.screen = Screen::Browse;
					return self.error(LIMIT);
				}
				Ok(None) => (),
				Err(_) => {
					form.previous();
					return self.error("Не удалось создать шаблон. Черновик не изменён.");
				}
			}
		}
		self.page()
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
					self.screen = Screen::Fill(Template::new(i));
					return self.complete();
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
			"back" => match screen {
				Screen::Browse => self.back(),
				Screen::Replace(_) => self.screen = Screen::Templates,
				Screen::Fill(mut form) => {
					self.screen = if form.previous() {
						Screen::Fill(form)
					} else {
						Screen::Templates
					};
				}
				_ => (),
			},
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
					b'a' if let Screen::Fill(form) = &screen => {
						let choice = form.options()[i];
						self.screen = screen;
						return self.input(choice);
					}
					b'v' => {
						let choice = self.options(&self.current().1)[i].to_owned();
						return self.replace(Value::String(choice));
					}
					b't' if self.root.as_mapping().is_some_and(|m| m.is_empty()) => {
						self.screen = Screen::Fill(Template::new(i));
						return self.complete();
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
				if let Err(error) = form.answer(text) {
					return self.error(error);
				}
				self.complete()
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
				let path = profile_path(&path);
				let new = if path == ["upstreams", "ssh", "agent"] {
					let Ok(enabled) = text.trim().parse::<bool>() else {
						return self.error("Для agent нужно true или false.");
					};
					Value::Bool(enabled)
				} else if !ssh_text(path) && (value.is_number() || kind(path) == Kind::Integer) {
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

#[cfg(target_os = "linux")]
pub struct Editor {
	wizard: Wizard,
	page: Page,
}

#[cfg(target_os = "linux")]
pub enum EntryMode {
	Text(bool),
	Yaml,
}

#[cfg(target_os = "linux")]
impl Editor {
	pub fn open(yaml: &str) -> Result<Self> {
		let value = parse(yaml)?;
		ensure!(value.is_mapping(), "Ожидается конфигурация YAML");
		let wizard = Wizard::new(value);
		let page = wizard.page();
		Ok(Self { wizard, page })
	}
	pub fn title(&self) -> &str {
		&self.page.text
	}
	fn options(&self) -> impl Iterator<Item = &(String, String)> {
		self.page
			.rows
			.iter()
			.flatten()
			.filter(|(_, key)| key.starts_with("w-"))
	}
	pub fn choices(&self) -> Vec<&str> {
		self.options().map(|(label, _)| label.as_str()).collect()
	}
	pub fn mode(&self) -> Option<EntryMode> {
		match &self.wizard.screen {
			Screen::Text => Some(EntryMode::Text(crate::fields::secret(
				&self.wizard.current().1,
			))),
			Screen::Yaml => Some(EntryMode::Yaml),
			Screen::Add => Some(EntryMode::Text(false)),
			Screen::Fill(t) if t.options().is_empty() => Some(EntryMode::Text(t.secret())),
			_ => None,
		}
	}
	pub fn select(&mut self, index: usize) {
		let key = self.options().nth(index).map(|(_, key)| key.clone());
		if let Some(key) = key {
			self.page = self.wizard.button(&key);
		}
	}
	pub fn back(&mut self) -> bool {
		if self.wizard.path.is_empty() && matches!(self.wizard.screen, Screen::Browse) {
			return false;
		}
		self.page = self
			.wizard
			.button(&format!("w-{:x}-back", self.wizard.revision));
		true
	}
	pub fn input(&mut self, text: &str) {
		self.page = self.wizard.input(text);
	}
	pub fn yaml(&self) -> Result<String> {
		Ok(noyalib::to_string(self.wizard.value())?)
	}
	pub fn root(&self) -> bool {
		self.wizard.path.is_empty() && matches!(self.wizard.screen, Screen::Browse)
	}
}
