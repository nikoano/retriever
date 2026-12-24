use super::*;
use std::os::unix::fs::PermissionsExt;

pub(super) fn executable() -> Result<PathBuf> {
	let app = PathBuf::from(env::var_os("APPIMAGE").context("Приложение запущено вне AppImage")?);
	let dir = PathBuf::from(env::var_os("APPDIR").context("Нет APPDIR")?);
	ensure!(
		app.is_absolute()
			&& app.symlink_metadata()?.file_type().is_file()
			&& env::current_exe()?.canonicalize()?
				== dir.join("usr/bin/retriever-desktop").canonicalize()?,
		"Не удалось определить путь AppImage"
	);
	Ok(app)
}

pub(super) fn format() -> Result<Format> {
	if executable().is_ok() {
		return Ok(Format::AppImage);
	}
	if env::current_exe()? == Path::new("/usr/bin/retriever-desktop") {
		match fs::read_to_string("/usr/share/retriever-desktop/package")?.trim() {
			"deb" => return Ok(Format::Deb),
			"rpm" => return Ok(Format::Rpm),
			_ => {}
		}
	}
	bail!("Для обновления используйте сборку AppImage или системный пакет DEB/RPM")
}

pub(super) fn publish(dir: TempDir, format: Format, v: &Version) -> Result<bool> {
	if format == Format::AppImage {
		// Проверяем права до остановки текущего экземпляра.
		tempfile::tempfile_in(executable()?.parent().unwrap())?;
		delegate(dir, &format!("v{v}"))?;
		return Ok(true);
	}
	let asset = format.asset()?;
	let package = updates()?.join(&asset);
	fs::rename(dir.path().join(asset), &package)?;
	// Пакет остаётся в каталоге обновлений. Установленными файлами управляет дистрибутив.
	let status = Command::new("/usr/bin/xdg-open").arg(&package).status();
	ensure!(
		status.is_ok_and(|s| s.success()),
		"Откройте скачанный пакет {} вручную",
		package.display()
	);
	Ok(false)
}

pub(super) fn apply(dir: &Path, source: &Path, _: &Version) -> Result<()> {
	let app = executable()?;
	let folder = tempfile::tempdir_in(app.parent().unwrap())?;
	let next = folder.path().join("Retriever.AppImage");
	fs::copy(source, &next)?;
	fs::set_permissions(&next, fs::Permissions::from_mode(0o755))?;
	replace(&next, &app, || start(&app, dir), || Ok(()))
}
