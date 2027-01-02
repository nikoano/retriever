use super::{Ui, document};
use crate::tui::ui::column;
use crate::wizard::Values;
use crate::wizard::{self, Field};
use anyhow::{Context, Result, ensure};
use retriever_core::{
	engine,
	local::{Editor, EntryMode},
};
use retriever_core::{
	language::{Language, t},
	tr,
};
use serde_json::{Value, json};
use std::net::SocketAddr;

fn bot_values(root: &Value, fields: &[Field]) -> Values {
	let bot = &root["telegram"];
	fields
		.iter()
		.map(|f| {
			let value = match &bot[f.id] {
				Value::Null
					if f.id == "transport"
						&& bot.is_null()
						&& root["upstreams"].as_array().is_none_or(Vec::is_empty) =>
				{
					"direct".to_owned()
				}
				Value::Null => f.default.clone(),
				Value::Array(values) => values
					.iter()
					.map(|v| {
						v.as_str()
							.map(str::to_owned)
							.unwrap_or_else(|| v.to_string())
					})
					.collect::<Vec<_>>()
					.join(", "),
				Value::String(v) => v.clone(),
				v => v.to_string(),
			};
			(f.id.into(), value)
		})
		.collect()
}

fn bot(values: &Values, existing: &str) -> Result<String> {
	let mut root = document(existing)?;
	let original = bot_values(&root, &fields("telegram"));
	let adding = root["telegram"].is_null();
	if adding {
		root["telegram"] = json!({});
	}
	let bot = root["telegram"].as_object_mut().context(t(
		"Проверьте раздел telegram",
		"Check the telegram section",
		"请检查 telegram 部分",
	))?;
	for (key, value) in values {
		if key == "via" && values["transport"] == "direct" {
			bot.remove("via");
			continue;
		}
		if !adding && original.get(key) == Some(value) {
			continue;
		}
		let text = value.trim();
		if text.is_empty() {
			bot.remove(key);
			continue;
		}
		let value = match key.as_str() {
			"admins" | "via" => Value::Array(
				text.split(',')
					.map(|s| {
						let s = s.trim();
						if key == "admins"
							&& let Ok(id) = s.parse::<i64>()
						{
							return json!(id);
						}
						json!(s)
					})
					.collect(),
			),
			"notifications" => json!(text.parse::<bool>()?),
			_ => json!(text),
		};
		bot.insert(key.clone(), value);
	}
	let yaml = noyalib::to_string(&root)?;
	engine::validate(&engine::document(&yaml)?).map_err(|_| {
		anyhow::anyhow!(t(
			"Проверьте токен, ID администраторов, транспорт, выходы, IP, HTTPS-адрес, таймер и файлы конфигурации.",
			"Check the token, admin IDs, transport, upstreams, IP, HTTPS URL, timer and configuration files.",
			"请检查令牌、管理员 ID、传输方式、出口、IP、HTTPS 地址、定时器和配置文件。",
		))
	})?;
	Ok(yaml)
}

fn build(id: &str, values: &Values, existing: &str) -> Result<String> {
	if id == "telegram" {
		return bot(values, existing);
	}
	if !matches!(id, "dashboard" | "metrics") {
		return wizard::build(id, values, existing);
	}
	let mut root = document(existing)?;
	ensure!(
		root.get(id).is_none(),
		tr!(
			"Секция {id} уже существует",
			"Section {id} already exists",
			"{id} 部分已存在"
		)
	);
	let listen = wizard::listen(values, "listen")?.parse::<SocketAddr>()?;
	let user = values["username"].trim();
	let password = &values["password"];
	let mut section = json!({"listen": listen});
	if !listen.ip().to_canonical().is_loopback() || !user.is_empty() || !password.is_empty() {
		ensure!(
			!user.is_empty() && !password.trim().is_empty(),
			t(
				"Для авторизации нужны имя и пароль. Без них доступен только локальный адрес",
				"Authentication requires a username and password. Without them, only a loopback address is allowed",
				"身份验证需要用户名和密码。否则只能使用回环地址"
			)
		);
		section["auth"] = json!({"username":user,"password":password});
	}
	root[id] = section;
	let yaml = noyalib::to_string(&root)?;
	engine::describe(&engine::document(&yaml)?)?;
	Ok(yaml)
}

fn fields(id: &str) -> Vec<Field> {
	if id == "telegram" {
		let mut fields = wizard::fields(id, Language::current().code());
		for field in &mut fields {
			match field.id {
				"instance" => field.id = "instanceName",
				"via" => {
					field.placeholder = t(
						"Имена через запятую, пусто — все выходы",
						"Comma-separated names, blank for all upstreams",
						"名称用逗号分隔，留空使用所有出口",
					)
				}
				_ => (),
			}
		}
		for (id, label, default, placeholder, choices) in [
			(
				"transport",
				t("Транспорт", "Transport", "传输方式"),
				"upstreams",
				"",
				retriever_core::fields::choices(&["telegram", "transport"]),
			),
			(
				"notifications",
				t("Уведомления", "Notifications", "通知"),
				"false",
				"",
				&["false", "true"][..],
			),
			(
				"serverIp",
				t("IP сервера", "Server IP", "服务器 IP"),
				"",
				t("Необязательно", "Optional", "可选"),
				&[][..],
			),
			(
				"doctorUrl",
				t("Адрес Doctor", "Doctor URL", "Doctor 地址"),
				"",
				retriever_core::DEFAULT_URL,
				&[][..],
			),
			(
				"rollbackTimeout",
				t("Таймер возврата", "Rollback timer", "回滚定时器"),
				"",
				"5m",
				&[][..],
			),
		] {
			fields.push(Field {
				id,
				label,
				default: default.into(),
				placeholder,
				choices,
			});
		}
		fields.sort_by_key(|field| match field.id {
			"token" | "admins" | "instanceName" => 0,
			"transport" => 1,
			"via" => 2,
			_ => 3,
		});
		return fields;
	}
	let port = match id {
		"dashboard" => "9091",
		"metrics" => "9090",
		_ => return wizard::fields(id, Language::current().code()),
	};
	let mut items = wizard::fields("local", Language::current().code());
	items.retain(|f| matches!(f.id, "listen" | "listenPort" | "username" | "password"));
	for field in &mut items {
		if field.id == "listenPort" {
			field.default = port.into();
		}
	}
	items
}

fn import_host(ui: &mut Ui, values: &mut Values) -> Result<()> {
	let Some(alias) = ui.input(
		t(
			"Host из ~/.ssh/config",
			"Host from ~/.ssh/config",
			"~/.ssh/config 中的 Host",
		),
		&values["host"],
		false,
	)?
	else {
		return Ok(());
	};
	let imported = wizard::import(&alias)?;
	for id in [
		"host",
		"username",
		"port",
		"privateKey",
		"privateKeyPassphrase",
		"privateKeyContent",
		"knownHostsContent",
		"knownHosts",
		"serverHostKey",
	] {
		values.insert(id.into(), imported.get(id).cloned().unwrap_or_default());
	}
	values.insert("keyMode".into(), "file".into());
	values.insert("trustMode".into(), "first".into());
	Ok(())
}

fn inspect_host(ui: &mut Ui, values: &mut Values, automatic: bool) -> Result<()> {
	ensure!(
		automatic || (values["serverHostKey"].is_empty() && values["trustMode"] == "pin"),
		t(
			"Сверка доступна при пустых полях knownHosts и serverHostKey",
			"Clear knownHosts and serverHostKey before verifying",
			"验证前请清空 knownHosts 和 serverHostKey"
		)
	);
	let host = values["host"].trim().trim_matches(['[', ']']);
	let port = values["port"].trim().parse::<u16>().context(t(
		"Проверьте порт SSH",
		"Check the SSH port",
		"请检查 SSH 端口",
	))?;
	ui.status(t(
		"Запрос ключа SSH-сервера…",
		"Requesting the SSH host key…",
		"正在请求 SSH 主机密钥…",
	))?;
	let (digest, key) = ui.block_on(engine::inspect_host(host, port))?;
	let warning = tr!(
		"{host}:{port}\n{digest}\nДо подтверждения нужна сверка отпечатка с владельцем сервера по независимому каналу.",
		"{host}:{port}\n{digest}\nBefore confirming, verify the fingerprint with the server owner through an independent channel.",
		"{host}:{port}\n{digest}\n确认前，请通过独立渠道与服务器所有者核对指纹。"
	);
	if automatic
		|| ui.confirm(
			t(
				"Закрепить ключ SSH-сервера?",
				"Pin the SSH host key?",
				"固定 SSH 主机密钥？",
			),
			&warning,
		)? {
		values.insert("serverHostKey".into(), key);
	}
	Ok(())
}

fn edit_field(ui: &mut Ui, field: &Field, current: &str) -> Result<Option<String>> {
	let hint = wizard::hint(field.id);
	let mut title = field.label.to_string();
	if !field.placeholder.is_empty() {
		title.push_str(" · ");
		title.push_str(field.placeholder);
	}
	if !hint.is_empty() {
		title.push('\n');
		title.push_str(hint);
	}
	if wizard::is_address(field.id) {
		let options = [
			"127.0.0.1",
			"0.0.0.0",
			t("Ручной ввод", "Manual input", "手动输入"),
		];
		let index = options.iter().position(|v| *v == current).unwrap_or(2);
		return match ui.menu(field.label, &options, index)? {
			Some(2) => ui.input(&title, current, false),
			Some(i) => Ok(Some(options[i].into())),
			None => Ok(None),
		};
	}
	if wizard::is_file(field.id) || field.id == "directory" {
		return ui.path(&title, current, field.id == "directory");
	}
	if field.choices.is_empty() {
		if wizard::multiline(field.id) {
			title.push_str(t(
				"\nCtrl+N — новая строка. Текст сохранится в YAML без шифрования.",
				"\nCtrl+N inserts a line. Text will be saved in plain YAML.",
				"\nCtrl+N 换行。文本将以明文保存到 YAML。",
			));
		}
		ui.input(&title, current, wizard::multiline(field.id))
	} else {
		let index = field
			.choices
			.iter()
			.position(|v| *v == current)
			.unwrap_or_default();
		let labels = field
			.choices
			.iter()
			.map(|s| wizard::choice(s))
			.collect::<Vec<_>>();
		Ok(ui
			.detail_menu(field.label, hint, &labels, index)?
			.map(|i| field.choices[i].into()))
	}
}

fn finish(ui: &mut Ui, id: &str, values: &Values, existing: &str) -> Result<String> {
	let mut draft = values.clone();
	if wizard::auto_host(values) {
		inspect_host(ui, &mut draft, true)?;
	}
	ui.block_on(async { build(id, &draft, existing) })
}

fn configure(ui: &mut Ui, id: &str, title: &str, existing: &str) -> Result<Option<String>> {
	let fields = fields(id);
	let mut values: Values = fields
		.iter()
		.map(|f| (f.id.into(), f.default.clone()))
		.collect();
	if id == "telegram" {
		values = bot_values(&document(existing)?, &fields);
	}
	if id == "telegramWeb" && !existing.trim().is_empty() {
		values.insert("route".into(), "existing".into());
	}
	let mut selected = 0;
	loop {
		let visible: Vec<_> = fields
			.iter()
			.filter(|f| !(id == "telegram" && f.id == "via" && values["transport"] == "direct"))
			.filter(|f| wizard::visible(f.id, |k| values.get(k).cloned().unwrap_or_default()))
			.collect();
		let mut items: Vec<_> = visible
			.iter()
			.map(|f| {
				let value = &values[f.id];
				let shown = if f.id == "secret" && value.is_empty() && id == "telegramWeb" {
					t(
						"Создать автоматически",
						"Generate automatically",
						"自动生成",
					)
				} else if value.is_empty() {
					"—"
				} else if !f.choices.is_empty() {
					wizard::choice(value)
				} else {
					value.as_str()
				};
				format!("{}  {}", column(f.label, 23), shown.replace('\n', " ↵ "))
			})
			.collect();
		items.push(t("Далее", "Next", "下一步").into());
		if visible.iter().any(|f| f.id == "host") {
			items.push(
				t(
					"Импорт Host из ~/.ssh/config",
					"Import Host from ~/.ssh/config",
					"从 ~/.ssh/config 导入 Host",
				)
				.into(),
			);
			items.push(
				t(
					"Сверка отпечатка SSH-сервера",
					"Verify SSH host fingerprint",
					"核对 SSH 主机指纹",
				)
				.into(),
			);
		}
		let selected_index = selected.min(items.len() - 1);
		let hint = if wizard::auto_host(&values) {
			wizard::hint("trustMode")
		} else {
			""
		};
		let Some(index) = ui.detail_menu(title, hint, &items, selected_index)? else {
			return Ok(None);
		};
		selected = index;
		if let Some(field) = visible.get(index) {
			match edit_field(ui, field, &values[field.id]) {
				Ok(Some(text)) => {
					values.insert(field.id.into(), text);
					selected += 1;
				}
				Ok(None) => (),
				Err(e) => ui.error(e)?,
			}
			continue;
		}
		let result = match index - visible.len() {
			0 => match finish(ui, id, &values, existing) {
				Ok(yaml) => return Ok(Some(yaml)),
				Err(e) => Err(e),
			},
			1 => import_host(ui, &mut values),
			_ => {
				let mut next = values.clone();
				next.insert("trustMode".into(), "pin".into());
				let result = inspect_host(ui, &mut next, false);
				if result.is_ok() && !next["serverHostKey"].is_empty() {
					values = next;
				}
				result
			}
		};
		if let Err(error) = result {
			ui.error(error)?;
		}
	}
}

pub(super) fn scenario(ui: &mut Ui, existing: &str) -> Result<Option<String>> {
	let mut presets = wizard::presets(Language::current().code());
	presets.retain(|p| p.id != "telegram");
	presets.sort_by_key(|p| p.id != "local");
	let mut choices: Vec<_> = presets
		.iter()
		.map(|p| format!("{} · {}", p.title, p.description))
		.collect();
	if existing.is_empty() {
		choices.push(
			t(
				"Свой YAML в редакторе",
				"Custom YAML in editor",
				"在编辑器中自定义 YAML",
			)
			.into(),
		);
	}
	let mut selected = 0;
	while let Some(index) = ui.menu(
		t("Настройка · сценарий", "Setup · scenario", "配置 · 场景"),
		&choices,
		selected,
	)? {
		selected = index;
		let Some(preset) = presets.get(index) else {
			let yaml = ui.edit(retriever_core::SAMPLE)?;
			if !yaml.trim().is_empty() {
				return Ok(Some(yaml));
			}
			continue;
		};
		if let Some(yaml) = configure(ui, preset.id, preset.title, existing)? {
			return Ok(Some(yaml));
		}
	}
	Ok(None)
}

pub(super) fn extras(ui: &mut Ui, yaml: &str) -> Result<Option<String>> {
	let root = document(yaml)?;
	let available: Vec<_> = [
		(
			"dashboard",
			t(
				"Веб-статистика /stats",
				"Web dashboard /stats",
				"网页统计面板 /stats",
			),
		),
		(
			"metrics",
			t(
				"Метрики Prometheus",
				"Prometheus metrics",
				"Prometheus 指标",
			),
		),
		(
			"telegram",
			t(
				"Telegram · администраторы получат управление и доступ к секретам",
				"Telegram · admins will gain control and access to secrets",
				"Telegram · 管理员将拥有控制权并能访问机密信息",
			),
		),
	]
	.into_iter()
	.filter(|(id, _)| *id == "telegram" || root.get(*id).is_none())
	.collect();
	let labels: Vec<_> = available.iter().map(|(_, label)| *label).collect();
	let mut selected = vec![false; available.len()];
	while ui.select(
		t(
			"Дополнительные возможности",
			"Additional features",
			"附加功能",
		),
		&labels,
		&mut selected,
	)? {
		let mut draft = yaml.to_owned();
		let mut complete = true;
		for (&(id, title), &enabled) in available.iter().zip(&selected) {
			if !enabled {
				continue;
			}
			let Some(next) = configure(ui, id, title, &draft)? else {
				complete = false;
				break;
			};
			draft = next;
		}
		if complete {
			return Ok(Some(draft));
		}
	}
	Ok(None)
}

pub(super) fn editor(ui: &mut Ui, yaml: &str) -> Result<Option<String>> {
	let mut editor = Editor::open(yaml)?;
	loop {
		let mut items = editor.choices();
		let count = items.len();
		if editor.root() {
			items.push(t(
				"Перенести изменения в черновик",
				"Apply changes to the draft",
				"将更改应用到草稿",
			));
		}
		let mode = editor.mode();
		if let Some(mode) = &mode {
			items.insert(
				0,
				match mode {
					EntryMode::Text(_) => t("Ввести текст", "Enter text", "输入文本"),
					EntryMode::Yaml => t(
						"Ввести YAML в $EDITOR",
						"Enter YAML in $EDITOR",
						"在 $EDITOR 中输入 YAML",
					),
				},
			);
		}
		let Some(i) = ui.detail_menu(
			t("Редактор полей", "Field editor", "字段编辑器"),
			editor.title(),
			&items,
			0,
		)?
		else {
			if !editor.back() {
				return Ok(None);
			}
			continue;
		};
		if i == 0
			&& let Some(mode) = mode
		{
			let value = match mode {
				EntryMode::Text(_) => {
					let (key, value) = editor.text_field();
					if wizard::is_file(key) || matches!(key, "directory" | "file" | "ca" | "files")
					{
						ui.path(editor.title(), value, key == "directory")?
					} else {
						ui.input(editor.title(), value, wizard::multiline(key))?
					}
				}
				EntryMode::Yaml => Some(ui.edit("")?),
			};
			if let Some(text) = value {
				editor.input(&text);
			}
			continue;
		}
		let index = i - usize::from(mode.is_some());
		if index == count {
			let note = t(
				"Комментарии и форматирование YAML не сохранятся. Файл останется без изменений до отдельного сохранения.",
				"YAML comments and formatting will be lost. The file stays unchanged until you save it.",
				"YAML 注释和格式将丢失。另行保存前不会更改文件。",
			);
			if ui.confirm(
				t(
					"Пересобрать черновик?",
					"Rebuild the draft?",
					"重新生成草稿？",
				),
				note,
			)? {
				return Ok(Some(editor.yaml()?));
			}
		} else {
			editor.select(index);
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn language_changes_labels_and_errors_without_changing_yaml() -> Result<()> {
		let mut reference = None;
		for (lang, address, error) in [
			(Language::Ru, "Адрес", "Проверьте адрес и порт"),
			(Language::En, "Address", "Check the address and port"),
			(Language::Zh, "地址", "请检查地址和端口"),
		] {
			let yaml = lang.sync_scope(|| -> Result<_> {
				let fields = fields("dashboard");
				assert!(
					fields
						.iter()
						.any(|f| f.id == "listen" && f.label == address)
				);
				let mut values = fields
					.into_iter()
					.map(|f| (f.id.into(), f.default))
					.collect::<Values>();
				let yaml = build("dashboard", &values, retriever_core::SAMPLE)?;
				values.insert("listen".into(), "invalid".into());
				assert_eq!(
					build("dashboard", &values, retriever_core::SAMPLE)
						.unwrap_err()
						.to_string(),
					error
				);
				Ok(yaml)
			})?;
			assert_eq!(reference.get_or_insert_with(|| yaml.clone()), &yaml);
		}
		Ok(())
	}

	#[test]
	fn web_draft_shows_the_generated_key_in_preview() -> Result<()> {
		let mut values: Values = fields("telegramWeb")
			.into_iter()
			.map(|f| (f.id.into(), f.default))
			.collect();
		values.insert("domain".into(), "proxy.example.com".into());
		values.insert("keyName".into(), "phone".into());
		let yaml = build("telegramWeb", &values, "")?;
		let doc = document(&yaml)?;
		let key = &doc["listeners"][0]["keys"][0];
		let secret = key["secret"].as_str().unwrap();
		assert_eq!(key["name"], "phone");
		assert!(secret.starts_with("dd"));
		assert_eq!(secret.len(), 34);
		let preview = super::super::preview(&yaml)?;
		assert!(preview.contains("phone"));
		assert!(preview.contains(secret));
		Ok(())
	}

	#[test]
	fn diagnostics_use_independent_loopback_ports_and_keep_auth() -> Result<()> {
		let mut config = retriever_core::SAMPLE.to_owned();
		for id in ["dashboard", "metrics"] {
			let mut values: Values = fields(id)
				.into_iter()
				.map(|f| (f.id.into(), f.default))
				.collect();
			let local = build(id, &values, &config)?;
			assert!(document(&local)?[id].get("auth").is_none());
			values.insert("listen".into(), "0.0.0.0".into());
			values.insert("listenPort".into(), "9092".into());
			assert!(build(id, &values, &config).is_err());
			values.insert("username".into(), "reader".into());
			values.insert("password".into(), "secret".into());
			assert!(build(id, &values, &config).is_ok());
			assert!(build(id, &values, &local).is_err());
			config = local;
		}
		let layout = engine::describe(&engine::document(&config)?)?;
		assert_eq!(layout.entries.len(), 3);
		Ok(())
	}

	#[test]
	fn telegram_form_round_trip_all_settings_and_keep_environment() -> Result<()> {
		let yaml = "socks: {listen: '127.0.0.1:1080'}\nupstreams: [{name: out,type: direct}]";
		let fields = fields("telegram");
		let mut values = bot_values(&document(yaml)?, &fields);
		for (key, value) in [
			("token", "123:fixture"),
			("admins", "17, 18"),
			("instanceName", "Office"),
			("serverIp", "192.0.2.1"),
			("via", "out"),
			("notifications", "true"),
			("doctorUrl", "https://example.org/"),
			("rollbackTimeout", "90s"),
		] {
			values.insert(key.into(), value.into());
		}
		let empty = format!("{yaml}\ntelegram: null");
		let yaml = bot(&values, yaml)?;
		assert_eq!(bot(&values, &empty)?, yaml);
		let doc = document(&yaml)?;
		assert_eq!(doc["telegram"]["admins"], json!([17, 18]));
		assert_eq!(doc["telegram"]["via"], json!(["out"]));
		assert_eq!(bot_values(&doc, &fields), values);
		values.insert("transport".into(), "direct".into());
		let modified = bot(&values, &yaml)?;
		assert!(document(&modified)?["telegram"].get("via").is_none());
		for (key, value) in [
			("doctorUrl", "http://example.org"),
			("rollbackTimeout", "0s"),
			("admins", "-3"),
			("serverIp", "bad"),
		] {
			let mut invalid = values.clone();
			invalid.insert(key.into(), value.into());
			assert!(bot(&invalid, &yaml).is_err());
		}
		let yaml = modified.replace("Office", "${HOME}");
		let mut values = bot_values(&document(&yaml)?, &fields);
		values.insert("notifications".into(), "false".into());
		assert!(bot(&values, &yaml)?.contains("${HOME}"));
		Ok(())
	}
}
