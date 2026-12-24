mod file;
mod form;

use super::Ui;
use crate::wizard;
use anyhow::{Result, ensure};
use retriever_core::{engine, fields};
use serde_json::Value;
use std::path::Path;

fn document(yaml: &str) -> Result<Value> {
	let root: Value =
		noyalib::from_str(yaml).map_err(|e| anyhow::anyhow!("Ошибка YAML · {:?}", e.location()))?;
	ensure!(root.is_object(), "Ожидается конфигурация YAML");
	Ok(root)
}

fn preview(yaml: &str) -> Result<String> {
	fn hide(value: &mut Value, parent: &str) {
		match value {
			Value::Object(entries) => {
				for (name, field) in entries {
					if fields::secret(&[parent, name]) {
						*field = Value::String("••••••".into());
					} else {
						hide(field, name);
					}
				}
			}
			Value::Array(items) => {
				for item in items {
					hide(item, parent);
				}
			}
			_ => (),
		}
	}
	let mut root = document(yaml)?;
	hide(&mut root, "");
	Ok(noyalib::to_string(&root)?)
}

fn summary(yaml: &str, check: bool) -> Result<String> {
	let value = engine::document(yaml)?;
	let layout = engine::describe(&value)?;
	if check {
		engine::validate(&value)?;
	}
	let mut lines = Vec::new();
	let external = wizard::external(yaml)?;
	if !external.is_empty() {
		lines.push(format!(
			"Доступны из сети · {}\nНужна проверка авторизации и сетевых ограничений.",
			external.join(", ")
		));
	}
	for entry in layout.entries {
		let mut line = format!("{} · {} · {}", entry.name, entry.kind, entry.listen);
		if !entry.via.is_empty() {
			line.push_str(&format!(" → {}", entry.via.join(", ")));
		}
		lines.push(line);
	}
	for (name, kind) in layout.exits {
		lines.push(format!("Выход · {name} · {kind}"));
	}
	if value.get("telegram").is_some() {
		lines.push("Администраторы бота Telegram получат управление и доступ к секретам.".into());
	}
	Ok(lines.join("\n"))
}

pub(super) fn doctor(ui: &mut Ui, yaml: &str) -> Result<()> {
	let value = engine::document(yaml)?;
	ui.status("Doctor · проверка выходов через сеть…")?;
	let results = ui.block_on(engine::diagnose(&value))?;
	ui.show("Doctor", &results.join("\n"))
}

fn review(ui: &mut Ui, yaml: &str, path: &Path, check: bool) -> Result<String> {
	ui.status("Проверка конфигурации…")?;
	let result = ui.block_on(async { summary(yaml, check) });
	if path.starts_with("/etc/retriever") {
		result.map_err(|e| {
			e.context(
				"Проверка в текущем каталоге. Для файлов службы рекомендуются абсолютные пути",
			)
		})
	} else {
		result
	}
}

fn approve(
	ui: &mut Ui,
	path: &Path,
	install: bool,
	before: Option<&str>,
	draft: &str,
) -> Result<bool> {
	let changed = before != Some(draft);
	ensure!(changed || install, "Изменений нет");
	let info = review(ui, draft, path, changed)?;
	let mut details = format!("{}\n{info}", path.display());
	if changed && before.is_some() {
		details.push_str(&format!(
			"\nПредыдущая версия заменит копию {}.",
			file::backup_path(path).display()
		));
	}
	if install {
		details.push_str(
			"\nУстановщик проверит YAML от имени пользователя службы и запустит экземпляр.",
		);
	}
	let title = match (install, changed) {
		(true, false) => "Установить с действующим YAML?",
		(true, true) => "Сохранить YAML и установить службу?",
		(false, _) => "Сохранить YAML?",
	};
	if !ui.confirm(title, &details)? {
		return Ok(false);
	}
	if changed {
		file::save(path, before, draft)?;
	} else {
		ensure!(
			file::read(path)?.as_deref() == before,
			"Файл изменился во время настройки"
		);
	}
	Ok(true)
}

fn new_draft(ui: &mut Ui) -> Result<Option<String>> {
	while let Some(yaml) = form::scenario(ui, "")? {
		match form::extras(ui, &yaml) {
			Ok(Some(draft)) => return Ok(Some(draft)),
			Ok(None) => (),
			Err(error) => {
				ui.error(error)?;
				return Ok(Some(yaml));
			}
		}
	}
	Ok(None)
}

pub(super) fn run(ui: &mut Ui, path: &Path, install: bool) -> Result<bool> {
	let original = file::read(path)?;
	let before = original.as_deref();
	let mut draft = match before {
		Some(yaml) if !yaml.trim().is_empty() => yaml.to_owned(),
		_ => {
			let Some(yaml) = new_draft(ui)? else {
				return Ok(false);
			};
			yaml
		}
	};
	let title = format!("Настройка · {}", path.display());
	let mut selected = usize::from(!install && before == Some(draft.as_str()));
	loop {
		let mut items = vec![
			if install {
				"Проверить и установить"
			} else {
				"Проверить и сохранить"
			},
			"Редактировать YAML с секретами в $EDITOR",
			"Добавить вход или выход",
			"Веб-статистика, Prometheus и Telegram",
			"Предпросмотр YAML со скрытыми секретами",
			"Проверить конфигурацию",
			"Doctor · проверить выходы через сеть",
			"Создать заново",
		];
		if before.is_some() && file::backup_path(path).exists() {
			items.push("Загрузить резервную копию в черновик");
		}
		let Some(index) = ui.menu(&title, &items, selected.min(items.len() - 1))? else {
			return Ok(false);
		};
		selected = index;
		let result = match index {
			0 => match approve(ui, path, install, before, &draft) {
				Ok(true) => return Ok(true),
				Ok(false) => continue,
				Err(e) => Err(e),
			},
			1 => ui.edit(&draft).map(Some),
			2 | 3 => {
				if !ui.confirm("Дополнить черновик?", "Мастер пересоберёт YAML. Комментарии и форматирование не сохранятся. Для точечной правки доступен редактор.")? {
					continue;
				}
				if index == 2 {
					form::scenario(ui, &draft)
				} else {
					form::extras(ui, &draft)
				}
			}
			4 => preview(&draft)
				.and_then(|text| ui.show("Предпросмотр YAML", &text))
				.map(|_| None),
			5 => review(ui, &draft, path, true)
				.and_then(|text| ui.show("Проверка пройдена", &text))
				.map(|_| None),
			6 => doctor(ui, &draft).map(|_| None),
			7 => new_draft(ui),
			_ => file::restore(path, before.unwrap_or_default()).map(Some),
		};
		match result {
			Ok(Some(next)) => {
				draft = next;
				selected = 0;
			}
			Ok(None) => (),
			Err(e) => ui.error(e)?,
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn preview_masks_nested_credentials_and_does_not_expand_environment() -> Result<()> {
		let yaml = "listeners: [{name: '${NAME}', auth: {password: 'one'}, reality: {privateKey: 'two'}}]\nmanagement: {hub: {readers: [{token: 'three'}]}}";
		let text = preview(yaml)?;
		assert!(text.contains("${NAME}"));
		for secret in ["one", "two", "three"] {
			assert!(!text.contains(secret));
		}
		Ok(())
	}

	#[test]
	fn review_identifies_network_exposure_and_rejects_open_proxy() -> Result<()> {
		let yaml = "upstreams: [{type: direct}]\nsocks: {listen: '0.0.0.0:1080', auth: {username: reader,password: secret}}";
		let text = summary(yaml, false)?;
		assert!(text.contains("Доступны из сети"));
		assert!(!text.contains("secret"));
		assert!(
			summary(
				&retriever_core::SAMPLE.replace("127.0.0.1", "0.0.0.0"),
				false
			)
			.is_err()
		);
		Ok(())
	}
}
