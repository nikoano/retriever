use anyhow::{Context, Result, ensure};
use retriever_core::updates::{Client, REPOSITORY};
use std::{
	path::{Path, PathBuf},
	process::Command,
	time::Duration,
};

#[derive(clap::Args)]
pub struct Update {
	/// Only check for a newer stable release
	#[arg(long, conflicts_with_all = ["from", "mirror"])]
	check: bool,
	/// Select the YAML with the update route (the binary is shared by all instances)
	#[arg(short, long, env = "RETR_CONFIG")]
	config: Option<PathBuf>,
	#[arg(long, hide = true, conflicts_with_all = ["from", "mirror", "check"])]
	expected: Option<String>,
	/// Copy a trusted local Retriever binary without downloading a release
	#[arg(long, value_name = "PATH", conflicts_with = "mirror")]
	from: Option<PathBuf>,
	/// Download from an HTTPS release directory ending in /vX.Y.Z
	#[arg(long, value_name = "URL")]
	mirror: Option<String>,
	/// Use a dedicated curl netrc file to authenticate to the mirror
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
				"В экземпляре {name} идёт пробный запуск. Сначала завершите его."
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
			"Выпуск изменился, повторите проверку"
		);
		println!("Retriever {CURRENT} · новых стабильных версий нет");
		return Ok(());
	};
	println!("Доступно обновление Retriever {CURRENT} → {v}");
	if options.check {
		return Ok(());
	}
	ensure!(
		options.expected.is_none_or(|value| value == v.to_string()),
		"Выпуск изменился, повторите проверку"
	);
	#[cfg(target_os = "linux")]
	ensure!(
		nix::unistd::Uid::effective().is_root(),
		"Для установки нужны права root"
	);
	let asset = match std::env::consts::ARCH {
		"x86_64" => "retriever-linux-amd64",
		"aarch64" => "retriever-linux-arm64",
		_ => anyhow::bail!("Поддерживаются Linux amd64 и arm64"),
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
		.context("Для проверки подписи нужен Cosign 3")?;
	ensure!(
		result.status.success(),
		"Не удалось подтвердить подпись Retriever {v}"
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
	println!("Retriever обновлён до {v}");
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
	let status = shell
		.status()
		.context("не удалось выполнить команду службы")?;
	ensure!(status.success(), "retriever {command}: {status}");
	Ok(())
}
