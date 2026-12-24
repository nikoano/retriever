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
			.context("Не определён домашний каталог")?;
		Self::load(dir.join("retriever/environment.json"))
	}

	fn load(path: PathBuf) -> Result<Self> {
		let (saved, revision) = if path.try_exists()? {
			ensure!(
				path.symlink_metadata()?.is_file(),
				"Нужен обычный файл настроек"
			);
			let contents = fs::read(&path)?;
			let saved = serde_json::from_slice(&contents)
				.with_context(|| format!("Некорректный файл {}", path.display()))?;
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
		let dir = self.path.parent().context("Некорректный путь")?;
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
			let previous = fs::File::open(&self.path)
				.context("Не удалось открыть сохранённые настройки окружения")?;
			previous
				.try_lock()
				.context("Настройки заняты другим процессом")?;
			ensure!(
				revision == <[u8; 32]>::from(Sha256::digest(fs::read(&self.path)?)),
				"Настройки окружения изменились. Откройте раздел заново"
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
				"Файл настроек Окружения нельзя использовать как конфигурацию клиента"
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
					restore(done).context("Откат выполнен частично. Копии сохранены")?;
				}
				if plan.check().is_ok() {
					self.save(previous).context(
						"Настройки клиентов возвращены, старые копии восстановить не удалось",
					)?;
				}
				return Err(error).context(plan.tool.name());
			}
		}
		Ok(())
	}

	pub fn undo(&mut self, ui: &mut Ui) -> Result<()> {
		let tools = self.saved.backups.keys().copied().collect::<Vec<_>>();
		if tools.is_empty() {
			return ui.show("Откат", "Нет сохранённых копий");
		}
		let items = tools.iter().map(|t| t.name()).collect::<Vec<_>>();
		if let Some(i) = ui.menu("Откат · последняя запись", &items, 0)? {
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
				notes.push(format!(
					"{} · пропущено последующих правок и связанных полей: {}",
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
						"замена · "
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
			ui.show("Проверка изменений", &notes.join("\n"))?;
		}
		if rows.is_empty() {
			ui.show("Просмотр", "Нет изменений")?;
			return Ok(false);
		}
		while ui.select(
			"Изменения · связанные поля выбираются вместе",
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
							" · удаление файла"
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
				ui.show("Просмотр", "Нет выбранных изменений")?;
				continue;
			}
			summary.insert_str(
				0,
				&format!(
					"Формы и последняя копия сохраняются без шифрования в {}. Файлы могут содержать пароли.\n\n",
					self.path.display()
				),
			);
			if ui.confirm("Записать изменения?", &summary)? {
				self.apply(reviews)?;
				ui.show(
					"Окружение",
					"Изменения записаны. Предыдущее состояние доступно в разделе «Откат».",
				)?;
				return Ok(true);
			}
		}
		Ok(false)
	}
}

fn restore(plan: &Approved) -> Result<()> {
	let review = Review::undo(plan.tool, &plan.backup)?;
	ensure!(review.skipped == 0, "После записи файлы изменились");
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
					"Разные правки {} у {} и {}. Настройте их по отдельности",
					file.path.display(),
					owner.name(),
					review.tool.name()
				);
				notes.push(format!(
					"{} и {} · общий файл {}. Изменения и откат доступны у {}",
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
