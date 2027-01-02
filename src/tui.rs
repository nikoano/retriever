mod environment;
mod live;
mod setup;
mod stats;
mod ui;

use anyhow::{Context, Result, ensure};
use nix::unistd::Uid;
use retriever_core::{language::t, tr};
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
	#[arg(help = t("Локальный YAML вместо конфигурации службы", "Local Retriever YAML instead of the service configuration", "用本地 YAML 代替服务配置"))]
	#[arg(short, long, conflicts_with = "instance")]
	config: Option<PathBuf>,
	#[arg(help = t("Именованный экземпляр службы Linux", "Named Linux service instance", "指定 Linux 服务实例名称"))]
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
		Err(t(
			"Недопустимое имя экземпляра",
			"Invalid instance name",
			"实例名称无效",
		)
		.into())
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
	let name = service_name(path).context(t(
		"Сначала нужен выбор службы в разделе «Экземпляры»",
		"Select a service under Instances first",
		"请先在“实例”中选择服务",
	))?;
	let sudo = !Uid::effective().is_root();
	let read = matches!(action, "status" | "logs");
	let mut cmd = retr(action, name, sudo)?;
	if action == "install" {
		cmd.arg("-i");
	}
	if (!read || sudo)
		&& !ui.confirm(
			&format!("{label}?"),
			&tr!(
				"Экземпляр · {name}\n{}\n{cmd:?}",
				"Instance · {name}\n{}\n{cmd:?}",
				"实例 · {name}\n{}\n{cmd:?}",
				path.display()
			),
		)? {
		return Ok(false);
	}
	if action == "install" {
		let result = ui.outside(|| Ok(cmd.status()?))?;
		ensure!(
			result.success(),
			tr!(
				"Установка не завершена · {result}",
				"Installation did not finish · {result}",
				"安装未完成 · {result}"
			)
		);
		ui.show(
			label,
			t("Экземпляр установлен", "Instance installed", "实例已安装"),
		)?;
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
		t("Готово", "Done", "完成").to_owned()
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
			t(
				"Открыть конфигурацию службы через sudo?",
				"Open service configuration with sudo?",
				"使用 sudo 打开服务配置？",
			),
			&path.display().to_string(),
		)? {
			let mut cmd = retr("setup", name, true)?;
			if name == "config" {
				cmd.arg("-c").arg(path);
			}
			let result = ui.outside(|| Ok(cmd.status()?))?;
			ensure!(
				result.success(),
				tr!(
					"Мастер завершился с ошибкой · {result}",
					"Setup failed · {result}",
					"配置向导出错 · {result}"
				)
			);
		}
		return Ok(());
	}
	let saved = setup::run(ui, path, install)?;
	if install {
		ensure!(
			saved,
			t("Установка отменена", "Installation cancelled", "已取消安装")
		);
	} else if saved {
		if let Some(name) = name
			&& fs::read_to_string(REGISTRY).is_ok_and(|list| list.lines().any(|id| id == name))
		{
			control(
				ui,
				path,
				"restart",
				t(
					"YAML сохранён. Перезапустить службу",
					"YAML saved. Restart the service",
					"YAML 已保存。重启服务",
				),
			)?;
		} else {
			ui.show(
				t(
					"Конфигурация сохранена",
					"Configuration saved",
					"配置已保存",
				),
				&path.display().to_string(),
			)?;
		}
	}
	Ok(())
}

fn instances(ui: &mut Ui, config: &mut PathBuf) -> Result<()> {
	let registry = match fs::read_to_string(REGISTRY) {
		Ok(text) => text,
		Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
		Err(e) if e.kind() == ErrorKind::PermissionDenied && !Uid::effective().is_root() => {
			if !ui.confirm(
				t(
					"Прочитать список экземпляров через sudo?",
					"Read the instance list with sudo?",
					"使用 sudo 读取实例列表？",
				),
				REGISTRY,
			)? {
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
	rows.push(
		t(
			"Установить именованный экземпляр…",
			"Install a named instance…",
			"安装命名实例…",
		)
		.to_owned(),
	);
	rows.push(
		t(
			"Открыть другой YAML…",
			"Open another YAML file…",
			"打开其他 YAML 文件…",
		)
		.to_owned(),
	);
	let current = names
		.iter()
		.position(|name| system_config(name) == *config)
		.unwrap_or(0);
	if let Some(i) = ui.menu(
		t(
			"Экземпляры · выбор для всех разделов",
			"Instances · selection applies to all sections",
			"实例 · 所选实例适用于所有页面",
		),
		&rows,
		current,
	)? {
		if let Some(name) = names.get(i) {
			*config = system_config(name);
		} else if i == names.len() {
			if let Some(input) = ui.input(
				t(
					"Имя экземпляра · латиница, цифры, дефис, подчёркивание",
					"Instance name · Latin letters, digits, hyphens and underscores",
					"实例名称 · 英文字母、数字、连字符和下划线",
				),
				"",
				false,
			)? {
				let name = instance(&input).map_err(anyhow::Error::msg)?;
				ensure!(
					!names.contains(&name),
					t(
						"Экземпляр уже в списке",
						"Instance already listed",
						"实例已在列表中"
					)
				);
				let target = system_config(&name);
				if control(
					ui,
					&target,
					"install",
					t("Установить службу", "Install service", "安装服务"),
				)? {
					*config = target;
				}
			}
		} else if let Some(input) = ui.input(
			t("Путь к YAML", "YAML path", "YAML 路径"),
			&config.to_string_lossy(),
			false,
		)? && !input.is_empty()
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
		control(
			ui,
			path,
			"logs",
			t("Журнал службы", "Service logs", "服务日志"),
		)?;
		return Ok(());
	}
	let actions = [
		("status", t("Состояние", "Status", "状态")),
		("start", t("Запустить", "Start", "启动")),
		("stop", t("Остановить", "Stop", "停止")),
		("restart", t("Перезапустить", "Restart", "重启")),
		(
			"enable",
			t(
				"Включить автозапуск",
				"Enable automatic startup",
				"启用开机自启",
			),
		),
		(
			"disable",
			t(
				"Отключить автозапуск",
				"Disable automatic startup",
				"禁用开机自启",
			),
		),
		(
			"install",
			t(
				"Установить с мастером",
				"Install with the wizard",
				"使用向导安装",
			),
		),
	];
	let mut selected = 0;
	while let Some(i) = ui.menu(
		&tr!("Служба · {}", "Service · {}", "服务 · {}", path.display()),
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
		t(
			"Проверить YAML и ключи",
			"Check YAML and keys",
			"检查 YAML 和密钥",
		),
		t(
			"Проверить работающие входы · health",
			"Check active listeners · health",
			"检查运行中的入口 · health",
		),
		t(
			"Doctor · проверить выходы через сеть",
			"Doctor · test upstream connections",
			"Doctor · 测试出口连接",
		),
	];
	let Some(i) = ui.menu(t("Диагностика", "Diagnostics", "诊断"), &items, 0)? else {
		return Ok(());
	};
	let action = ["check", "health", "doctor"][i];
	let sudo = service_name(path).is_some()
		&& !Uid::effective().is_root()
		&& fs::File::open(path).is_err_and(|e| e.kind() == ErrorKind::PermissionDenied);
	let mut cmd = retr(action, "config", sudo)?;
	cmd.arg("-c").arg(path);
	if sudo
		&& !ui.confirm(
			t(
				"Запустить диагностику через sudo?",
				"Run diagnostics with sudo?",
				"使用 sudo 运行诊断？",
			),
			&format!("{cmd:?}"),
		)? {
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
		t("Проверка пройдена", "Check passed", "检查通过")
	} else {
		t("Ошибка проверки", "Check failed", "检查失败")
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
	let title = t("Обновление Retriever", "Update Retriever", "更新 Retriever");
	let config = if let Some(name) = service_name(path) {
		if !Uid::effective().is_root()
			&& fs::File::open(path).is_err_and(|e| e.kind() == ErrorKind::PermissionDenied)
		{
			if ui.confirm(
				t(
					"Открыть управление обновлениями через sudo?",
					"Manage updates with sudo?",
					"使用 sudo 管理更新？",
				),
				&tr!("Экземпляр · {name}", "Instance · {name}", "实例 · {name}"),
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
	ui.status(t(
		"Проверяю наличие обновлений…",
		"Checking for updates…",
		"正在检查更新…",
	))?;
	let client = crate::service::update_client(config)?;
	let Some(version) = ui.block_on(client.available())? else {
		return ui.show(
			title,
			&format!(
				"Retriever {}{}",
				env!("CARGO_PKG_VERSION"),
				t(
					" · новых стабильных версий нет",
					" · no newer stable release",
					" · 已是最新稳定版"
				)
			),
		);
	};
	drop(client);
	let info = format!("Retriever {} → {version}", env!("CARGO_PKG_VERSION"));
	if !Path::new(REGISTRY).try_exists()? {
		return ui.show(
			title,
			&tr!(
				"{info}\nДля замены общего бинарника нужна установленная служба.",
				"{info}\nReplacing the shared binary requires an installed service.",
				"{info}\n需先安装服务才能替换共享的可执行文件。"
			),
		);
	}
	if !ui.confirm(
		&info,
		t(
			"Обновить все экземпляры? Активные службы перезапустятся. Соединения и временные настройки будут потеряны.",
			"Update all instances? Running services will restart. Connections and temporary settings will be lost.",
			"更新所有实例？正在运行的服务将重启，连接和临时设置将丢失。",
		),
	)? {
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
		t(
			"Обновление не завершено. Проверьте состояние службы.",
			"Update did not finish. Check the service status.",
			"更新未完成。请检查服务状态。"
		)
	);
	ui.show(
		title,
		&tr!(
			"Установлена версия {version}. Заново откройте TUI.",
			"Version {version} installed. Reopen the TUI.",
			"已安装版本 {version}。请重新打开 TUI。"
		),
	)
}

fn home(ui: &mut Ui, mut path: PathBuf) -> Result<()> {
	let items = [
		t(
			"Обзор и статистика",
			"Overview and statistics",
			"概览与统计",
		),
		t("Экземпляры и файлы", "Instances and files", "实例与文件"),
		t(
			"Конфигурация Retriever",
			"Retriever configuration",
			"Retriever 配置",
		),
		t("Окружение", "Environment", "环境"),
		t(
			"Hub и агенты · отчёты",
			"Hub and agents · reports",
			"Hub 与 Agent · 报告",
		),
		t("Диагностика", "Diagnostics", "诊断"),
		t("Управление службой", "Service management", "服务管理"),
		t("Журнал службы", "Service logs", "服务日志"),
		t("Обновление Retriever", "Update Retriever", "更新 Retriever"),
		t(
			"Управление процессом и агентами",
			"Process and agent management",
			"进程与 Agent 管理",
		),
		t(
			"Создать UUID и ключи REALITY",
			"Generate a UUID and REALITY keys",
			"生成 UUID 和 REALITY 密钥",
		),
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
