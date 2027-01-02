mod environment;
mod live;
mod setup;
mod stats;
mod ui;

use anyhow::{Context, Result, ensure};
use nix::unistd::Uid;
use std::{
	env, fs,
	io::ErrorKind,
	path::{Path, PathBuf},
	process::Command,
};
use ui::{Cancelled, Ui};

const DIRECTORY: &str = "/etc/retriever";
const REGISTRY: &str = "/etc/retriever/.instances";

#[derive(clap::Args)]
pub struct Target {
	/// Local Retriever YAML instead of the service configuration
	#[arg(short, long, conflicts_with = "instance")]
	config: Option<PathBuf>,
	/// Named Linux service instance
	#[arg(long, value_parser = instance)]
	instance: Option<String>,
}

pub enum Mode {
	Home,
	Setup { for_install: bool },
	Environment,
}

fn instance(name: &str) -> Result<String, String> {
	if name != "config"
		&& name
			.as_bytes()
			.first()
			.is_some_and(u8::is_ascii_alphanumeric)
		&& name
			.bytes()
			.all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
	{
		Ok(name.to_owned())
	} else {
		Err("Недопустимое имя экземпляра".into())
	}
}

fn system_config(name: &str) -> PathBuf {
	Path::new(DIRECTORY).join(format!("{name}.yaml"))
}

impl Target {
	fn path(self) -> PathBuf {
		if let Some(name) = self.instance {
			return system_config(&name);
		}
		self.config
			.or_else(|| env::var_os("RETR_CONFIG").map(PathBuf::from))
			.unwrap_or_else(|| {
				let main = system_config("config");
				if main.try_exists().unwrap_or(true) {
					main
				} else {
					"config.yaml".into()
				}
			})
	}
}

fn service_name(config: &Path) -> Option<&str> {
	if config.parent()? != Path::new(DIRECTORY) || config.extension()? != "yaml" {
		return None;
	}
	let name = config.file_stem()?.to_str()?;
	(name == "config" || instance(name).is_ok()).then_some(name)
}

fn retr(command: &str, name: &str, sudo: bool) -> Result<Command> {
	let exe = env::current_exe()?;
	let mut cmd = if sudo {
		let mut cmd = Command::new("sudo");
		cmd.arg("--").arg(exe);
		cmd
	} else {
		Command::new(exe)
	};
	cmd.arg(command);
	if name != "config" {
		cmd.args(["--instance", name]);
	}
	Ok(cmd)
}

fn control(ui: &mut Ui, path: &Path, action: &str, label: &str) -> Result<bool> {
	let name = service_name(path).context("Сначала нужен выбор службы в разделе «Экземпляры»")?;
	let sudo = !Uid::effective().is_root();
	let read = matches!(action, "status" | "logs");
	let mut cmd = retr(action, name, sudo)?;
	if action == "install" {
		cmd.arg("-i");
	}
	if (!read || sudo)
		&& !ui.confirm(
			&format!("{label}?"),
			&format!("Экземпляр · {name}\n{}\n{cmd:?}", path.display()),
		)? {
		return Ok(false);
	}
	if action == "install" {
		let result = ui.outside(|| Ok(cmd.status()?))?;
		ensure!(result.success(), "Установка не завершена · {result}");
		ui.show(label, "Экземпляр установлен")?;
		return Ok(true);
	}
	let output = if sudo {
		ui.outside(|| Ok(cmd.output()?))?
	} else {
		cmd.output()?
	};
	let text = format!(
		"{}{}",
		String::from_utf8_lossy(&output.stdout),
		String::from_utf8_lossy(&output.stderr)
	);
	let status = if output.status.success() {
		"Готово".to_owned()
	} else {
		output.status.to_string()
	};
	ui.show(&format!("{label} · {name} · {status}"), text.trim())?;
	Ok(output.status.success())
}

fn configure(ui: &mut Ui, path: &Path, install: bool) -> Result<()> {
	let name = service_name(path);
	if !install
		&& !Uid::effective().is_root()
		&& let Some(name) = name
	{
		if ui.confirm(
			"Открыть конфигурацию службы через sudo?",
			&path.display().to_string(),
		)? {
			let mut cmd = retr("setup", name, true)?;
			if name == "config" {
				cmd.arg("-c").arg(path);
			}
			let result = ui.outside(|| Ok(cmd.status()?))?;
			ensure!(result.success(), "Мастер завершился с ошибкой · {result}");
		}
		return Ok(());
	}
	let saved = setup::run(ui, path, install)?;
	if install {
		ensure!(saved, "Установка отменена");
	} else if saved {
		if let Some(name) = name
			&& fs::read_to_string(REGISTRY).is_ok_and(|list| list.lines().any(|id| id == name))
		{
			control(ui, path, "restart", "YAML сохранён. Перезапустить службу")?;
		} else {
			ui.show("Конфигурация сохранена", &path.display().to_string())?;
		}
	}
	Ok(())
}

fn instances(ui: &mut Ui, config: &mut PathBuf) -> Result<()> {
	let registry = match fs::read_to_string(REGISTRY) {
		Ok(text) => text,
		Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
		Err(e) if e.kind() == ErrorKind::PermissionDenied && !Uid::effective().is_root() => {
			if !ui.confirm("Прочитать список экземпляров через sudo?", REGISTRY)?
			{
				return Ok(());
			}
			let output = ui.outside(|| {
				Ok(Command::new("sudo")
					.args(["--", "cat", REGISTRY])
					.output()?)
			})?;
			ensure!(
				output.status.success(),
				"{}",
				String::from_utf8_lossy(&output.stderr)
			);
			String::from_utf8(output.stdout)?
		}
		Err(e) => return Err(e.into()),
	};
	let mut names = vec!["config".to_owned()];
	for id in registry.lines().filter(|id| *id != "config") {
		names.push(instance(id).map_err(anyhow::Error::msg)?);
	}
	let mut rows = names
		.iter()
		.map(|name| format!("{name}  ·  {}", system_config(name).display()))
		.collect::<Vec<_>>();
	rows.push("Установить именованный экземпляр…".to_owned());
	rows.push("Открыть другой YAML…".to_owned());
	let current = names
		.iter()
		.position(|name| system_config(name) == *config)
		.unwrap_or(0);
	if let Some(i) = ui.menu("Экземпляры · выбор для всех разделов", &rows, current)?
	{
		if let Some(name) = names.get(i) {
			*config = system_config(name);
		} else if i == names.len() {
			if let Some(input) = ui.input(
				"Имя экземпляра · латиница, цифры, дефис, подчёркивание",
				"",
				false,
			)? {
				let name = instance(&input).map_err(anyhow::Error::msg)?;
				ensure!(!names.contains(&name), "Экземпляр уже в списке");
				let target = system_config(&name);
				if control(ui, &target, "install", "Установить службу")? {
					*config = target;
				}
			}
		} else if let Some(input) = ui.input("Путь к YAML", &config.to_string_lossy(), false)?
			&& !input.is_empty()
		{
			*config = input.into();
		}
	}
	Ok(())
}

fn services(ui: &mut Ui, path: &mut PathBuf, logs: bool) -> Result<()> {
	if service_name(path).is_none() {
		instances(ui, path)?;
		if service_name(path).is_none() {
			return Ok(());
		}
	}
	if logs {
		control(ui, path, "logs", "Журнал службы")?;
		return Ok(());
	}
	let actions = [
		("status", "Состояние"),
		("start", "Запустить"),
		("stop", "Остановить"),
		("restart", "Перезапустить"),
		("enable", "Включить автозапуск"),
		("disable", "Отключить автозапуск"),
		("install", "Установить с мастером"),
	];
	let mut selected = 0;
	while let Some(i) = ui.menu(
		&format!("Служба · {}", path.display()),
		&actions.map(|(_, label)| label),
		selected,
	)? {
		selected = i;
		let (action, label) = actions[i];
		if let Err(error) = control(ui, path, action, label) {
			ui.error(error)?;
		}
	}
	Ok(())
}

fn diagnostics(ui: &mut Ui, path: &Path) -> Result<()> {
	let items = [
		"Проверить YAML и ключи",
		"Проверить работающие входы · health",
		"Doctor · проверить выходы через сеть",
	];
	let Some(i) = ui.menu("Диагностика", &items, 0)? else {
		return Ok(());
	};
	let action = ["check", "health", "doctor"][i];
	let sudo = service_name(path).is_some()
		&& !Uid::effective().is_root()
		&& fs::File::open(path).is_err_and(|e| e.kind() == ErrorKind::PermissionDenied);
	let mut cmd = retr(action, "config", sudo)?;
	cmd.arg("-c").arg(path);
	if sudo && !ui.confirm("Запустить диагностику через sudo?", &format!("{cmd:?}"))?
	{
		return Ok(());
	}
	ui.status(items[i])?;
	// Команды печатают результаты в stdout. В raw mode вывод ломает позицию курсора.
	let output = if sudo {
		ui.outside(|| Ok(cmd.output()?))?
	} else {
		cmd.output()?
	};
	let title = if output.status.success() {
		"Проверка пройдена"
	} else {
		"Ошибка проверки"
	};
	ui.show(
		title,
		&format!(
			"{}{}",
			String::from_utf8_lossy(&output.stdout),
			String::from_utf8_lossy(&output.stderr)
		),
	)
}

fn update(ui: &mut Ui, path: &Path) -> Result<()> {
	let title = "Обновление Retriever";
	let config = if let Some(name) = service_name(path) {
		if !Uid::effective().is_root()
			&& fs::File::open(path).is_err_and(|e| e.kind() == ErrorKind::PermissionDenied)
		{
			if ui.confirm(
				"Открыть управление обновлениями через sudo?",
				&format!("Экземпляр · {name}"),
			)? {
				let mut cmd = retr("tui", name, true)?;
				ui.outside(|| Ok(cmd.status()?))?;
			}
			return Ok(());
		}
		Some(path)
	} else {
		path.try_exists()?.then_some(path)
	};
	ui.status("Проверяю наличие обновлений…")?;
	let client = crate::service::update_client(config)?;
	let Some(version) = ui.block_on(client.available())? else {
		return ui.show(
			title,
			concat!(
				"Retriever ",
				env!("CARGO_PKG_VERSION"),
				" · новых стабильных версий нет"
			),
		);
	};
	drop(client);
	let info = format!("Retriever {} → {version}", env!("CARGO_PKG_VERSION"));
	if !Path::new(REGISTRY).try_exists()? {
		return ui.show(
			title,
			&format!("{info}\nДля замены общего бинарника нужна установленная служба."),
		);
	}
	if !ui.confirm(&info,"Обновить все экземпляры? Активные службы перезапустятся. Соединения и временные настройки будут потеряны.")? {
		return Ok(());
	}
	let mut cmd = retr("update", "config", !Uid::effective().is_root())?;
	cmd.arg("--expected").arg(version.to_string());
	if let Some(path) = config {
		cmd.arg("-c").arg(path);
	}
	let status = ui.outside(|| Ok(cmd.status()?))?;
	ensure!(
		status.success(),
		"Обновление не завершено. Проверьте состояние службы."
	);
	ui.show(
		title,
		&format!("Установлена версия {version}. Заново откройте TUI."),
	)
}

fn home(ui: &mut Ui, mut path: PathBuf) -> Result<()> {
	let items = [
		"Обзор и статистика",
		"Экземпляры и файлы",
		"Конфигурация Retriever",
		"Окружение",
		"Hub и агенты · отчёты",
		"Диагностика",
		"Управление службой",
		"Журнал службы",
		"Обновление Retriever",
		"Управление процессом и агентами",
		"Создать UUID и ключи REALITY",
	];
	let mut selected = 0;
	while let Some(i) = ui.menu(&path.display().to_string(), &items, selected)? {
		selected = i;
		let result = match i {
			0 | 4 => stats::run(ui, &path, i == 4),
			1 => instances(ui, &mut path),
			2 => configure(ui, &path, false),
			3 => environment::run(ui, &path),
			5 => diagnostics(ui, &path),
			8 => update(ui, &path),
			9 => live::run(ui, &path),
			10 => live::generate(ui),
			_ => services(ui, &mut path, i == 7),
		};
		if let Err(error) = result {
			ui.error(error)?;
		}
	}
	Ok(())
}

pub fn run(target: Target, mode: Mode) -> Result<()> {
	let mut ui = Ui::new()?;
	let path = target.path();
	let result = match mode {
		Mode::Home => home(&mut ui, path),
		Mode::Environment => environment::run(&mut ui, &path),
		Mode::Setup { for_install } => configure(&mut ui, &path, for_install),
	};
	match result {
		Err(e) if e.is::<Cancelled>() && !matches!(mode, Mode::Setup { for_install: true }) => {
			Ok(())
		}
		other => other,
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use clap::Parser;

	#[test]
	fn only_system_configs_control_services() {
		for invalid in [
			"",
			"config",
			"../test",
			"bad.service",
			"-test",
			"bad/file",
			"test\n",
		] {
			assert!(instance(invalid).is_err());
		}
		assert_eq!(
			service_name(Path::new("/etc/retriever/config.yaml")),
			Some("config")
		);
		assert_eq!(service_name(&system_config("a-b_1")), Some("a-b_1"));
		assert!(service_name(Path::new("./office.yaml")).is_none());
		assert!(service_name(Path::new("/etc/retriever/.yaml")).is_none());
	}

	#[test]
	fn cli_flags_are_scoped() {
		for cmd in ["setup", "env", "tui"] {
			assert!(crate::Cli::try_parse_from(["retr", cmd, "-c", "file"]).is_ok());
			assert!(
				crate::Cli::try_parse_from(["retr", cmd, "--instance", "test", "-c", "file"])
					.is_err()
			);
			assert!(crate::Cli::try_parse_from(["retr", cmd, "--instance", "../a"]).is_err());
			assert!(crate::Cli::try_parse_from(["retr", cmd, "-i"]).is_err());
		}
		assert!(
			crate::Cli::try_parse_from(["retr", "install", "-i", "--instance", "demo"]).is_ok()
		);
	}
}
