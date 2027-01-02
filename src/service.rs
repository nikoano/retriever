use anyhow::{Context, Result, ensure};
use retriever_core::updates::{Client, REPOSITORY};
use retriever_core::{language::t, tr};
use std::{
	path::{Path, PathBuf},
	process::Command,
	time::Duration,
};

#[derive(clap::Args)]
pub struct Update {
	#[arg(help = t("Только проверить наличие новой стабильной версии", "Only check for a newer stable release", "仅检查是否有新的稳定版本"))]
	#[arg(long, conflicts_with_all = ["from", "mirror"])]
	check: bool,
	#[arg(help = t("Файл YAML с маршрутом обновления для общего бинарника", "Select the YAML with the update route (the binary is shared by all instances)", "指定包含更新路由的 YAML 文件（所有实例共用二进制文件）"))]
	#[arg(short, long, env = "RETR_CONFIG")]
	config: Option<PathBuf>,
	#[arg(long, hide = true, conflicts_with_all = ["from", "mirror", "check"])]
	expected: Option<String>,
	#[arg(help = t("Скопировать доверенный локальный бинарник Retriever без загрузки выпуска", "Copy a trusted local Retriever binary without downloading a release", "复制受信任的本地 Retriever 二进制文件，无需下载"))]
	#[arg(long, value_name = "PATH", conflicts_with = "mirror")]
	from: Option<PathBuf>,
	#[arg(help = t("Загрузить из каталога HTTPS с адресом, оканчивающимся на /vX.Y.Z", "Download from an HTTPS release directory ending in /vX.Y.Z", "从以 /vX.Y.Z 结尾的 HTTPS 发布目录下载"))]
	#[arg(long, value_name = "URL")]
	mirror: Option<String>,
	#[arg(help = t("Отдельный файл netrc для аутентификации curl на зеркале", "Use a dedicated curl netrc file to authenticate to the mirror", "使用单独的 curl netrc 文件在镜像上进行身份验证"))]
	#[arg(long, value_name = "PATH", requires = "mirror")]
	netrc_file: Option<PathBuf>,
}

fn installer(command: &str) -> Command {
	let mut shell = Command::new("/bin/sh");
	shell.args(["-c", include_str!("../install.sh"), "retriever", command]);
	shell
}

const CURRENT: &str = env!("CARGO_PKG_VERSION");

pub fn update_client(path: Option<&Path>) -> Result<Client> {
	let default = Path::new("/etc/retriever/config.yaml");
	let path = match path {
		None if default.try_exists()? => Some(default),
		other => other,
	};
	Client::load(path)
}

#[cfg(target_os = "linux")]
async fn check_trials() -> Result<()> {
	let root = Path::new("/etc/retriever");
	let list = root.join(".instances");
	if !list.try_exists()? {
		return Ok(());
	}
	for name in std::fs::read_to_string(list)?.lines() {
		let path = root.join(format!("{name}.yaml"));
		// В старых выпусках канала управления ещё нет. Остановленные службы его тоже не имеют.
		if let Ok(mut process) = retriever_core::local::Client::connect(&path).await {
			ensure!(
				process.state().await?.trial.is_none(),
				tr!(
					"В экземпляре {name} идёт пробный запуск. Сначала завершите его.",
					"Trial in progress on {name}. Finish it first.",
					"实例 {name} 正在试用，请先结束试用。"
				)
			);
		}
	}
	Ok(())
}

async fn github(options: Update) -> Result<()> {
	let client = update_client(options.config.as_deref())?;
	let Some(v) = client.available().await? else {
		ensure!(
			options.expected.is_none(),
			t(
				"Выпуск изменился, повторите проверку",
				"Release changed. Check again.",
				"版本已更改，请重新检查"
			)
		);
		println!(
			"{}",
			tr!(
				"Retriever {CURRENT} · новых стабильных версий нет",
				"Retriever {CURRENT} · no newer stable release",
				"Retriever {CURRENT} · 没有更新的稳定版本"
			)
		);
		return Ok(());
	};
	println!(
		"{}",
		tr!(
			"Доступно обновление Retriever {CURRENT} → {v}",
			"Retriever update available: {CURRENT} → {v}",
			"有可用的 Retriever 更新：{CURRENT} → {v}"
		)
	);
	if options.check {
		return Ok(());
	}
	ensure!(
		options.expected.is_none_or(|value| value == v.to_string()),
		t(
			"Выпуск изменился, повторите проверку",
			"Release changed. Check again.",
			"版本已更改，请重新检查"
		)
	);
	#[cfg(target_os = "linux")]
	ensure!(
		nix::unistd::Uid::effective().is_root(),
		t(
			"Для установки нужны права root",
			"Installation requires root privileges",
			"安装需要 root 权限"
		)
	);
	let asset = match std::env::consts::ARCH {
		"x86_64" => "retriever-linux-amd64",
		"aarch64" => "retriever-linux-arm64",
		_ => anyhow::bail!(t(
			"Поддерживаются Linux amd64 и arm64",
			"Supported platforms: Linux amd64 and arm64",
			"支持 Linux amd64 和 arm64"
		)),
	};
	let dir = tempfile::tempdir()?;
	let binary = dir.path().join(asset);
	let bundle = dir.path().join("signature.json");
	std::fs::write(&bundle, client.signature(&v, asset).await?)?;
	client.download(&v.to_string(), asset, &binary).await?;
	let mut verify = tokio::process::Command::new("cosign");
	verify
		.kill_on_drop(true)
		.args(["verify-blob", "--bundle"])
		.arg(bundle)
		.args([
			"--certificate-identity",
			&format!("https://github.com/{REPOSITORY}/.github/workflows/build.yml@refs/tags/v{v}"),
			"--certificate-oidc-issuer",
			"https://token.actions.githubusercontent.com",
			"--timeout",
			"60s",
		])
		.arg(&binary);
	for name in [
		"HTTPS_PROXY",
		"https_proxy",
		"HTTP_PROXY",
		"http_proxy",
		"NO_PROXY",
		"no_proxy",
		"TUF_MIRROR",
		"TUF_ROOT_JSON",
		"SIGSTORE_ROOT_FILE",
		"SIGSTORE_CT_LOG_PUBLIC_KEY_FILE",
		"SIGSTORE_REKOR_PUBLIC_KEY",
		"SIGSTORE_TSA_CERTIFICATE_FILE",
	] {
		verify.env_remove(name);
	}
	if let Some(proxy) = client.proxy().await? {
		verify.env("HTTPS_PROXY", proxy);
	}
	let result = tokio::time::timeout(Duration::from_secs(90), verify.output())
		.await?
		.context(t(
			"Для проверки подписи нужен Cosign 3",
			"Signature verification requires Cosign 3",
			"验证签名需要 Cosign 3",
		))?;
	ensure!(
		result.status.success(),
		tr!(
			"Не удалось подтвердить подпись Retriever {v}",
			"Could not verify the signature of Retriever {v}",
			"无法验证 Retriever {v} 的签名"
		)
	);
	drop(client);
	#[cfg(target_os = "linux")]
	check_trials().await?;
	let mut shell = installer("update");
	shell
		.arg("--from")
		.arg(binary)
		.arg("--expected")
		.arg(CURRENT)
		.arg(v.to_string());
	run(shell, "update")?;
	println!(
		"{}",
		tr!(
			"Retriever обновлён до {v}",
			"Retriever updated to {v}",
			"Retriever 已更新到 {v}"
		)
	);
	Ok(())
}

pub fn update(options: Update) -> Result<()> {
	if options.from.is_none() && options.mirror.is_none() {
		return tokio::runtime::Runtime::new()?.block_on(github(options));
	}
	let runtime = tokio::runtime::Runtime::new()?;
	#[cfg(target_os = "linux")]
	runtime.block_on(check_trials())?;
	let mut shell = installer("update");
	let _route = if options.mirror.is_some() {
		let client = update_client(options.config.as_deref())?;
		if let Some(proxy) = runtime.block_on(client.proxy())? {
			shell
				.env("https_proxy", &proxy)
				.env("HTTPS_PROXY", proxy)
				.env("NO_PROXY", "")
				.env("no_proxy", "");
		}
		Some(client)
	} else {
		None
	};
	if let Some(path) = options.from {
		shell.arg("--from").arg(path);
	}
	if let Some(url) = options.mirror {
		shell.arg("--mirror").arg(url);
	}
	if let Some(path) = options.netrc_file {
		shell.arg("--netrc-file").arg(path);
	}
	run(shell, "update")
}

fn scoped(command: &str, instance: Option<&str>) -> Command {
	let mut shell = installer(command);
	if let Some(name) = instance {
		shell.args(["--instance", name]);
	}
	shell
}

pub fn install(instance: Option<&str>, interactive: bool) -> Result<()> {
	let mut shell = scoped("install", instance);
	shell.arg("--from").arg(std::env::current_exe()?);
	if interactive {
		shell.arg("--interactive");
	}
	run(shell, "install")
}

pub fn manage(command: &str, instance: Option<&str>, purge: bool) -> Result<()> {
	let mut shell = scoped(command, instance);
	if purge {
		shell.arg("--purge");
	}
	run(shell, command)
}

fn run(mut shell: Command, command: &str) -> Result<()> {
	let status = shell.status().context(t(
		"не удалось выполнить команду службы",
		"could not run the service command",
		"无法执行服务命令",
	))?;
	ensure!(status.success(), "retriever {command}: {status}");
	Ok(())
}
