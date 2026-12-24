use anyhow::{Context, Result, ensure};
use std::{path::PathBuf, process::Command};

#[derive(clap::Args)]
pub struct Update {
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

pub fn update(options: Update) -> Result<()> {
	let mut shell = installer("update");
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
