mod download;
#[cfg(target_os = "linux")]
#[path = "install/linux.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "install/macos.rs"]
mod platform;
#[cfg(windows)]
#[path = "install/windows.rs"]
mod platform;

use anyhow::{Context, Result, bail, ensure};
use semver::Version;
use std::io;
use std::{
	env,
	fs::{self, File},
	path::{Path, PathBuf},
	process::Command,
	thread,
	time::{Duration, Instant},
};
use tempfile::TempDir;

pub use download::{Prepared, check, prepare_update};
#[cfg(windows)]
pub use platform::{autostart, autostart_enabled};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const WORKER: &str = "--desktop-maintenance";
const RESTART: &str = "--desktop-restarted";
const PREFIX: &str = "stage-";
const RANDOM: usize = 24;
// Запуск служб может занимать до 180 секунд, в том числе при получении сертификата.
const START_LIMIT: Duration = Duration::from_secs(210);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
	#[cfg(target_os = "linux")]
	AppImage,
	#[cfg(target_os = "linux")]
	Deb,
	#[cfg(target_os = "linux")]
	Rpm,
	#[cfg(target_os = "macos")]
	Dmg,
	#[cfg(windows)]
	Msi,
	#[cfg(windows)]
	Portable,
}
impl Format {
	fn asset(self) -> Result<String> {
		let arch = match env::consts::ARCH {
			"x86_64" => "amd64",
			"aarch64" => "arm64",
			_ => bail!("Нет пакета для этой архитектуры"),
		};
		let (os, extension) = match self {
			#[cfg(target_os = "linux")]
			Self::AppImage => ("linux", "AppImage"),
			#[cfg(target_os = "linux")]
			Self::Deb => ("linux", "deb"),
			#[cfg(target_os = "linux")]
			Self::Rpm => ("linux", "rpm"),
			#[cfg(target_os = "macos")]
			Self::Dmg => ("macos", "dmg"),
			#[cfg(windows)]
			Self::Msi => ("windows", "msi"),
			#[cfg(windows)]
			Self::Portable => return Ok(format!("retriever-desktop-windows-{arch}-portable.exe")),
		};
		Ok(format!("retriever-desktop-{os}-{arch}.{extension}"))
	}
}

fn background(path: &Path) -> Command {
	#[cfg(windows)]
	{
		use std::os::windows::process::CommandExt;
		let mut cmd = Command::new(path);
		cmd.creation_flags(0x0800_0000);
		cmd
	}
	#[cfg(not(windows))]
	Command::new(path)
}

#[cfg(not(windows))]
fn updates() -> Result<PathBuf> {
	Ok(crate::store::directory()?.join("updates"))
}
#[cfg(windows)]
use platform::updates;

fn stage() -> Result<TempDir> {
	let base = updates()?;
	fs::create_dir_all(&base)?;
	Ok(tempfile::Builder::new()
		.prefix(PREFIX)
		.rand_bytes(RANDOM)
		.tempdir_in(base)?)
}

pub(crate) fn stage_name(name: &str) -> Result<String, String> {
	if name
		.strip_prefix(PREFIX)
		.is_some_and(|s| s.len() == RANDOM && s.bytes().all(|c| c.is_ascii_alphanumeric()))
	{
		Ok(name.to_owned())
	} else {
		Err("Неверный идентификатор обновления".into())
	}
}

fn stage_path(name: &str) -> Result<PathBuf> {
	stage_name(name).map_err(anyhow::Error::msg)?;
	let dir = updates()?.join(name);
	ensure!(
		dir.symlink_metadata()?.file_type().is_dir(),
		"Отсутствует каталог обновления"
	);
	Ok(dir)
}

fn lock(path: &Path, wait: Duration) -> Result<File> {
	let file = File::options()
		.read(true)
		.write(true)
		.create(true)
		.truncate(false)
		.open(path)?;
	let start = Instant::now();
	loop {
		match fs2::FileExt::try_lock_exclusive(&file) {
			Ok(()) => return Ok(file),
			Err(e)
				if start.elapsed() < wait
					&& e.raw_os_error() == fs2::lock_contended_error().raw_os_error() =>
			{
				thread::sleep(Duration::from_millis(100))
			}
			Err(e) => return Err(e.into()),
		}
	}
}

fn operation_lock() -> Result<File> {
	let dir = updates()?;
	fs::create_dir_all(&dir)?;
	lock(&dir.join(".lock"), Duration::from_secs(2))
		.context("Установка или обновление уже выполняется")
}

#[cfg(not(windows))]
fn delegate(dir: TempDir, action: &str) -> Result<()> {
	let name = dir
		.path()
		.file_name()
		.and_then(|s| s.to_str())
		.context("Неверное имя каталога")?;
	let helper = platform::executable()?;
	Command::new(helper)
		.current_dir(updates()?)
		.args([WORKER, action, name])
		.spawn()
		.context("Не удалось запустить обновление")?;
	let _ = dir.keep();
	Ok(())
}

fn maintain(action: &str, dir: &Path) -> Result<()> {
	let _guard = operation_lock()?;
	let data = crate::store::directory()?;
	fs::create_dir_all(&data)?;
	// Родитель завершает сессии, восстанавливает системные настройки и освобождает профиль.
	let profile = lock(&data.join(".lock"), START_LIMIT)
		.context("Завершите запущенный Retriever Desktop перед установкой")?;
	drop(profile);
	let v = download::version(action.strip_prefix('v').context("Неверная команда")?)?;
	ensure!(v > download::version(VERSION)?, "Версия устарела");
	let asset = platform::format()?.asset()?;
	// Повторная проверка не требует работающего локального прокси и не доверяет аргументам процесса.
	download::verify_offline(dir, &v)?;
	download::validate(dir, &asset)?;
	platform::apply(dir, &dir.join(asset), &v)
}

pub fn startup(launch: &crate::Launch) -> Result<bool> {
	if let [action, name] = launch.desktop_maintenance.as_slice() {
		let dir = stage_path(name)?;
		#[cfg(windows)]
		platform::validate_worker()?;
		let result = maintain(action, &dir);
		let _ = fs::remove_dir_all(&dir);
		return result.map(|_| true);
	}
	if let Some(name) = &launch.desktop_restarted {
		stage_path(name)?;
		return Ok(false);
	}
	let _guard = operation_lock()?;
	Ok(false)
}

fn signal(restart: Option<&str>, marker: &str) -> Result<bool> {
	let Some(name) = restart else {
		return Ok(false);
	};
	File::create_new(stage_path(name)?.join(marker))?;
	Ok(true)
}

pub fn ready(restart: Option<&str>) -> Result<()> {
	signal(restart, "ready").map(|_| ())
}

pub fn failed(restart: Option<&str>) -> Result<bool> {
	signal(restart, "failed")
}

fn start(exe: &Path, work: &Path) -> Result<()> {
	let ready = work.join("ready");
	let failed = work.join("failed");
	ensure!(
		!ready.try_exists()? && !failed.try_exists()?,
		"Перезапуск уже выполнялся"
	);
	let mut child = Command::new(exe)
		.arg(RESTART)
		.arg(work.file_name().unwrap())
		.spawn()?;
	let start = Instant::now();
	loop {
		let exited = child.try_wait()?.is_some();
		if !exited && !failed.is_file() && ready.is_file() {
			return Ok(());
		}
		if exited || start.elapsed() >= START_LIMIT {
			if !exited {
				child.kill()?;
				child.wait()?;
			}
			// Дождались завершения процесса, в том числе освобождения .lock и запущенного EXE.
			if failed.is_file() {
				bail!("Новая версия не смогла запустить сохранённый профиль");
			}
			bail!("Новая версия не подтвердила запуск");
		}
		thread::sleep(Duration::from_millis(100));
	}
}

// Старый и новый файлы лежат на одном томе. Метаданные откатываются только после файлов.
fn replace(
	staged: &Path,
	destination: &Path,
	launch: impl FnOnce() -> Result<()>,
	restore: impl FnOnce() -> Result<()>,
) -> Result<()> {
	let folder = destination.parent().context("Нет родительского каталога")?;
	let backup = tempfile::tempdir_in(folder)?;
	let saved = backup.path().join("previous");
	let existing = destination.try_exists()?;
	if existing {
		ensure!(
			!destination.symlink_metadata()?.file_type().is_symlink(),
			"Ссылка вместо установленного приложения"
		);
		#[cfg(windows)]
		{
			// После освобождения профиля прежний процесс ещё может удерживать EXE.
			let until = Instant::now() + Duration::from_secs(10);
			loop {
				match fs::rename(destination, &saved) {
					Ok(()) => break,
					Err(e)
						if matches!(e.raw_os_error(), Some(5 | 32)) && Instant::now() < until =>
					{
						thread::sleep(Duration::from_millis(100))
					}
					Err(e) => return Err(e.into()),
				}
			}
		}
		#[cfg(not(windows))]
		fs::rename(destination, &saved)?;
	}
	let installed = fs::rename(staged, destination);
	let launched = installed.is_ok();
	let result = installed
		.map_err(anyhow::Error::from)
		.and_then(|_| launch());
	if let Err(error) = result {
		let rollback = || -> io::Result<()> {
			if launched && destination.try_exists()? {
				fs::rename(destination, staged)?;
			}
			if existing {
				fs::rename(&saved, destination)?;
			}
			Ok(())
		};
		if let Err(reason) = rollback() {
			if existing {
				let path = backup.keep().join("previous");
				return Err(error.context(format!(
					"Не удалось вернуть предыдущую версию. Копия в {}. {reason}",
					path.display()
				)));
			}
			return Err(error.context(format!("Не удалось убрать новую версию. {reason}")));
		}
		if launched && let Err(reason) = restore() {
			return Err(error.context(format!(
				"Не удалось восстановить параметры приложения. {reason}"
			)));
		}
		return Err(error);
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	use crate::Launch;
	use clap::{Parser, error::ErrorKind};

	#[test]
	fn cli_keeps_version_output_and_hides_internal_modes() {
		for flag in ["--version", "-V"] {
			let output = Launch::try_parse_from(["renamed-app", flag]).unwrap_err();
			assert_eq!(output.kind(), ErrorKind::DisplayVersion);
			assert_eq!(
				output.to_string().trim(),
				format!("retriever-desktop {VERSION}")
			);
		}
		let help = Launch::try_parse_from(["retriever-desktop", "--help"]).unwrap_err();
		assert_eq!(help.kind(), ErrorKind::DisplayHelp);
		for flag in [WORKER, RESTART, "--autostart"] {
			assert!(!help.to_string().contains(flag));
		}
	}

	#[cfg(not(windows))]
	#[test]
	fn automatic_launch_and_restart_are_distinct() -> Result<()> {
		let app = "retriever-desktop";
		assert!(!Launch::try_parse_from([app])?.autostart);
		let args = Launch::try_parse_from([app, "--autostart"])?;
		assert!(args.autostart && args.desktop_restarted.is_none());
		ready(None)?;
		assert!(!failed(None)?);
		let name = "stage-0123456789ABCDEFGHIJKLMN";
		let args = Launch::try_parse_from([app, RESTART, name])?;
		assert_eq!(args.desktop_restarted.as_deref(), Some(name));
		assert!(args.desktop_maintenance.is_empty());
		let args = Launch::try_parse_from([app, WORKER, "v1.2.3", name])?;
		assert_eq!(args.desktop_maintenance, ["v1.2.3", name]);
		assert!(args.desktop_restarted.is_none());
		Ok(())
	}

	#[test]
	fn reject_partial_or_conflicting_updater_commands() {
		for args in [
			vec![WORKER],
			vec![WORKER, "install"],
			vec![WORKER, "remove", "stage", "extra"],
			vec![RESTART],
			vec![RESTART, "stage", "extra"],
			vec![WORKER, "remove", "stage", RESTART, "stage"],
			vec![WORKER, "remove", "stage", WORKER, "purge", "stage"],
			vec![RESTART, "stage", "--autostart"],
			vec!["--unknown"],
		] {
			assert!(
				Launch::try_parse_from(std::iter::once("retriever-desktop").chain(args)).is_err()
			);
		}
	}

	#[cfg(unix)]
	#[test]
	fn cli_preserves_startup_with_non_utf8_executable_name() -> Result<()> {
		use std::{ffi::OsString, os::unix::ffi::OsStringExt};
		let exe = OsString::from_vec(b"retriever-\xff".to_vec());
		let args = Launch::try_parse_from([exe, "--autostart".into()])?;
		assert!(args.autostart);
		Ok(())
	}

	#[cfg(not(windows))]
	#[test]
	fn failed_restart_restores_previous_binary() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let app = dir.path().join("app");
		let next = dir.path().join("stage");
		fs::write(&app, b"old")?;
		fs::write(&next, b"new")?;
		let mut restored = false;
		let result = replace(
			&next,
			&app,
			|| {
				assert_eq!(fs::read(&app)?, b"new");
				bail!("startup failed")
			},
			|| {
				assert_eq!(fs::read(&app)?, b"old");
				restored = true;
				Ok(())
			},
		);
		assert!(result.is_err() && restored);
		replace(&next, &app, || Ok(()), || panic!("успешная замена"))?;
		assert_eq!(fs::read(&app)?, b"new");
		Ok(())
	}

	#[cfg(not(windows))]
	#[test]
	fn failed_restore_keeps_backup_and_never_relabels_the_wrong_binary() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let app = dir.path().join("app");
		let next = dir.path().join("stage");
		fs::write(&app, b"old")?;
		fs::write(&next, b"new")?;
		let error = replace(
			&next,
			&app,
			|| {
				// Временный путь больше не принимает файл. Должны сохраниться обе версии.
				fs::create_dir(&next)?;
				bail!("startup failed")
			},
			|| panic!("нельзя менять версию до восстановления файла"),
		)
		.unwrap_err();
		assert_eq!(fs::read(&app)?, b"new");
		let copy = fs::read_dir(dir.path())?
			.flatten()
			.map(|e| e.path().join("previous"))
			.find(|p| p.is_file())
			.context("нет резервной копии")?;
		assert_eq!(fs::read(&copy)?, b"old");
		assert!(error.to_string().contains(copy.to_string_lossy().as_ref()));
		assert!(format!("{error:#}").contains("startup failed"));
		Ok(())
	}

	#[cfg(unix)]
	#[test]
	fn startup_failure_waits_for_child_exit_before_rollback() -> Result<()> {
		let _guard = crate::TEST_FORK.blocking_write();
		use std::os::unix::fs::PermissionsExt;
		let dir = tempfile::tempdir()?;
		let script = dir.path().join("child");
		fs::write(
			&script,
			r#"#!/bin/sh
cd "$(dirname "$0")" || exit 1
touch failed
sleep 0.3
touch released
"#,
		)?;
		fs::set_permissions(&script, fs::Permissions::from_mode(0o700))?;
		let err = start(&script, dir.path()).unwrap_err();
		assert!(err.to_string().contains("профиль"));
		assert!(dir.path().join("released").is_file());
		Ok(())
	}

	#[test]
	fn update_lock_is_exclusive() -> Result<()> {
		let _guard = crate::TEST_FORK.blocking_read();
		let dir = tempfile::tempdir()?;
		let file = dir.path().join("txn");
		let first = lock(&file, Duration::ZERO)?;
		assert!(lock(&file, Duration::ZERO).is_err());
		drop(first);
		lock(&file, Duration::ZERO)?;
		Ok(())
	}

	#[test]
	fn rejects_untrusted_worker_paths() {
		for path in [
			".",
			"..",
			"../../etc",
			"/tmp/other",
			"stage-foo",
			"stage-../../../../../../../evil",
		] {
			assert!(stage_path(path).is_err());
		}
	}
}
