use super::*;

const BINARY: &str = "Contents/MacOS/retriever-desktop";

fn bundle() -> Result<PathBuf> {
	let exe = env::current_exe()?;
	let app = exe
		.ancestors()
		.nth(3)
		.context("Неверная структура приложения")?;
	ensure!(
		app.file_name().is_some_and(|p| p == "Retriever.app") && app.join(BINARY) == exe,
		"Откройте установленный Retriever.app"
	);
	Ok(app.to_path_buf())
}

pub(super) fn executable() -> Result<PathBuf> {
	Ok(bundle()?.join(BINARY))
}

pub(super) fn format() -> Result<Format> {
	bundle()?;
	Ok(Format::Dmg)
}

pub(super) fn publish(dir: TempDir, _: Format, v: &Version) -> Result<bool> {
	ensure!(
		!crate::apple_vpn::supported(),
		"Для обновления сборки с VPN установите подписанный DMG с системным расширением вручную"
	);
	tempfile::tempfile_in(bundle()?.parent().unwrap())
		.context("Для автоматического обновления перенесите Retriever.app в доступный для записи каталог, например ~/Applications")?;
	delegate(dir, &format!("v{v}"))?;
	Ok(true)
}

pub(super) fn apply(dir: &Path, source: &Path, _: &Version) -> Result<()> {
	let app = bundle()?;
	let folder = tempfile::tempdir_in(app.parent().unwrap())?;
	let next = folder.path().join("Retriever.app");
	let mount = tempfile::tempdir()?;
	let image = Command::new("/usr/bin/hdiutil")
		.args(["attach", "-nobrowse", "-readonly", "-mountpoint"])
		.arg(mount.path())
		.arg(source)
		.status()?;
	ensure!(image.success(), "Не удалось открыть образ обновления");
	let copy = Command::new("/usr/bin/ditto")
		.arg(mount.path().join("Retriever.app"))
		.arg(&next)
		.status();
	ensure!(
		Command::new("/usr/bin/hdiutil")
			.arg("detach")
			.arg(mount.path())
			.status()?
			.success(),
		"Не удалось отключить образ обновления"
	);
	ensure!(
		copy?.success() && next.join(BINARY).is_file(),
		"Не удалось подготовить Retriever.app"
	);
	replace(&next, &app, || start(&app.join(BINARY), dir), || Ok(()))
}
