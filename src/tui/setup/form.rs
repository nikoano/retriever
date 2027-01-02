use super::{Ui, document};
use crate::wizard::{self, Field};
use anyhow::{Context, Result, ensure};
use retriever_core::{
	engine,
	local::{Editor, EntryMode},
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, net::SocketAddr};

type Values = BTreeMap<String, String>;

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
	let bot = root["telegram"]
		.as_object_mut()
		.context("Проверьте раздел telegram")?;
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
 anyhow::anyhow!("Проверьте токен, ID администраторов, транспорт, выходы, IP, HTTPS-адрес, таймер и файлы конфигурации.")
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
	ensure!(root.get(id).is_none(), "Секция {id} уже существует");
	let listen = values["listen"]
		.trim()
		.parse::<SocketAddr>()
		.context("Проверьте адрес и порт")?;
	let user = values["username"].trim();
	let password = &values["password"];
	let mut section = json!({"listen": listen});
	if !listen.ip().to_canonical().is_loopback() || !user.is_empty() || !password.is_empty() {
		ensure!(
			!user.is_empty() && !password.trim().is_empty(),
			"Для авторизации нужны имя и пароль. Без них доступен только локальный адрес"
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
		let mut fields = wizard::fields(id, "ru");
		for field in &mut fields {
			match field.id {
				"instance" => field.id = "instanceName",
				"via" => field.placeholder = "Имена через запятую, пусто — все выходы",
				_ => (),
			}
		}
		for (id, label, default, placeholder, choices) in [
			(
				"transport",
				"Транспорт",
				"upstreams",
				"",
				retriever_core::fields::choices(&["telegram", "transport"]),
			),
			(
				"notifications",
				"Уведомления",
				"false",
				"",
				&["false", "true"][..],
			),
			("serverIp", "IP сервера", "", "Необязательно", &[][..]),
			(
				"doctorUrl",
				"Адрес Doctor",
				"",
				retriever_core::DEFAULT_URL,
				&[][..],
			),
			("rollbackTimeout", "Таймер возврата", "", "5m", &[][..]),
		] {
			fields.push(Field {
				id,
				label,
				default: default.into(),
				placeholder,
				choices,
				secret: false,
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
	let addr = match id {
		"dashboard" => "127.0.0.1:9091",
		"metrics" => "127.0.0.1:9090",
		_ => return wizard::fields(id, "ru"),
	};
	let mut items = wizard::fields("local", "ru");
	items.retain(|f| matches!(f.id, "listen" | "username" | "password"));
	for field in &mut items {
		if field.id == "listen" {
			field.default = addr.into();
			field.placeholder = addr;
		}
	}
	items
}

fn import_host(ui: &mut Ui, values: &mut Values) -> Result<()> {
	let Some(alias) = ui.input("Host из ~/.ssh/config", &values["host"], false)? else {
		return Ok(());
	};
	let imported = wizard::import(&alias)?;
	for id in [
		"host",
		"username",
		"port",
		"privateKey",
		"privateKeyPassphrase",
		"knownHosts",
		"serverHostKey",
	] {
		values.insert(id.into(), imported.get(id).cloned().unwrap_or_default());
	}
	if imported.contains_key("privateKey") {
		values.insert("keyMode".into(), "file".into());
	}
	Ok(())
}

fn inspect_host(ui: &mut Ui, values: &mut Values) -> Result<()> {
	ensure!(
		values["serverHostKey"].is_empty() && values["knownHosts"].is_empty(),
		"Сверка доступна при пустых полях knownHosts и serverHostKey"
	);
	let host = values["host"].trim().trim_matches(['[', ']']);
	let port = values["port"]
		.trim()
		.parse::<u16>()
		.context("Проверьте порт SSH")?;
	ui.status("Запрос ключа SSH-сервера…")?;
	let (digest, key) = ui.block_on(engine::inspect_host(host, port))?;
	if ui.confirm("Закрепить ключ SSH-сервера?", &format!(
		"{host}:{port}\n{digest}\nДо подтверждения нужна сверка отпечатка с владельцем сервера по независимому каналу."
	))? {
		values.insert("serverHostKey".into(), key);
	}
	Ok(())
}

fn edit_field(ui: &mut Ui, field: &Field, current: &str) -> Result<Option<String>> {
	if field.choices.is_empty() {
		let title = format!("{} · {}", field.label, field.placeholder);
		ui.input(&title, current, field.secret)
	} else {
		let index = field
			.choices
			.iter()
			.position(|v| *v == current)
			.unwrap_or_default();
		Ok(ui
			.menu(field.label, field.choices, index)?
			.map(|i| field.choices[i].into()))
	}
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
					"Создать автоматически"
				} else if value.is_empty() {
					"—"
				} else if f.secret {
					"••••••"
				} else {
					value.as_str()
				};
				format!("{:<23}  {shown}", f.label)
			})
			.collect();
		items.push("Далее".into());
		if visible.iter().any(|f| f.id == "host") {
			items.push("Импорт Host из ~/.ssh/config".into());
			items.push("Сверка отпечатка SSH-сервера".into());
		}
		let Some(index) = ui.menu(title, &items, selected.min(items.len() - 1))? else {
			return Ok(None);
		};
		selected = index;
		if let Some(field) = visible.get(index) {
			if let Some(text) = edit_field(ui, field, &values[field.id])? {
				values.insert(field.id.into(), text);
				selected += 1;
			}
			continue;
		}
		let result = match index - visible.len() {
			0 => match ui.block_on(async { build(id, &values, existing) }) {
				Ok(yaml) => return Ok(Some(yaml)),
				Err(e) => Err(e),
			},
			1 => import_host(ui, &mut values),
			_ => inspect_host(ui, &mut values),
		};
		if let Err(error) = result {
			ui.error(error)?;
		}
	}
}

pub(super) fn scenario(ui: &mut Ui, existing: &str) -> Result<Option<String>> {
	let mut presets = wizard::presets("ru");
	presets.retain(|p| p.id != "telegram");
	presets.sort_by_key(|p| p.id != "local");
	let mut choices: Vec<_> = presets
		.iter()
		.map(|p| format!("{} · {}", p.title, p.description))
		.collect();
	if existing.is_empty() {
		choices.push("Свой YAML в редакторе".into());
	}
	let mut selected = 0;
	while let Some(index) = ui.menu("Настройка · сценарий", &choices, selected)? {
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
		("dashboard", "Веб-статистика /stats"),
		("metrics", "Метрики Prometheus"),
		(
			"telegram",
			"Telegram · администраторы получат управление и доступ к секретам",
		),
	]
	.into_iter()
	.filter(|(id, _)| *id == "telegram" || root.get(*id).is_none())
	.collect();
	let labels: Vec<_> = available.iter().map(|(_, label)| *label).collect();
	let mut selected = vec![false; available.len()];
	while ui.select("Дополнительные возможности", &labels, &mut selected)?
	{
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
			items.push("Перенести изменения в черновик");
		}
		let mode = editor.mode();
		if let Some(mode) = &mode {
			items.insert(
				0,
				match mode {
					EntryMode::Text(_) => "Ввести текст",
					EntryMode::Yaml => "Ввести YAML в $EDITOR",
				},
			);
		}
		let Some(i) = ui.detail_menu("Редактор полей", editor.title(), &items, 0)?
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
				EntryMode::Text(secret) => ui.input(editor.title(), "", secret)?,
				EntryMode::Yaml => Some(ui.edit("")?),
			};
			if let Some(text) = value {
				editor.input(&text);
			}
			continue;
		}
		let index = i - usize::from(mode.is_some());
		if index == count {
			let note = "Комментарии и форматирование YAML не сохранятся. Файл останется без изменений до отдельного сохранения.";
			if ui.confirm("Пересобрать черновик?", note)? {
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
	fn web_draft_hides_the_generated_key_in_preview() -> Result<()> {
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
		assert!(!preview.contains(secret));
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
			values.insert("listen".into(), "0.0.0.0:9092".into());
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
