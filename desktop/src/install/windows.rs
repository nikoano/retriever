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
	ensure!(installed(), "Для переносного режима скачайте новый EXE");
	Ok(Format::Msi)
}

pub(super) fn publish(dir: TempDir, format: Format, version: &Version) -> Result<bool> {
	let asset = format.asset()?;
	download::verify_offline(dir.path(), version)?;
	download::validate(dir.path(), &asset)?;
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
		assert!(Launch::try_parse_from([app, WORKER, "install", "stage"]).is_err());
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
