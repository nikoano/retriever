use super::*;
use crate::clients::{Approved, Review, Saved};
use sha2::{Digest, Sha256};
use std::io::Write;

pub(super) struct Store {
	path: PathBuf,
	pub saved: Saved,
	revision: Option<[u8; 32]>,
}

impl Store {
	pub fn open() -> Result<Self> {
		let dir = env::var_os("XDG_CONFIG_HOME")
			.map(PathBuf::from)
			.filter(|p| p.is_absolute())
			.or_else(|| env::home_dir().map(|p| p.join(".config")))
			.context(t(
				"Не определён домашний каталог",
				"Cannot determine the home directory",
				"无法确定主目录",
			))?;
		Self::load(dir.join("retriever/environment.json"))
	}

	fn load(path: PathBuf) -> Result<Self> {
		let (saved, revision) = if path.try_exists()? {
			ensure!(
				path.symlink_metadata()?.is_file(),
				t(
					"Нужен обычный файл настроек",
					"Settings must be in a regular file",
					"设置文件必须是普通文件"
				)
			);
			let contents = fs::read(&path)?;
			let saved = serde_json::from_slice(&contents).with_context(|| {
				tr!(
					"Некорректный файл {}",
					"Invalid file {}",
					"文件无效 {}",
					path.display()
				)
			})?;
			(saved, Some(Sha256::digest(contents).into()))
		} else {
			(Saved::default(), None)
		};
		Ok(Self {
			path,
			saved,
			revision,
		})
	}

	pub fn save(&mut self, next: Saved) -> Result<Saved> {
		let dir = self
			.path
			.parent()
			.context(t("Некорректный путь", "Invalid path", "路径无效"))?;
		let mut builder = fs::DirBuilder::new();
		#[cfg(unix)]
		{
			use std::os::unix::fs::DirBuilderExt;
			builder.mode(0o700);
		}
		builder.recursive(true).create(dir)?;
		let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
		let contents = serde_json::to_vec(&next)?;
		tmp.write_all(&contents)?;
		tmp.as_file().sync_all()?;
		if let Some(revision) = self.revision {
			let previous = fs::File::open(&self.path).context(t(
				"Не удалось открыть сохранённые настройки окружения",
				"Could not open saved environment settings",
				"无法打开已保存的环境设置",
			))?;
			previous.try_lock().context(t(
				"Настройки заняты другим процессом",
				"Another process is using the settings",
				"其他进程正在使用这些设置",
			))?;
			ensure!(
				revision == <[u8; 32]>::from(Sha256::digest(fs::read(&self.path)?)),
				t(
					"Настройки окружения изменились. Откройте раздел заново",
					"Environment settings changed. Reopen this section",
					"环境设置已更改。请重新打开此页"
				)
			);
			tmp.persist(&self.path)?;
		} else {
			tmp.persist_noclobber(&self.path)?;
		}
		self.revision = Some(Sha256::digest(contents).into());
		Ok(std::mem::replace(&mut self.saved, next))
	}

	fn apply(&mut self, changes: Vec<Review>) -> Result<()> {
		let mut next = self.saved.clone();
		let mut plans = Vec::new();
		for review in changes {
			ensure!(
				review.files.iter().all(|f| f.path != self.path),
				t(
					"Файл настроек Окружения нельзя использовать как конфигурацию клиента",
					"The environment settings file cannot be used as a client configuration",
					"不能将环境设置文件用作客户端配置"
				)
			);
			if review.count() == 0 {
				continue;
			}
			let plan = review.approve()?;
			plan.check()?;
			if let Some(form) = &plan.form {
				next.forms.insert(plan.tool, form.clone());
			}
			next.backups.insert(plan.tool, plan.backup.clone());
			plans.push(plan);
		}
		let previous = self.save(next)?;
		for (i, plan) in plans.iter().enumerate() {
			if let Err(error) = plan.write() {
				for done in plans[..i].iter().rev() {
					restore(done).context(t(
						"Откат выполнен частично. Копии сохранены",
						"Rollback incomplete. Backups retained",
						"回滚未完成。已保留备份",
					))?;
				}
				if plan.check().is_ok() {
					self.save(previous).context(t(
						"Настройки клиентов возвращены, старые копии восстановить не удалось",
						"Client settings restored, but previous backups could not be restored",
						"已还原客户端设置，但无法还原之前的备份",
					))?;
				}
				return Err(error).context(plan.tool.name());
			}
		}
		Ok(())
	}

	pub fn undo(&mut self, ui: &mut Ui) -> Result<()> {
		let tools = self.saved.backups.keys().copied().collect::<Vec<_>>();
		if tools.is_empty() {
			return ui.show(
				t("Откат", "Rollback", "回滚"),
				t(
					"Нет сохранённых копий",
					"No saved backups",
					"没有已保存的备份",
				),
			);
		}
		let items = tools.iter().map(|t| t.name()).collect::<Vec<_>>();
		if let Some(i) = ui.menu(
			t(
				"Откат · последняя запись",
				"Rollback · last save",
				"回滚 · 上次保存",
			),
			&items,
			0,
		)? {
			let tool = tools[i];
			let review = Review::undo(tool, &self.saved.backups[&tool])?;
			self.review(ui, vec![review], true)?;
		}
		Ok(())
	}

	pub fn review(&mut self, ui: &mut Ui, mut reviews: Vec<Review>, undo: bool) -> Result<bool> {
		let mut notes = Vec::new();
		for r in &reviews {
			if r.skipped > 0 {
				notes.push(tr!(
					"{} · пропущено последующих правок и связанных полей: {}",
					"{} · skipped later edits and related fields · {}",
					"{} · 已跳过后续更改和关联字段 · {}",
					r.tool.name(),
					r.skipped
				));
			}
		}
		combine(&mut reviews, &mut notes)?;
		let mut rows = vec![];
		let mut selected = vec![];
		for r in &reviews {
			for file in &r.files {
				for change in &file.changes {
					selected.push(change.selected);
					let action = if change.conflict() && !undo {
						t("замена · ", "replace · ", "替换 · ")
					} else {
						""
					};
					rows.push(format!(
						"{} · {action}{} · {} · {}",
						r.tool.name(),
						change.label(),
						change.diff(undo).replace('\n', "  "),
						file.path.display()
					));
				}
			}
		}
		if !notes.is_empty() {
			ui.show(
				t("Проверка изменений", "Review changes", "检查更改"),
				&notes.join("\n"),
			)?;
		}
		if rows.is_empty() {
			ui.show(
				t("Просмотр", "Preview", "预览"),
				t("Нет изменений", "No changes", "没有更改"),
			)?;
			return Ok(false);
		}
		while ui.select(
			t(
				"Изменения · связанные поля выбираются вместе",
				"Changes · select related fields together",
				"更改 · 一起选择关联字段",
			),
			&rows,
			&mut selected,
		)? {
			let mut flags = selected.iter();
			let mut summary = String::new();
			let mut valid = true;
			for r in &mut reviews {
				for file in &mut r.files {
					let mut diff = String::new();
					for c in &mut file.changes {
						c.selected = *flags.next().unwrap();
						if c.selected {
							diff.push_str(&format!("{}\n{}\n", c.label(), c.diff(undo)));
						}
					}
					if !diff.is_empty() {
						let note = if file.removes_file() {
							t(" · удаление файла", " · delete file", " · 删除文件")
						} else {
							""
						};
						summary.push_str(&format!(
							"{} · {}{note}\n{diff}\n",
							r.tool.name(),
							file.path.display()
						));
					}
				}
				if r.count() > 0
					&& let Err(error) = r.approve()
				{
					ui.error(error.context(r.tool.name()))?;
					valid = false;
					break;
				}
			}
			if !valid {
				continue;
			}
			if summary.is_empty() {
				ui.show(
					t("Просмотр", "Preview", "预览"),
					t(
						"Нет выбранных изменений",
						"No changes selected",
						"未选择更改",
					),
				)?;
				continue;
			}
			summary.insert_str(
				0,
				&tr!(
					"Формы и последняя копия сохраняются без шифрования в {}. Файлы могут содержать пароли.\n\n",
					"Forms and the latest backup are saved without encryption in {}. Files may contain passwords.\n\n",
					"表单和最新备份将以明文保存到 {}。文件可能包含密码。\n\n",
					self.path.display()
				),
			);
			if ui.confirm(
				t("Записать изменения?", "Save changes?", "保存更改？"),
				&summary,
			)? {
				self.apply(reviews)?;
				ui.show(
					t("Окружение", "Environment", "环境"),
					t(
						"Изменения записаны. Предыдущее состояние доступно в разделе «Откат».",
						"Changes saved. Restore the previous state under Rollback.",
						"更改已保存。可在“回滚”中恢复之前的状态。",
					),
				)?;
				return Ok(true);
			}
		}
		Ok(false)
	}
}

fn restore(plan: &Approved) -> Result<()> {
	let review = Review::undo(plan.tool, &plan.backup)?;
	ensure!(
		review.skipped == 0,
		t(
			"После записи файлы изменились",
			"Files changed after saving",
			"文件在保存后已更改"
		)
	);
	review.approve()?.write()
}

// npm и pnpm используют один .npmrc, pip, uv и Go могут использовать один .netrc.
fn combine(reviews: &mut [Review], notes: &mut Vec<String>) -> Result<()> {
	for i in 0..reviews.len() {
		let (previous, next) = reviews.split_at_mut(i);
		let review = &mut next[0];
		let mut unique = vec![];
		for file in review.files.drain(..) {
			if let Some((owner, original)) = previous.iter().find_map(|r| {
				r.files
					.iter()
					.find(|f| f.path == file.path)
					.map(|f| (r.tool, f))
			}) {
				ensure!(
					original == &file,
					tr!(
						"Разные правки {} у {} и {}. Настройте их по отдельности",
						"Conflicting edits to {} for {} and {}. Configure them separately",
						"{} 的更改在 {} 和 {} 中存在冲突。请分别配置",
						file.path.display(),
						owner.name(),
						review.tool.name()
					)
				);
				notes.push(tr!(
					"{} и {} · общий файл {}. Изменения и откат доступны у {}",
					"{} and {} share {}. Manage changes and rollback under {}",
					"{} 和 {} 共用文件 {}。请在 {} 中管理更改和回滚",
					owner.name(),
					review.tool.name(),
					file.path.display(),
					owner.name()
				));
			} else {
				unique.push(file);
			}
		}
		review.files = unique;
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	use retriever_core::language::Language;

	#[test]
	fn invalid_environment_and_client_path_collision_are_localized() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let path = dir.path().join("environment.json");
		let form = Form {
			config: path.display().to_string(),
			mirror: "https://mirror.example.org".into(),
			..Default::default()
		};
		for (lang, invalid, collision) in [
			(Language::Ru, "Некорректный файл", "нельзя использовать"),
			(Language::En, "Invalid file", "cannot be used"),
			(Language::Zh, "文件无效", "不能将环境设置文件"),
		] {
			lang.sync_scope(|| -> Result<()> {
				let mut store = Store::load(path.clone())?;
				let error = store.apply(vec![form.preview(Tool::Npm)?]).unwrap_err();
				assert!(error.to_string().contains(collision));
				assert!(!path.exists());
				fs::write(&path, "broken")?;
				let Err(error) = Store::load(path.clone()) else {
					panic!("Повреждённые настройки приняты");
				};
				assert_eq!(error.to_string(), format!("{invalid} {}", path.display()));
				fs::remove_file(&path)?;
				Ok(())
			})?;
		}
		Ok(())
	}

	#[test]
	fn shared_config_is_written_once_and_can_be_reverted() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let path = dir.path().join(".npmrc");
		let state = dir.path().join("environment.json");
		let mut store = Store::load(state.clone())?;
		let form = Form {
			config: path.display().to_string(),
			mirror: "https://mirror.example.org".into(),
			..Default::default()
		};
		let mut reviews = [form.preview(Tool::Npm)?, form.preview(Tool::Pnpm)?];
		combine(&mut reviews, &mut vec![])?;
		assert_eq!(reviews[1].count(), 0);
		store.apply(Vec::from(reviews))?;
		assert!(fs::read_to_string(&path)?.contains("mirror.example.org"));
		#[cfg(unix)]
		{
			use std::os::unix::fs::PermissionsExt;
			assert_eq!(fs::metadata(&state)?.permissions().mode() & 0o077, 0);
		}
		let mut store = Store::load(state)?;
		let undo = Review::undo(Tool::Npm, &store.saved.backups[&Tool::Npm])?;
		store.apply(vec![undo])?;
		assert!(!path.exists());
		Ok(())
	}

	#[test]
	fn conflicts_are_rejected_before_writing() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let path = dir.path().join(".npmrc");
		let mut form = Form {
			config: path.display().to_string(),
			mirror: "https://one.example.org".into(),
			..Default::default()
		};
		let npm = form.preview(Tool::Npm)?;
		form.mirror = "https://two.example.org".into();
		assert!(combine(&mut [npm, form.preview(Tool::Pnpm)?], &mut vec![]).is_err());
		assert!(!path.exists());
		Ok(())
	}

	#[test]
	fn failed_batch_restores_prior_clients() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let file = dir.path().join("client");
		let mut store = Store::load(dir.path().join("environment.json"))?;
		let mut form = Form {
			config: file.display().to_string(),
			mirror: "https://mirror.example.org".into(),
			..Default::default()
		};
		let first = form.preview(Tool::Npm)?;
		form.config = file.join("config").display().to_string();
		let second = form.preview(Tool::Pnpm)?;
		assert!(store.apply(vec![first, second]).is_err());
		assert!(!file.exists());
		assert!(store.saved.backups.is_empty());
		Ok(())
	}

	#[test]
	fn reloaded_state_accepts_formatting_but_not_disappearing_files() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let path = dir.path().join("environment.json");
		fs::write(&path, serde_json::to_vec_pretty(&Saved::default())?)?;
		let mut store = Store::load(path.clone())?;
		store.save(Saved::default())?;
		fs::remove_file(&path)?;
		assert!(store.save(Saved::default()).is_err());
		assert!(!path.exists());
		Ok(())
	}

	#[test]
	fn stale_session_cannot_replace_backups() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let path = dir.path().join("environment.json");
		let mut first = Store::load(path.clone())?;
		let mut second = Store::load(path.clone())?;
		let mut next = first.saved.clone();
		next.forms.insert(Tool::Docker, Form::default());
		first.save(next)?;
		assert!(second.save(Saved::default()).is_err());
		assert!(Store::load(path)?.saved.forms.contains_key(&Tool::Docker));
		Ok(())
	}
}
