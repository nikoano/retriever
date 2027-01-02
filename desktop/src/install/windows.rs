use super::*;
use windows_registry::{CURRENT_USER, HSTRING};

const AUTOSTART: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN: &str = "RetrieverDesktop";

fn launch_entry() -> Option<HSTRING> {
	CURRENT_USER.open(AUTOSTART).ok()?.get_hstring(RUN).ok()
}

fn command_line(exe: &Path, flag: &str) -> HSTRING {
	let mut command = std::ffi::OsString::from("\"");
	command.push(exe);
	command.push("\" ");
	command.push(flag);
	command.into()
}

pub fn autostart_enabled() -> bool {
	env::current_exe().is_ok_and(|exe| launch_entry() == Some(command_line(&exe, "--autostart")))
}

fn enable_autostart(exe: &Path) -> Result<()> {
	CURRENT_USER
		.create(AUTOSTART)?
		.set_hstring(RUN, &command_line(exe, "--autostart"))?;
	Ok(())
}

pub fn autostart(enabled: bool) -> Result<()> {
	if enabled {
		enable_autostart(&env::current_exe()?)?;
	} else if launch_entry().is_some() {
		CURRENT_USER.create(AUTOSTART)?.remove_value(RUN)?;
	}
	Ok(())
}

fn folder(variable: &str) -> Result<PathBuf> {
	let dir = PathBuf::from(env::var_os(variable).with_context(|| format!("Нет {variable}"))?);
	ensure!(dir.is_absolute(), "Ожидается абсолютный путь {variable}");
	Ok(dir)
}

pub(super) fn updates() -> Result<PathBuf> {
	Ok(folder("LOCALAPPDATA")?.join("Retriever/Updates"))
}

pub fn installed() -> bool {
	fn same() -> Result<bool> {
		let root = CURRENT_USER
			.open(r"Software\Retriever\Desktop")?
			.get_hstring("InstallLocation")?;
		let exe = PathBuf::from(root.to_os_string()).join("retriever.exe");
		Ok(exe.is_absolute() && env::current_exe()?.canonicalize()? == exe.canonicalize()?)
	}
	same().unwrap_or(false)
}

pub(super) fn format() -> Result<Format> {
	Ok(if installed() {
		Format::Msi
	} else {
		Format::Portable
	})
}

pub(super) fn publish(dir: TempDir, format: Format, version: &Version) -> Result<bool> {
	let asset = format.asset()?;
	download::verify_offline(dir.path(), version)?;
	download::validate(dir.path(), &asset)?;
	if format == Format::Portable {
		let original = env::current_exe()?;
		tempfile::tempfile_in(original.parent().context("Нет каталога EXE")?)?;
		// Windows удерживает запущенный EXE. Храним одну копию вне временного
		// каталога выпуска, чтобы его можно было удалить сразу после проверки запуска.
		let helper = updates()?.join("portable-worker.exe");
		let staged = dir.path().join("worker.exe");
		fs::copy(&original, &staged)?;
		fs::rename(staged, &helper)?;
		Command::new(helper)
			.env("RETRIEVER_PORTABLE_TARGET", &original)
			.arg(WORKER)
			.arg(format!("v{version}"))
			.arg(dir.path().file_name().unwrap())
			.spawn()
			.context("Не удалось запустить обновление EXE")?;
		let _ = dir.keep();
		return Ok(true);
	}
	// Windows Installer читает пакет после выхода клиента.
	let msi = updates()?.join(&asset);
	fs::rename(dir.path().join(asset), &msi)?;
	Command::new(folder("SystemRoot")?.join(r"System32\msiexec.exe"))
		.arg("/i")
		.arg(&msi)
		.spawn()
		.context("Не удалось запустить Windows Installer")?;
	Ok(true)
}

// Выполняется копией текущего клиента вне каталога назначения.
// Аргументы процесса не дают права на замену произвольного EXE.
pub(super) fn validate_worker() -> Result<()> {
	ensure!(
		env::current_exe()?.canonicalize()?
			== updates()?.join("portable-worker.exe").canonicalize()?,
		"Неизвестный процесс обновления"
	);
	Ok(())
}

pub(super) fn apply(dir: &Path, source: &Path, _: &Version) -> Result<()> {
	let target =
		PathBuf::from(env::var_os("RETRIEVER_PORTABLE_TARGET").context("Неизвестный путь EXE")?);
	ensure!(
		target.is_absolute()
			&& target
				.extension()
				.is_some_and(|s| s.eq_ignore_ascii_case("exe"))
			&& target.symlink_metadata()?.file_type().is_file()
			&& download::checksum(&target)? == download::checksum(&env::current_exe()?)?,
		"Переносной EXE изменился"
	);
	let folder = tempfile::tempdir_in(target.parent().context("Нет каталога EXE")?)?;
	let next = folder.path().join(Format::Portable.asset()?);
	fs::copy(source, &next)?;
	ensure!(
		download::checksum(&next)? == download::checksum(source)?,
		"Ошибка копирования EXE"
	);
	replace(&next, &target, || start(&target, dir), || Ok(()))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::Launch;
	use clap::Parser;
	use std::{ffi::OsString, os::windows::ffi::OsStringExt};

	#[test]
	fn windows_cli_distinguishes_portable_and_service_actions() -> Result<()> {
		let app = "retriever.exe";
		assert!(Launch::try_parse_from([app, "--portable"])?.portable);
		assert!(Launch::try_parse_from([app, "--uninstall"]).is_err());
		assert_eq!(
			Format::Portable.asset()?,
			"retriever-desktop-windows-amd64-portable.exe"
		);
		assert!(
			Launch::try_parse_from([app, WORKER, "v2.0.0", "stage-0123456789ABCDEFGHIJKLMN"])
				.is_ok()
		);
		assert!(Launch::try_parse_from([app, RESTART, "stage"]).is_err());
		assert_eq!(Format::Msi.asset()?, "retriever-desktop-windows-amd64.msi");
		assert!(Launch::try_parse_from([app, "--service"])?.service);
		assert!(Launch::try_parse_from([app, "--remove-service"])?.remove_service);
		assert!(Launch::try_parse_from([app, "--update-service"])?.update_service);
		assert!(Launch::try_parse_from([app, "--install-service"]).is_err());
		assert!(Launch::try_parse_from([app, "--remove-service", "--update-service"]).is_err());
		assert!(Launch::try_parse_from([app, "--portable", "--service"]).is_err());
		assert!(Launch::try_parse_from([app, "--uninstall", "--install-service", "a"]).is_err());
		Ok(())
	}

	#[test]
	fn service_config_and_startup_preserve_windows_paths() -> Result<()> {
		let mut path = OsString::from(r"C:\Program Files\Тест");
		path.push(OsString::from_wide(&[0xd800]));
		let mut yaml = path.clone();
		yaml.push(".yaml");
		let args = Launch::try_parse_from([
			OsString::from("a.exe"),
			"--install-service".into(),
			yaml.clone(),
		])?;
		assert_eq!(args.install_service, Some(PathBuf::from(yaml)));
		path.push(".exe");
		let command = command_line(Path::new(&path), "--autostart");
		let mut expected = OsString::from("\"");
		expected.push(path);
		expected.push("\" --autostart");
		assert_eq!(command.to_os_string(), expected);
		Ok(())
	}
}
