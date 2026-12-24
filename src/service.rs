use anyhow::{Context, Result, ensure};
use std::process::Command;

pub fn manage(command: &str, instance: Option<&str>, purge: bool) -> Result<()> {
	let mut shell = Command::new("/bin/sh");
	shell.args(["-c", include_str!("../install.sh"), "retriever", command]);
	if let Some(name) = instance {
		shell.args(["--instance", name]);
	}
	if purge {
		shell.arg("--purge");
	}
	if command == "install" {
		shell.arg("--from").arg(std::env::current_exe()?);
	}
	let status = shell
		.status()
		.context("не удалось выполнить команду службы")?;
	ensure!(status.success(), "retriever {command}: {status}");
	Ok(())
}
