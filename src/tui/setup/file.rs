use anyhow::{Context, Result, ensure};
use nix::unistd::{Gid, Uid, fchown};
use retriever_core::{language::t, tr};
use sha2::{Digest, Sha256};
use std::{
	fs::{File, OpenOptions, Permissions},
	io::{ErrorKind, Read, Write},
	os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
	path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

const MARKER: &str = "# Retriever rollback SHA-256 ";

pub(super) fn backup_path(path: &Path) -> PathBuf {
	let mut name = path.as_os_str().to_owned();
	name.push(".retr.bak");
	name.into()
}

fn open(path: &Path) -> Result<Option<File>> {
	let meta = match path.symlink_metadata() {
		Ok(meta) => meta,
		Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
		Err(e) => return Err(e.into()),
	};
	ensure!(
		meta.is_file() && meta.nlink() == 1,
		tr!(
			"Нужен обычный файл без ссылок · {}",
			"Expected a regular file without links · {}",
			"需要无链接的普通文件 · {}",
			path.display()
		)
	);
	let file = OpenOptions::new()
		.read(true)
		.custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
		.open(path)?;
	let current = file.metadata()?;
	ensure!(
		meta.dev() == current.dev() && meta.ino() == current.ino(),
		tr!(
			"Файл изменился · {}",
			"File changed · {}",
			"文件已更改 · {}",
			path.display()
		)
	);
	Ok(Some(file))
}

pub(super) fn read(path: &Path) -> Result<Option<String>> {
	open(path)?
		.map(std::io::read_to_string)
		.transpose()
		.with_context(|| tr!("Чтение {}", "Reading {}", "正在读取 {}", path.display()))
}

fn fingerprint(yaml: &str) -> String {
	base16ct::lower::encode_string(&Sha256::digest(yaml))
}

pub(super) fn restore(path: &Path, current: &str) -> Result<String> {
	let backup =
		read(&backup_path(path))?.context(t("Нет резервной копии", "No backup", "没有备份"))?;
	let (header, yaml) = backup.split_once('\n').context(t(
		"Неверный формат резервной копии",
		"Invalid backup format",
		"备份格式无效",
	))?;
	ensure!(
		header.strip_prefix(MARKER) == Some(fingerprint(current).as_str()),
		t(
			"После сохранения конфигурация изменилась. Автоматический откат отменён",
			"Configuration changed since the last save. Automatic rollback cancelled",
			"配置在上次保存后已更改。已取消自动回滚"
		)
	);
	Ok(yaml.to_owned())
}

fn prepare(path: &Path, contents: &str) -> Result<NamedTempFile> {
	let mut tmp = NamedTempFile::new_in(path.parent().context(t(
		"Некорректный путь к YAML",
		"Invalid YAML path",
		"YAML 路径无效",
	))?)?;
	tmp.write_all(contents.as_bytes())?;
	tmp.as_file()
		.set_permissions(Permissions::from_mode(0o600))?;
	Ok(tmp)
}

pub(super) fn save(path: &Path, before: Option<&str>, after: &str) -> Result<()> {
	let tmp = prepare(path, after)?;
	let Some(before) = before else {
		tmp.as_file().sync_all()?;
		tmp.persist_noclobber(path)?;
		return Ok(());
	};
	let mut original = open(path)?.context(t(
		"Файл удалён во время настройки",
		"File removed during setup",
		"配置过程中文件已删除",
	))?;
	fs2::FileExt::try_lock_exclusive(&original).context(t(
		"Конфигурация занята",
		"Configuration busy",
		"配置正在使用",
	))?;
	let mut current = String::new();
	original.read_to_string(&mut current)?;
	ensure!(
		current == before,
		t(
			"Файл изменился во время настройки. Откройте его заново",
			"File changed during setup. Reopen it",
			"配置过程中文件已更改。请重新打开"
		)
	);
	if before == after {
		return Ok(());
	}
	let meta = original.metadata()?;
	fchown(
		tmp.as_file(),
		Some(Uid::from_raw(meta.uid())),
		Some(Gid::from_raw(meta.gid())),
	)?;
	tmp.as_file()
		.set_permissions(Permissions::from_mode(meta.mode() & 0o640))?;
	tmp.as_file().sync_all()?;
	let backup = backup_path(path);
	let previous = read(&backup)?;
	ensure!(
		previous
			.as_deref()
			.is_none_or(|old| old.starts_with(MARKER)),
		tr!(
			"Путь занят · {}",
			"Path already in use · {}",
			"路径已占用 · {}",
			backup.display()
		)
	);
	let copy = prepare(
		&backup,
		&format!("{MARKER}{}\n{before}", fingerprint(after)),
	)?;
	copy.as_file().sync_all()?;
	ensure!(
		read(path)?.as_deref() == Some(before),
		t(
			"Файл изменился во время настройки",
			"File changed during setup",
			"配置过程中文件已更改"
		)
	);
	if previous.is_some() {
		copy.persist(&backup)?;
	} else {
		copy.persist_noclobber(&backup)?;
	}
	tmp.persist(path)?;
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::fs;

	#[test]
	fn saves_one_private_backup_and_preserves_service_read_access() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let file = dir.path().join("config.yaml");
		let a = "# сохранить комментарий\ntoken: ${TOKEN}\n";
		let b = "token: ${OTHER}";
		save(&file, None, a)?;
		let mode = |p: &Path| p.metadata().unwrap().mode() & 0o777;
		assert_eq!(mode(&file), 0o600);
		fs::set_permissions(&file, Permissions::from_mode(0o644))?;
		save(&file, Some(a), b)?;
		assert_eq!(mode(&file), 0o640);
		assert_eq!(mode(&backup_path(&file)), 0o600);
		assert_eq!(restore(&file, b)?, a);
		assert!(restore(&file, "edited").is_err());
		save(&file, Some(b), a)?;
		assert_eq!(restore(&file, a)?, b);
		Ok(())
	}

	#[test]
	fn concurrent_edit_and_unrelated_backup_are_untouched() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let file = dir.path().join("config.yaml");
		fs::write(&file, "new")?;
		assert!(save(&file, None, "draft").is_err());
		assert!(save(&file, Some("old"), "draft").is_err());
		let backup = backup_path(&file);
		assert!(!backup.exists());
		fs::write(&backup, "other")?;
		assert!(save(&file, Some("new"), "draft").is_err());
		assert_eq!(read(&file)?.unwrap(), "new");
		assert_eq!(read(&backup)?.unwrap(), "other");
		let link = dir.path().join("alias.yaml");
		std::os::unix::fs::symlink(&file, &link)?;
		assert!(read(&link).is_err());
		assert!(save(&link, Some("new"), "draft").is_err());
		Ok(())
	}
}
