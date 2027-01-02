#[cfg(target_os = "linux")]
#[path = "../shared/clients/mod.rs"]
pub mod clients;
mod service;
#[cfg(target_os = "linux")]
mod tui;
#[cfg(target_os = "linux")]
#[path = "../shared/wizard.rs"]
pub mod wizard;

use anyhow::{Context, Result};
use clap::{Args, CommandFactory, FromArgMatches, Parser, Subcommand};
use core::language::{Language, t};
use retriever_core::{self as core, Config, check, credentials};
use std::{path::PathBuf, process::ExitCode};

#[derive(Parser)]
#[command(version, about = t("Прокси, SSH-туннели и зеркало пакетов и образов", env!("CARGO_PKG_DESCRIPTION"), "自托管代理、SSH 隧道与流式制品网关"))]
struct Cli {
	#[command(subcommand)]
	command: Action,
}
#[derive(Subcommand)]
enum Action {
	#[command(about = t("Запустить все настроенные входы", "Run all configured listeners", "启动所有已配置的入站"))]
	Run(Settings),
	#[command(about = t("Обрабатывать пакеты на настроенном устройстве TUN в Linux", "Process IP packets on a preconfigured Linux TUN device", "在预先配置的 Linux TUN 设备上处理 IP 数据包"))]
	#[cfg(target_os = "linux")]
	Tun {
		#[arg(short, long, env = "RETR_CONFIG")]
		#[arg(help = t("Путь к файлу YAML", "Path to the YAML file", "YAML 文件路径"))]
		config: Option<PathBuf>,
		#[arg(long, value_name = "KEY=VALUE")]
		set: Vec<String>,
		#[arg(help = t("Существующий интерфейс TUN без изменения адресов и маршрутов", "Existing TUN interface, without address or route changes", "现有 TUN 接口，不更改地址或路由"))]
		#[arg(long)]
		device: String,
		#[arg(help = t("Локальный прокси с цепочкой выходов по умолчанию", "Local proxy listener whose upstream chain is the default route", "使用其出站链作为默认路由的本地代理"))]
		#[arg(long)]
		listener: String,
		#[arg(help = t("Допустимые диапазоны адресов клиентов", "Accepted client address ranges", "允许的客户端地址范围"))]
		#[arg(long, required = true, value_name = "CIDR")]
		source: Vec<ipnet::IpNet>,
		#[arg(help = t("Задать цепочку выходов для суффикса домена или подсети", "Override the upstream chain for a domain suffix or subnet", "为域名后缀或子网指定出站链"))]
		#[arg(long, value_name = "DOMAIN_OR_CIDR=LISTENER")]
		route: Vec<String>,
		#[arg(help = t("Отбрасывать перехваченные пакеты для подсети", "Drop captured packets for this subnet", "丢弃发往此子网的已捕获数据包"))]
		#[arg(long, value_name = "CIDR")]
		exclude: Vec<ipnet::IpNet>,
	},
	#[command(about = t("Проверить настройки, реквизиты и ключи без подключения к выходам", "Validate configuration, credentials and key files without contacting upstreams", "验证配置、凭据和密钥文件，不连接出站"))]
	Check(Settings),
	#[command(about = t("Проверить локальные входы и обратные пробросы SSH", "Check local listeners and registered reverse SSH forwards", "检查本地入站和已注册的 SSH 反向端口转发"))]
	Health(Settings),
	#[command(about = t("Проверить настройки и доступ к HTTPS-адресу через каждый выход", "Validate settings and probe an HTTPS URL through each upstream", "验证配置并通过每个出站测试 HTTPS 地址"))]
	Doctor {
		#[command(flatten)]
		settings: Settings,
		#[arg(long, default_value = core::DEFAULT_URL)]
		#[arg(help = t("Адрес для проверки HTTPS", "HTTPS URL to probe", "用于测试的 HTTPS 地址"))]
		url: url::Url,
	},
	#[command(about = t("Вывести минимальную конфигурацию", "Print a minimal configuration", "输出最小配置"))]
	GenerateConfig,
	#[command(about = t("Выгрузить настройки SmartDNS для Apple в неподписанный .mobileconfig", "Export Apple DNS settings from SmartDNS as an unsigned .mobileconfig", "将 SmartDNS 设置导出为未签名的 Apple .mobileconfig 文件"))]
	GenerateMobileconfig {
		#[command(flatten)]
		settings: Settings,
		#[arg(help = t("Использовать DNS over TLS на порту 853 вместо DNS over HTTPS", "Use DNS over TLS on port 853 instead of DNS over HTTPS", "使用 853 端口上的 DNS over TLS 代替 DNS over HTTPS"))]
		#[arg(long)]
		dot: bool,
	},
	#[command(about = t("Вывести JSON Schema для редактирования YAML", "Print the JSON Schema for editing Retriever YAML files", "输出用于编辑 Retriever YAML 的 JSON Schema"))]
	GenerateSchema,
	#[command(about = t("Создать случайный UUID v4 для VLESS", "Generate a random VLESS UUID (v4)", "为 VLESS 生成随机 UUID v4"))]
	Uuid,
	#[command(about = t("Создать пару ключей X25519 и short ID для REALITY в формате ENV", "Generate a REALITY X25519 key pair and short ID as environment settings", "以环境变量格式生成 REALITY X25519 密钥对和短 ID"))]
	RealityKeypair,
	#[command(about = t("Создать пару ключей Ed25519 для одной стороны туннеля TURN", "Generate an Ed25519 key pair for one end of a Retriever TURN tunnel", "为 Retriever TURN 隧道的一端生成 Ed25519 密钥对"))]
	TurnKeypair,
	#[command(about = t("Показать версию", "Show the version", "显示版本"))]
	Version,
	#[command(about = t("Показать лицензии сторонних компонентов", "Show third-party license notices", "显示第三方许可声明"))]
	Licenses,
	#[command(about = t("Установить службу", "Install the service", "安装服务"))]
	Install {
		#[command(flatten)]
		target: Instance,
		#[arg(help = t("Настроить экземпляр интерактивно перед запуском службы", "Configure the instance interactively before starting the service", "启动服务前以交互方式配置实例"))]
		#[cfg(target_os = "linux")]
		#[arg(short, long)]
		interactive: bool,
	},
	#[command(about = t("Настроить Retriever и управлять службами в терминале", "Configure Retriever and manage local services in the terminal", "在终端配置 Retriever 并管理本地服务"))]
	#[cfg(target_os = "linux")]
	Tui(tui::Target),
	#[command(about = t("Создать или изменить YAML в интерактивном режиме", "Create or edit Retriever YAML interactively", "以交互方式创建或编辑 Retriever YAML"))]
	#[cfg(target_os = "linux")]
	Setup {
		#[command(flatten)]
		target: tui::Target,
		#[arg(long, hide = true, requires = "config")]
		for_install: bool,
	},
	#[command(about = t("Настроить инструменты разработки, зеркала и прокси", "Configure development tools, mirrors and proxies", "配置开发工具、镜像和代理"))]
	#[cfg(target_os = "linux")]
	Env(tui::Target),
	#[command(about = t("Проверить или установить стабильную версию для всех служб Linux", "Check for or install a stable release on all Linux service instances", "为所有 Linux 服务实例检查或安装稳定版本"))]
	Update(service::Update),
	#[command(about = t("Удалить службу", "Uninstall the service", "卸载服务"))]
	Uninstall {
		#[arg(long)]
		#[arg(help = t("Удалить также настройки", "Remove configuration as well", "同时删除配置"))]
		purge: bool,
	},
	#[command(about = t("Запустить службу", "Start the service", "启动服务"))]
	Start(Instance),
	#[command(about = t("Остановить службу", "Stop the service", "停止服务"))]
	Stop(Instance),
	#[command(about = t("Перезапустить службу", "Restart the service", "重启服务"))]
	Restart(Instance),
	#[command(about = t("Показать состояние службы", "Show service status", "显示服务状态"))]
	Status(Instance),
	#[command(about = t("Показать журнал службы", "Show service logs", "显示服务日志"))]
	Logs(Instance),
	#[command(about = t("Включить автозапуск службы", "Enable the service at startup", "启用服务自启动"))]
	Enable(Instance),
	#[command(about = t("Выключить автозапуск службы", "Disable the service at startup", "禁用服务自启动"))]
	Disable(Instance),
}
#[derive(Args)]
struct Instance {
	#[arg(long)]
	#[arg(help = t("Именованный экземпляр службы Linux", "Named Linux service instance", "指定 Linux 服务实例名称"))]
	instance: Option<String>,
}
#[derive(Args)]
struct Settings {
	#[arg(short, long, env = "RETR_CONFIG")]
	#[arg(help = t("Путь к файлу YAML", "Path to the YAML file", "YAML 文件路径"))]
	config: Option<PathBuf>,
	#[arg(help = t("Переопределить значение YAML, например --set cache.maxSize=5GiB", "Override a YAML value, e.g. --set cache.maxSize=5GiB", "覆盖 YAML 值，例如 --set cache.maxSize=5GiB"))]
	#[arg(long, value_name = "KEY=VALUE")]
	set: Vec<String>,
	#[arg(help = t("Явно разрешить анонимное чтение с зеркала", "Explicitly allow anonymous read-only mirror requests", "明确允许对镜像的匿名只读请求"))]
	#[arg(long)]
	no_auth: bool,
	#[arg(long)]
	#[arg(help = t("Включить кеш", "Enable the cache", "启用缓存"))]
	cache: bool,
	#[arg(long)]
	#[arg(help = t("Максимальный размер кеша", "Maximum cache size", "最大缓存大小"))]
	cache_max_size: Option<String>,
	#[arg(long)]
	#[arg(help = t("Срок хранения в кеше", "Cache lifetime", "缓存有效期"))]
	cache_ttl: Option<String>,
	#[arg(help = t("Отдельный адрес Prometheus, например 127.0.0.1:9090", "Start a separate Prometheus listener, e.g. 127.0.0.1:9090", "单独监听 Prometheus 请求，例如 127.0.0.1:9090"))]
	#[arg(long)]
	metrics_listen: Option<std::net::SocketAddr>,
	#[arg(help = t("Панель мониторинга /stats только для чтения, например 127.0.0.1:9091", "Serve the read-only dashboard at /stats, e.g. 127.0.0.1:9091", "在 /stats 提供只读面板，例如 127.0.0.1:9091"))]
	#[arg(long)]
	dashboard_listen: Option<std::net::SocketAddr>,
	#[arg(help = t("Время завершения передач после SIGTERM или Ctrl+C (по умолчанию 30 с)", "Time to drain active transfers on SIGTERM or Ctrl+C (default 30s)", "收到 SIGTERM 或 Ctrl+C 后等待传输完成的时限（默认 30 秒）"))]
	#[arg(long)]
	shutdown_timeout: Option<String>,
}
impl Settings {
	fn load(self) -> Result<Config> {
		let result = self.document().and_then(|doc| core::parse(&doc));
		match Language::current() {
			Language::En => result,
			Language::Ru => result.context("Не удалось загрузить конфигурацию"),
			Language::Zh => result.context("无法加载配置"),
		}
	}
	fn document(mut self) -> Result<noyalib::Value> {
		if self.cache {
			self.set.push("cache.enabled=true".into())
		}
		if let Some(size) = self.cache_max_size {
			self.set.push(format!("cache.maxSize={size}"))
		}
		if let Some(ttl) = self.cache_ttl {
			self.set.push(format!("cache.ttl={ttl}"))
		}
		if let Some(addr) = self.metrics_listen {
			self.set.push(format!("metrics.listen={addr}"));
		}
		if let Some(addr) = self.dashboard_listen {
			self.set.push(format!("dashboard.listen={addr}"));
		}
		if let Some(timeout) = self.shutdown_timeout {
			self.set.push(format!("shutdownTimeout={timeout}"));
		}
		core::document(self.config.as_deref(), &self.set, self.no_auth)
	}
}
fn locale() -> Option<Language> {
	["LC_ALL", "LC_MESSAGES", "LANG"]
		.into_iter()
		.filter_map(|name| std::env::var(name).ok())
		.find(|value| !value.is_empty())
		.and_then(|value| Language::parse(&value))
}

fn command() -> clap::Command {
	let mut cmd = Cli::command();
	cmd.build();
	let help = t("Показать справку", "Print help", "显示帮助");
	let version = t("Показать версию", "Print version", "显示版本");
	cmd.mut_arg("help", |arg| arg.help(help))
		.mut_arg("version", |arg| arg.help(version))
		.subcommand_value_name(t("КОМАНДА", "COMMAND", "命令"))
		.help_template(t(
			"{about}\n\nЗапуск: {usage}\n\nКоманды:\n{subcommands}\n\nПараметры:\n{options}",
			"{about}\n\nUsage: {usage}\n\nCommands:\n{subcommands}\n\nOptions:\n{options}",
			"{about}\n\n用法: {usage}\n\n命令:\n{subcommands}\n\n选项:\n{options}",
		))
		.mut_subcommands(|sub| {
			if sub.get_name() == "help" {
				return sub
					.about(t(
						"Справка по командам",
						"Show help for commands",
						"显示命令帮助",
					))
					.subcommand_value_name(t("КОМАНДА", "COMMAND", "命令"))
					.help_template(t(
						"{about}\n\nЗапуск: {usage}",
						"{about}\n\nUsage: {usage}",
						"{about}\n\n用法: {usage}",
					));
			}
			sub.mut_arg("help", |arg| arg.help(help)).help_template(t(
				"{about}\n\nЗапуск: {usage}\n\nПараметры:\n{options}",
				"{about}\n\nUsage: {usage}\n\nOptions:\n{options}",
				"{about}\n\n用法: {usage}\n\n选项:\n{options}",
			))
		})
}

// Имена параметров, значения и подсказки берём из структурированной ошибки clap.
fn argument_error(error: clap::Error) -> ! {
	use clap::error::{ContextKind as Key, ErrorKind};
	use std::error::Error;

	if Language::current() == Language::En {
		error.exit()
	}
	let value = |key| error.get(key).map(ToString::to_string).unwrap_or_default();
	let arg = value(Key::InvalidArg);
	let message = match error.kind() {
		ErrorKind::UnknownArgument => t("Неизвестный параметр", "Unknown option", "未知参数"),
		ErrorKind::InvalidSubcommand => t("Неизвестная команда", "Unknown command", "未知命令"),
		ErrorKind::MissingRequiredArgument => t(
			"Обязательные параметры",
			"Required arguments",
			"缺少必填参数",
		),
		ErrorKind::ArgumentConflict => t(
			"Несовместимые параметры",
			"Conflicting arguments",
			"参数冲突",
		),
		ErrorKind::ValueValidation | ErrorKind::InvalidValue => t(
			"Неверное или отсутствующее значение",
			"Invalid or missing value",
			"值无效或缺失",
		),
		_ => error.exit(),
	};
	let detail = [
		arg,
		value(Key::InvalidSubcommand),
		value(Key::PriorArg),
		value(Key::InvalidValue),
	]
	.into_iter()
	.filter(|s| !s.is_empty())
	.collect::<Vec<_>>()
	.join(" · ");
	eprintln!("{message}: {detail}");
	if let Some(cause) = error.source() {
		eprintln!("{cause}");
	}
	for key in [
		Key::SuggestedSubcommand,
		Key::SuggestedArg,
		Key::SuggestedValue,
	] {
		if let Some(hint) = error.get(key) {
			eprintln!("{}: {hint}", t("Возможный вариант", "Suggestion", "建议"));
		}
	}
	if let Some(usage) = error.get(Key::Usage) {
		let usage = usage.to_string();
		eprintln!(
			"{}: {}",
			t("Запуск", "Usage", "用法"),
			usage.strip_prefix("Usage: ").unwrap_or(&usage)
		);
	}
	eprintln!("{}: --help", t("Справка", "Help", "帮助"));
	std::process::exit(error.exit_code())
}

fn main() -> ExitCode {
	core::init();
	let lang = locale();
	// В нейтральной локали сохраняем прежний язык каждого интерфейса.
	let action = lang.unwrap_or(Language::En).sync_scope(|| {
		let mut matches = command()
			.try_get_matches()
			.unwrap_or_else(|e| argument_error(e));
		Cli::from_arg_matches_mut(&mut matches)
			.unwrap_or_else(|e| e.exit())
			.command
	});
	#[cfg(target_os = "linux")]
	let lang = match &action {
		Action::Tui(_) | Action::Setup { .. } | Action::Env(_) | Action::Update(_) => {
			Some(lang.unwrap_or_default())
		}
		_ => lang,
	};
	lang.unwrap_or(Language::En)
		.sync_scope(|| match run(action) {
			Ok(()) => ExitCode::SUCCESS,
			Err(error) => {
				match Language::current() {
					Language::En => eprintln!("Error: {error:?}"),
					Language::Ru => eprintln!("Ошибка: {error:#}"),
					Language::Zh => eprintln!("错误：{error:#}"),
				}
				ExitCode::FAILURE
			}
		})
}

fn run(action: Action) -> Result<()> {
	use Action::*;
	match action {
		Uuid => println!("{}", credentials::uuid()?.as_str()),
		TurnKeypair => println!("{}", credentials::turn_keypair()?.as_str()),
		RealityKeypair => println!("{}", credentials::reality()?.as_str()),
		GenerateConfig => print!("{}", core::SAMPLE),
		GenerateSchema => println!("{}", serde_json::to_string_pretty(&core::schema())?),
		Licenses => print!("{}", include_str!("../THIRD_PARTY_NOTICES")),
		Version => println!("retriever {}", env!("CARGO_PKG_VERSION")),
		#[cfg(target_os = "linux")]
		Install {
			target,
			interactive,
		} => service::install(target.instance.as_deref(), interactive)?,
		#[cfg(not(target_os = "linux"))]
		Install { target } => service::install(target.instance.as_deref(), false)?,
		#[cfg(target_os = "linux")]
		Tui(target) => tui::run(target, tui::Mode::Home)?,
		#[cfg(target_os = "linux")]
		Setup {
			target,
			for_install,
		} => tui::run(target, tui::Mode::Setup { for_install })?,
		#[cfg(target_os = "linux")]
		Env(target) => tui::run(target, tui::Mode::Environment)?,
		Update(options) => service::update(options)?,
		Uninstall { purge } => service::manage("uninstall", None, purge)?,
		Start(i) => service::manage("start", i.instance.as_deref(), false)?,
		Stop(i) => service::manage("stop", i.instance.as_deref(), false)?,
		Restart(i) => service::manage("restart", i.instance.as_deref(), false)?,
		Status(i) => service::manage("status", i.instance.as_deref(), false)?,
		Logs(i) => service::manage("logs", i.instance.as_deref(), false)?,
		Enable(i) => service::manage("enable", i.instance.as_deref(), false)?,
		Disable(i) => service::manage("disable", i.instance.as_deref(), false)?,
		other => {
			tracing_subscriber::fmt()
				.with_writer(std::io::stderr)
				.with_max_level(tracing::Level::INFO)
				.init();
			tokio::runtime::Runtime::new()?.block_on(async {
				match other {
					GenerateMobileconfig { settings, dot } => {
						let dns = settings.load()?.smart_dns.context(t(
							"Нужна секция smartDns",
							"smartDns required",
							"需要 smartDns 配置段",
						))?;
						print!("{}", dns.mobileconfig(dot)?);
						Ok(())
					}
					#[cfg(target_os = "linux")]
					Tun {
						config,
						set,
						device,
						listener,
						source,
						route,
						exclude,
					} => {
						let cfg = core::parse(&core::document(config.as_deref(), &set, false)?)?;
						core::tun::linux(cfg, &device, listener, source, route, exclude).await
					}
					#[cfg(target_os = "linux")]
					Run(s) => {
						let path = s.config.clone().unwrap_or_else(|| "config.yaml".into());
						core::local::run(s.document()?, &path).await
					}
					#[cfg(not(target_os = "linux"))]
					Run(s) => core::run(s.document()?).await,
					Check(s) => check(s.load()?, None).await,
					Doctor { settings, url } => check(settings.load()?, Some(url)).await,
					#[cfg(target_os = "linux")]
					Health(s) => {
						let path = s.config.clone().unwrap_or_else(|| "config.yaml".into());
						core::local::health(s.load()?, &path).await
					}
					#[cfg(not(target_os = "linux"))]
					Health(s) => core::health(s.load()?).await,
					_ => unreachable!(),
				}
			})?;
		}
	}
	Ok(())
}
