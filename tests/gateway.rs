mod common;

use anyhow::{Context, Result};
use common::{cli, reserve};
use std::{io::Write, time::Duration};
use tokio::{
	io::{AsyncReadExt, AsyncWriteExt},
	net::TcpStream,
	time::timeout,
};

#[test]
fn config_precedence_and_fail_closed() -> Result<()> {
	let mut yaml = tempfile::NamedTempFile::new()?;
	yaml.write_all(b"mirror: {listen: '127.0.0.1:8000', publicUrl: 'http://127.0.0.1:8000'}\nupstreams: [{type: direct}]\n")?;
	let command = || {
		let mut cmd = cli("check").into_std();
		cmd.env("RETR_CONFIG", yaml.path());
		cmd
	};
	assert!(!command().output()?.status.success());
	assert!(command().arg("--no-auth").output()?.status.success());
	assert!(
		command()
			.env("RETR_MIRROR__AUTH__PASSWORD", "0123")
			.env("RETR_CACHE__MAX_SIZE", "1GB")
			.arg("--cache")
			.output()?
			.status
			.success()
	);
	for bad in [
		"cache.maxSize=0",
		"cache.ttl=0s",
		"cache.enabled=true",
		"mirror.auth=bad",
		"mirror.listen=bad",
		"mirror.listen=127.0.0.1:0",
		"upstreams=[]",
	] {
		let out = command()
			.arg("--no-auth")
			.arg("--cache")
			.arg("--set")
			.arg(bad)
			.output()?;
		assert_eq!(out.status.code(), Some(1), "{bad}");
	}
	assert!(
		command()
			.env("RETR_MIRROR__AUTH__PASSWORD", "test")
			.env("RETR_CACHE__MAX_SIZE", "0")
			.args(["--cache", "--cache-max-size", "2GiB", "--cache-ttl", "1h"])
			.output()?
			.status
			.success()
	);
	assert!(
		!cli("check")
			.into_std()
			.args([
				"--set",
				"socks.listen=0.0.0.0:1080",
				"--set",
				"upstreams=[{type: direct}]"
			])
			.output()?
			.status
			.success()
	);
	Ok(())
}

#[tokio::test]
async fn read_only_mirror_authentication() -> Result<()> {
	let ([addr], _held) = reserve()?;
	let mut cmd = cli("run");
	cmd.env("RETR_MIRROR__LISTEN", addr.to_string())
		.env("RETR_MIRROR__PUBLIC_URL", format!("http://{addr}"))
		.env("RETR_MIRROR__AUTH__PASSWORD", "test")
		.env("RETR_UPSTREAMS", "[{type: direct}]");
	let mut child = common::start(&mut cmd, &[addr]).await?;
	timeout(Duration::from_secs(8), async {
		for (request, auth, status) in [
			("GET /v2/", "", "401"),
			("GET /v2/", "Bearer wrong", "401"),
			("GET /v2/", "Basic cmVhZGVyOnRlc3Q=", "200"),
			("GET /v2/", "Bearer test", "200"),
			("GET /v2/?ns=localhost", "Bearer test", "400"),
			("GET /npm/test", "Basic cHlwaTp0ZXN0", "400"),
			("PUT /v2/", "Bearer test", "405"),
			("CONNECT localhost:22", "Bearer test", "405"),
			("GET http://localhost/", "Bearer test", "400"),
			("GET /fixed/unknown/test", "Bearer test", "400"),
		] {
			let mut io = TcpStream::connect(addr).await?;
			io.write_all(
				format!(
					"{request} HTTP/1.1\r\nAuthorization: {auth}\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
				)
				.as_bytes(),
			)
			.await?;
			let mut reply = String::new();
			io.read_to_string(&mut reply).await?;
			assert_eq!(
				reply.split_whitespace().nth(1),
				Some(status),
				"{request}: {reply}"
			);
		}
		Ok::<_, anyhow::Error>(())
	})
	.await
	.context("listener timeout")??;
	child.kill().await?;
	Ok(())
}

#[test]
fn duplicate_acme_domain_requires_one_challenge_listener() -> Result<()> {
	let mut yaml = tempfile::NamedTempFile::new()?;
	yaml.write_all(b"http: {listen: '127.0.0.1:8443', tls: {mode: auto, domain: mirror.example.org}}\nmirror: {listen: '127.0.0.1:9443', publicUrl: 'https://mirror.example.org', auth: {password: test}, tls: {mode: auto, domain: mirror.example.org}}\nupstreams: [{type: direct}]\n")?;
	let run = |domain: &str| {
		cli("check")
			.into_std()
			.arg("-c")
			.arg(yaml.path())
			.args(["--set", &format!("http.tls.domain={domain}")])
			.output()
	};
	assert!(run("proxy.example.org")?.status.success());
	assert!(!run("MIRROR.EXAMPLE.ORG.")?.status.success());
	assert!(!run("mirror.example.org")?.status.success());
	Ok(())
}

#[test]
fn shutdown_timeout_precedence() -> Result<()> {
	let mut yaml = tempfile::NamedTempFile::new()?;
	yaml.write_all(
		b"socks: {listen: '127.0.0.1:1080'}\nupstreams: [{type: direct}]\nshutdownTimeout: 45s\n",
	)?;
	let mut command = cli("check").into_std();
	command.arg("-c").arg(yaml.path());
	assert!(command.output()?.status.success());
	command.env("RETR_SHUTDOWN_TIMEOUT", "invalid");
	assert!(!command.output()?.status.success());
	assert!(
		command
			.args(["--shutdown-timeout", "0s"])
			.output()?
			.status
			.success()
	);
	Ok(())
}

#[test]
fn cli_language_priority_and_machine_output() -> Result<()> {
	let mut yaml = tempfile::NamedTempFile::new()?;
	yaml.write_all(b"metrics: {listen: '127.0.0.1:9090'}")?;
	for (all, messages, lang, title, check, config) in [
		(
			"ru_RU.UTF-8",
			"zh_CN",
			"en",
			"Команды:",
			"Конфигурация в порядке",
			"Путь к файлу YAML",
		),
		("", "zh-Hans", "ru", "命令:", "配置正常", "YAML 文件路径"),
		(
			"",
			"",
			"en_GB",
			"Commands:",
			"configuration OK",
			"Path to the YAML file",
		),
		(
			"C",
			"ru",
			"ru",
			"Commands:",
			"configuration OK",
			"Path to the YAML file",
		),
		("", "", "zh_CN.UTF-8", "命令:", "配置正常", "YAML 文件路径"),
	] {
		let run = |action, args: &[&str]| -> Result<String> {
			let output = cli(action)
				.into_std()
				.args(args)
				.env("LC_ALL", all)
				.env("LC_MESSAGES", messages)
				.env("LANG", lang)
				.output()?;
			assert!(
				output.status.success(),
				"{}",
				String::from_utf8_lossy(&output.stderr)
			);
			Ok(String::from_utf8(output.stdout)?)
		};
		assert!(run("--help", &[])?.contains(title));
		assert!(run("help", &["check"])?.contains(config));
		assert_eq!(
			run("check", &["-c", yaml.path().to_str().unwrap()])?.trim(),
			check
		);
		assert_eq!(
			run("version", &[])?.trim(),
			concat!("retriever ", env!("CARGO_PKG_VERSION"))
		);
		assert_eq!(run("generate-config", &[])?, retriever_core::SAMPLE);
	}
	Ok(())
}

#[test]
fn cli_errors_keep_arguments_and_exit_status() -> Result<()> {
	for (lang, args, expected) in [
		(
			"ru",
			&["check", "--bad"][..],
			["Неизвестный параметр", "--bad"],
		),
		("zh", &["unknown"][..], ["未知命令", "unknown"]),
		("ru", &["chek"][..], ["Возможный вариант", "check"]),
		(
			"zh",
			&["update", "--netrc-file", "fixture"][..],
			["缺少必填参数", "--mirror"],
		),
		(
			"en",
			&["check", "--bad"][..],
			["unexpected argument", "--bad"],
		),
		("zh", &["doctor", "--url"][..], ["值无效或缺失", "--url"]),
		(
			"ru",
			&["update", "--check", "--from", "file"][..],
			["--check", "--from"],
		),
		(
			"zh",
			&["check", "--metrics-listen", "bad"][..],
			["--metrics-listen", "bad"],
		),
	] {
		let output = cli(args[0])
			.into_std()
			.args(&args[1..])
			.env("LANG", lang)
			.output()?;
		let error = String::from_utf8(output.stderr)?;
		assert_eq!(output.status.code(), Some(2), "{error}");
		assert!(output.stdout.is_empty() && error.contains("--help"));
		for text in expected {
			assert!(error.contains(text), "{text}: {error}");
		}
	}
	Ok(())
}

#[tokio::test]
async fn cli_diagnostics_localize_failures_and_preserve_endpoint_names() -> Result<()> {
	let mut yaml = tempfile::NamedTempFile::new()?;
	yaml.write_all(
		b"socks: {listen: '127.0.0.1:1080'}\nupstreams: [{name: office, type: direct}]\n",
	)?;
	let ([addr], _held) = reserve()?;
	for (lang, prefix, upstream, listener, unavailable) in [
		("en", "Error:", "upstream", "listener", "unavailable"),
		("ru", "Ошибка:", "Выход", "Вход", "недоступно"),
		("zh", "错误：", "出站", "入站", "不可用"),
	] {
		let out = cli("doctor")
			.env("LANG", lang)
			.arg("-c")
			.arg(yaml.path())
			.arg("--url")
			.arg(format!("https://{addr}/"))
			.output()
			.await?;
		assert_eq!(out.status.code(), Some(1));
		let err = String::from_utf8(out.stderr)?;
		assert!(
			err.contains(prefix)
				&& err.contains(&format!("{upstream} office (proxy) -> 127.0.0.1")),
			"{err}"
		);
		let text = String::from_utf8(out.stdout)?;
		assert!(
			text.contains(&format!("{listener} socks -> {unavailable}")),
			"{text}"
		);
	}
	let out = cli("generate-mobileconfig")
		.env("LANG", "zh")
		.arg("-c")
		.arg(yaml.path())
		.output()
		.await?;
	assert_eq!(out.status.code(), Some(1));
	assert!(String::from_utf8(out.stderr)?.contains("需要 smartDns 配置段"));
	let out = cli("doctor")
		.env("LANG", "ru")
		.args(["--dashboard-listen", "127.0.0.1:9091"])
		.output()
		.await?;
	assert_eq!(out.status.code(), Some(1));
	assert!(String::from_utf8(out.stderr)?.contains("Для Doctor нужны выходы"));
	Ok(())
}
