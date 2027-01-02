use crate::{language::t, tr};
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
fn limit() -> &'static str {
	t(
		"Изменение не сохранено. Максимум 1 МиБ и 24 уровня вложенности.",
		"Change not saved. Limit of 1 MiB and 24 nesting levels.",
		"更改未保存。最大 1 MiB，嵌套深度不超过 24 层。",
	)
}

pub(crate) fn parse(text: &str) -> Result<Value> {
	ensure!(
		text.len() <= MAX_BYTES,
		t("YAML больше 1 МиБ", "YAML exceeds 1 MiB", "YAML 超过 1 MiB")
	);
	let config = ParserConfig::new()
		.max_document_length(MAX_BYTES)
		.max_total_scalar_bytes(MAX_BYTES)
		.max_nodes(65536)
		.max_depth(DEPTH)
		.max_documents(1)
		.duplicate_key_policy(DuplicateKeyPolicy::Error);
	let value = noyalib::from_str_with_config(text, &config).map_err(|e| {
		anyhow::anyhow!(tr!(
			"Ошибка YAML, позиция {:?}",
			"YAML error at {:?}",
			"YAML 错误，位置 {:?}",
			e.location()
		))
	})?;
	ensure!(
		fits(&value),
		t(
			"Превышены ограничения YAML или используются теги",
			"YAML exceeds limits or contains tags",
			"YAML 超出限制或包含标签"
		)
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
		tr!("Элемент {}", "Item {}", "项目 {}", index + 1)
	} else if fields(path).split_whitespace().any(|field| field == key) {
		key.into()
	} else {
		tr!("Поле {}", "Field {}", "字段 {}", index + 1)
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
		let mut title = String::from(t("Черновик", "Draft", "草稿"));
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
				let mut p = Page::new(t(
					"Выберите шаблон. Мастер запросит его параметры по очереди.",
					"Choose a template. The wizard will ask for each setting in turn.",
					"请选择模板。向导将依次询问各项参数。"
				));
				buttons(&mut p, "t", TEMPLATES.iter().map(|template| (template.0)().into()));
				p
			}
			Screen::Replace(i) => Page::new(tr!(
				"Заменить весь черновик шаблоном «{}»? Действующая конфигурация сохранится.",
				"Replace the entire draft with the “{}” template? The active configuration will stay unchanged.",
				"使用“{}”模板替换整个草稿？当前配置不会更改。",
				(TEMPLATES[*i].0)()
			))
			.row([(t("Заменить черновик", "Replace draft", "替换草稿"), "replace")]),
			Screen::Fill(form) => {
				let mut p = Page::new(form.prompt());
				buttons(&mut p, "a", form.options().into_iter().map(|(_, label)| label.to_owned()));
				p
			}
			Screen::Add => {
				let mut p = Page::new(tr!(
					"{title}\nВыберите поле или введите его имя.",
					"{title}\nSelect a field or type its name.",
					"{title}\n请选择字段或输入字段名。"
				));
				buttons(&mut p, "k", self.missing().into_iter().map(String::from));
				p
			}
			Screen::Text => Page::new(tr!(
				"{title}\nВведите значение без кавычек YAML. При вводе через Telegram текст останется в чате.",
				"{title}\nEnter a value without YAML quotes. Values entered via Telegram remain in the chat.",
				"{title}\n请输入值，无需 YAML 引号。通过 Telegram 输入的值将保留在聊天中。"
			)),
			Screen::Yaml => Page::new(tr!(
				"{title}\nОтправьте фрагмент YAML для замены этого поля целиком. Переменные окружения не раскрываются.",
				"{title}\nSend a YAML fragment to replace the entire field. Environment variables stay unexpanded.",
				"{title}\n请发送 YAML 片段以替换整个字段。环境变量不会展开。"
			)),
			Screen::Delete => Page::new(tr!(
				"{title}\nУдалить из черновика вместе со всем содержимым?",
				"{title}\nRemove this item and all its contents from the draft?",
				"{title}\n从草稿中删除此项及其全部内容？"
			))
			.row([(t("Удалить", "Delete", "删除"), "remove")]),
		};
		if self.waiting() || matches!(self.screen, Screen::Replace(_) | Screen::Delete) {
			page = page.row([(t("Отмена", "Cancel", "取消"), "cancel")]);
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
			["socks", "auth"] | ["listeners", "socks5", "auth"] => p.text.push_str(t(
				"\nДля входа по паролю нужны username и password. Для доступа без пароля замените раздел целиком на {enabled: false}. При возврате к паролю удалите enabled или задайте true.",
				"\nPassword authentication requires username and password. To allow access without a password, replace this section with {enabled: false}. To re-enable passwords, remove enabled or set it to true.",
				"\n密码认证需要 username 和 password。若要免密访问，请将整段替换为 {enabled: false}。要重新启用密码，请删除 enabled 或将其设为 true。"
			)),
			["dashboard", "auth"] => p.text.push_str(t(
				"\nДля защиты панели достаточно password. С ним можно указать username. Для доступа без пароля удалите раздел auth целиком.",
				"\nSet password to protect the dashboard. You can also set username. For access without a password, remove the entire auth section.",
				"\n设置 password 即可保护面板。也可以同时设置 username。要免密访问，请删除整个 auth 配置段。"
			)),
			["upstreams", "ssh"] => p.text.push_str(t(
				"\nУкажите privateKey (путь) или privateKeyContent (текст ключа). Для зашифрованного ключа добавьте privateKeyPassphrase. Для входа через SSH-агент удалите эти поля и включите agent. Проверка ключа сервера нужна в обоих случаях.",
				"\nSet privateKey (path) or privateKeyContent (key text). For an encrypted key add privateKeyPassphrase. For SSH agent login, remove these fields and enable agent. Both methods require server key verification.",
				"\n请设置 privateKey（路径）或 privateKeyContent（密钥文本）。加密私钥还需要 privateKeyPassphrase。要使用 SSH 代理登录，请移除这些字段并启用 agent。两种方式都需要验证服务器密钥。"
			)),
			["upstreams", "ssh", "agent"] => p.text.push_str(t(
				"\nИспользовать SSH-агент на машине, где работает Retriever? Для проверки соединения запустите Doctor.",
				"\nUse the SSH agent on the machine running Retriever? Run Doctor to check the connection.",
				"\n是否使用运行 Retriever 的机器上的 SSH 代理？可运行 Doctor 检查连接。"
			)),
			["upstreams", "ssh", "privateKeyPassphrase"] => p.text.push_str(t(
				"\nПарольная фраза закрытого ключа клиента. Фраза попадёт в экспорт YAML и при вводе через Telegram останется в чате.",
				"\nClient private key passphrase. It will be exported in YAML and will remain in the chat if entered via Telegram.",
				"\n客户端私钥口令。口令将随 YAML 导出，通过 Telegram 输入时会保留在聊天中。"
			)),
			[.., "turnRelay"] => p.text.push_str(t(
				"\nУкажите address и auth для своего TURN или provider и meetingLink для приглашения. Для приглашения нужен встроенный адаптер площадки. В peer укажите IP и UDP-порт приёмника Retriever, в publicKey — его открытый ключ. При вводе через Telegram ссылка и закрытый ключ клиента останутся в чате.",
				"\nFor your TURN server, set address and auth. For an invitation, set provider and meetingLink. Invitations require a built-in provider adapter. Set peer to the Retriever receiver IP and UDP port, and publicKey to its public key. If entered via Telegram, the link and client private key will remain in the chat.",
				"\n自有 TURN 服务器请设置 address 和 auth，会议邀请请设置 provider 和 meetingLink。使用邀请需要内置平台适配器。请在 peer 中填写 Retriever 接收端的 IP 与 UDP 端口，在 publicKey 中填写其公钥。通过 Telegram 输入时，链接和客户端私钥将保留在聊天中。"
			)),
			["listeners", "turnServer"] => p.text.push_str(t(
				"\nУкажите IP и порт службы в target. Поместите закрытый ключ приёмника в privateKeyContent, а открытый ключ клиента в publicKey.",
				"\nSet target to the service IP and port. Set privateKeyContent to the receiver private key and publicKey to the client public key.",
				"\n在 target 中填写服务 IP 和端口，在 privateKeyContent 中填写接收端私钥，在 publicKey 中填写客户端公钥。"
			)),
			["listeners", "telegramWeb"] => p.text.push_str(t(
				"\nДля Telegram WEB нужны отдельный домен, публичный TCP 443 и TLS. Сайт виден всем. Выходы к ЦОДам задаются в via. Именные доступы действующего входа находятся в настройках.",
				"\nTelegram WEB requires a dedicated domain, public TCP port 443 and TLS. The site is public. Set via for data center routes. Named keys for the active listener are in Settings.",
				"\nTelegram WEB 需要独立域名、公网 TCP 443 端口和 TLS。站点公开可见。使用 via 设置数据中心出口。当前监听器的命名访问密钥可在设置中管理。"
			)),
			["listeners", "telegramWeb", "keys", ..] => p.text.push_str(t(
				"\nУ каждого ключа своё имя и секрет dd. Секреты попадут в экспорт YAML и при вводе через Telegram останутся в чате. Постоянные изменения вносятся в YAML.",
				"\nEach key has its own name and dd secret. Secrets are exported in YAML and stay in the chat when entered via Telegram. Make permanent changes in YAML.",
				"\n每个密钥都有自己的名称和 dd 密钥值。密钥值会随 YAML 导出，通过 Telegram 输入时会保留在聊天中。请在 YAML 中进行永久更改。"
			)),
			["upstreams", _, "httpsRelay"] => p.text.push_str(t(
				"\nУкажите адрес доверенного HTTPS-прокси в виде имя:порт. Поле ip заменяет только DNS, сертификат проверяется по имени из address. Через CONNECT идут только TCP-соединения.",
				"\nEnter a trusted HTTPS proxy as name:port. The ip field only overrides DNS. The certificate is checked against the name in address. CONNECT supports TCP only.",
				"\n请按名称:端口格式填写可信的 HTTPS 代理地址。ip 字段仅替代 DNS 解析，证书仍按 address 中的名称验证。CONNECT 仅支持 TCP 连接。"
			)),
			[..,"via","#"] => p.text.push_str(t("\nВыберите выход или введите его имя.", "\nSelect an upstream or enter its name.", "\n请选择出口或输入出口名称。")),
			_ => (),
		}
		if root {
			p = p.row([
				(t("Шаблоны", "Templates", "模板"), "templates"),
				(t("Импорт YAML", "Import YAML", "导入 YAML"), "draft-import"),
			]);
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
				p.text.push_str(&tr!(
					"\n{}–{} из {len}",
					"\n{}–{} of {len}",
					"\n{}–{}，共 {len} 项",
					self.offset + 1,
					end
				));
				if self.offset != 0 {
					p = p.row([(t("← Предыдущие", "← Previous", "← 上一页"), "prev")]);
				}
				if end < len {
					p = p.row([(t("Следующие →", "Next →", "下一页 →"), "next")]);
				}
			}
			if path.len() < DEPTH {
				p = if node.is_mapping() {
					p.row([(t("＋ Поле", "＋ Field", "＋ 字段"), "field")])
				} else {
					p.row([(t("＋ Элемент", "＋ Item", "＋ 项目"), "append")])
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
				p = p.row([
					(t("Да (true)", "Yes (true)", "是 (true)"), "yes"),
					(t("Нет (false)", "No (false)", "否 (false)"), "no"),
				]);
			}
			if generic && path.len() < DEPTH {
				p = p.row([
					(t("Раздел", "Section", "配置段"), "object"),
					(t("Список", "List", "列表"), "list"),
				]);
			}
			p = p.row([(t("Ввести значение", "Enter value", "输入值"), "text")]);
		}
		if root {
			p.row([
				(t("Проверить", "Validate", "验证"), "draft-check"),
				("Doctor", "draft-doctor"),
				(t("Применить", "Apply", "应用"), "draft-apply"),
			])
			.row([
				(
					t("Скачать YAML", "Download YAML", "下载 YAML"),
					"draft-download",
				),
				(t("QR-код", "QR code", "二维码"), "draft-qr"),
			])
		} else {
			p.row([
				(t("Заменить YAML", "Replace YAML", "替换 YAML"), "yaml"),
				(t("Удалить", "Delete", "删除"), "delete"),
			])
			.row([(t("К началу", "Back to top", "返回顶层"), "root")])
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
				return self.error(t(
					"Выберите либо address и auth, либо provider и meetingLink.",
					"Choose either address and auth or provider and meetingLink.",
					"请选择 address 和 auth，或 provider 和 meetingLink。",
				));
			}
			if matches!(profile_path(&path), ["upstreams", _]) {
				return self.error(t(
					"Выберите один из вариантов подключения — httpsRelay или turnRelay. Оба несовместимы с Vision и REALITY.",
					"Choose either httpsRelay or turnRelay. Neither works with Vision or REALITY.",
					"请在 httpsRelay 和 turnRelay 中选择一种。两者均不兼容 Vision 和 REALITY。"
				));
			}
			return self.error(t(
				"Укажите либо host, либо port.",
				"Specify either host or port.",
				"请指定 host 或 port 其中之一。",
			));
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
			return self.error(limit());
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
				return self.error(t(
					"Для agent нужно true или false.",
					"Use true or false for agent.",
					"agent 的值必须为 true 或 false。",
				));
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
			return self.error(t(
				"Нужна строка. В YAML заключите её в кавычки.",
				"A string is required. Enclose it in quotes in YAML.",
				"需要字符串。请在 YAML 中用引号括起来。",
			));
		}
		let old = std::mem::replace(self.current_mut(), value);
		if !fits(&self.root) {
			*self.current_mut() = old;
			return self.error(limit());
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
					return self.error(limit());
				}
				Ok(None) => (),
				Err(_) => {
					form.previous();
					return self.error(t(
						"Не удалось создать шаблон. Черновик не изменён.",
						"Could not create the template. The draft is unchanged.",
						"无法创建模板。草稿未更改。",
					));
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
						let choice = form.options()[i].1;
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
			return self.error(t(
				"Нужно непустое сообщение до 1 МиБ.",
				"Enter a nonempty message up to 1 MiB.",
				"请输入非空消息，最大 1 MiB。",
			));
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
					return self.error(t(
						"Нужно новое имя поля длиной до 128 байт.",
						"Enter a new field name up to 128 bytes long.",
						"请输入新字段名，最多 128 字节。",
					));
				}
				self.add(key)
			}
			Screen::Text => {
				let (value, path, _) = self.current();
				let path = profile_path(&path);
				let new = if path == ["upstreams", "ssh", "agent"] {
					let Ok(enabled) = text.trim().parse::<bool>() else {
						return self.error(t(
							"Для agent нужно true или false.",
							"Use true or false for agent.",
							"agent 的值必须为 true 或 false。",
						));
					};
					Value::Bool(enabled)
				} else if !ssh_text(path) && (value.is_number() || kind(path) == Kind::Integer) {
					let Ok(n) = text.trim().parse::<u64>() else {
						return self.error(t(
							"Нужно целое неотрицательное число.",
							"Enter a nonnegative integer.",
							"请输入非负整数。",
						));
					};
					Value::from(n)
				} else {
					Value::String(text.to_owned())
				};
				self.replace(new)
			}
			Screen::Yaml => {
				let Ok(value) = parse(text) else {
					return self.error(t(
						"Не удалось разобрать фрагмент YAML.",
						"Could not parse the YAML fragment.",
						"无法解析 YAML 片段。",
					));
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
		ensure!(
			value.is_mapping(),
			t(
				"Ожидается конфигурация YAML",
				"Expected a YAML configuration",
				"需要 YAML 配置"
			)
		);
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
	pub fn text_field(&self) -> (&str, &str) {
		if let Screen::Fill(template) = &self.wizard.screen {
			return (template.file_field(), "");
		}
		if !matches!(self.wizard.screen, Screen::Text) {
			return ("", "");
		}
		let (value, path, _) = self.wizard.current();
		let key = match path.as_slice() {
			[.., "files", "#"] => "files",
			[.., "reality", "privateKey"] => "",
			[.., key] => *key,
			_ => "",
		};
		(key, value.as_str().unwrap_or_default())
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
