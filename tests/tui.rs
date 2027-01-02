#![cfg(target_os = "linux")]

mod common;

use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use common::cli;
use nix::{
	fcntl::{FcntlArg, OFlag, fcntl},
	pty::{Winsize, openpty},
	sys::termios::tcgetattr,
};
use std::{
	fs::{self, File},
	io::{ErrorKind, Read, Write},
	path::Path,
	time::Duration,
};
use tokio::time::{sleep, timeout};

async fn session(dir: &Path, action: &str, steps: &[(&str, &str)]) -> Result<()> {
	session_with_locale(dir, action, "", steps).await
}

async fn session_with_locale(
	dir: &Path,
	action: &str,
	locale: &str,
	steps: &[(&str, &str)],
) -> Result<()> {
	let size = Winsize {
		ws_row: 24,
		ws_col: 100,
		ws_xpixel: 0,
		ws_ypixel: 0,
	};
	let pty = openpty(&size, None)?;
	let mut master = File::from(pty.master);
	fcntl(&master, FcntlArg::F_SETFL(OFlag::O_NONBLOCK))?;
	let original = tcgetattr(&pty.slave)?;
	let mut child = cli(action)
		.env("LC_MESSAGES", locale)
		.env("HOME", dir)
		.env("EDITOR", "/bin/false")
		.env("PATH", "/usr/bin:/bin")
		.env("TERM", "xterm-256color")
		.current_dir(dir)
		.args(["-c", "config.yaml"])
		.stdin(pty.slave.try_clone()?)
		.stdout(pty.slave.try_clone()?)
		.spawn()?;
	let mut buf = [0; 16384];
	let mut screen = Vec::new();
	// После широких символов Ratatui явно переставляет курсор.
	let position = regex::Regex::new(r"\x1b\[\d+;\d+H")?;
	let result = timeout(Duration::from_secs(15), async {
		for &(wait, keys) in steps {
			loop {
				match master.read(&mut buf) {
					Ok(n) => screen.extend_from_slice(&buf[..n]),
					Err(e) if e.kind() == ErrorKind::WouldBlock => {
						ensure!(
							child.try_wait()?.is_none(),
							"Преждевременный выход перед {wait}"
						);
						sleep(Duration::from_millis(10)).await;
					}
					Err(e) => return Err(e.into()),
				}
				if position
					.replace_all(&String::from_utf8_lossy(&screen), "")
					.contains(wait)
				{
					screen.clear();
					master.write_all(keys.as_bytes())?;
					break;
				}
			}
		}
		while child.try_wait()?.is_none() {
			match master.read(&mut buf) {
				Ok(n) => screen.extend_from_slice(&buf[..n]),
				Err(e) if e.kind() == ErrorKind::WouldBlock => {
					sleep(Duration::from_millis(10)).await
				}
				Err(e) => return Err(e.into()),
			}
		}
		ensure!(child.wait().await?.success(), "Ошибка {action}");
		Ok::<_, anyhow::Error>(())
	})
	.await;
	ensure!(
		result.is_ok(),
		"Таймаут {action} · {}",
		String::from_utf8_lossy(&screen)
	);
	result??;
	assert_eq!(tcgetattr(&pty.slave)?.local_flags, original.local_flags);
	Ok(())
}

#[tokio::test]
async fn locale_reaches_the_menu_environment_setup_fields_and_errors() -> Result<()> {
	let dir = tempfile::tempdir()?;
	for (locale, menu, rollback, proxy, listen, address, error) in [
		(
			"en_US.UTF-8",
			"Overview and statistics",
			"Rollback",
			"Local proxy",
			"Address",
			"Enable dashboard",
			"dashboard URL starting",
		),
		(
			"zh_CN.UTF-8",
			"概览与统计",
			"回滚",
			"本地代理",
			"地址",
			"请先启用",
			"统计面板地址",
		),
	] {
		session_with_locale(
			dir.path(),
			"tui",
			locale,
			&[(menu, "\r"), (address, "\x15bad\r"), (error, "\rq")],
		)
		.await?;
		session_with_locale(dir.path(), "env", locale, &[(rollback, "q")]).await?;
		session_with_locale(
			dir.path(),
			"setup",
			locale,
			&[(proxy, "\r"), (listen, "\x03")],
		)
		.await?;
	}
	assert!(!dir.path().join("config.yaml").exists());
	Ok(())
}

#[tokio::test]
async fn diagnostics_read_the_selected_yaml_and_reject_invalid_instance_names() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let root = dir.path();
	fs::write(root.join("config.yaml"), MIXED)?;
	fs::write(root.join("wrong.yaml"), "invalid: file")?;
	session_with_locale(
		root,
		"tui",
		"en_US.UTF-8",
		&[
			("Overview and statistics", "jjjjj\r\r"),
			("OK", "\r\x1b[Hj\r\x1b[Fk\r"),
			("Install a named instance", "../bad\r"),
			("Error", "\r\r\x1b[F\r"),
			("YAML path", "j\r\x15\x1b[200~wrong.yaml\x1b[201~\r"),
			("wrong.yaml", "jjjj\r\r"),
			("Check failed", "\rq"),
		],
	)
	.await?;
	assert_eq!(fs::read_to_string(root.join("config.yaml"))?, MIXED);
	assert_eq!(
		fs::read_to_string(root.join("wrong.yaml"))?,
		"invalid: file"
	);
	Ok(())
}

#[tokio::test]
async fn ssh_wizard_reports_invalid_host_and_checks_imported_port_before_connecting() -> Result<()>
{
	let dir = tempfile::tempdir()?;
	let root = dir.path();
	fs::create_dir(root.join(".ssh"))?;
	fs::write(
		root.join(".ssh/config"),
		"Host office\n User demoacct\n Port invalid\n IdentityFile ~/.ssh/demo\n",
	)?;
	session_with_locale(
		root,
		"setup",
		"en",
		&[
			("Local proxy", "j\r\x1b[Fk\r"),
			("Import Host", "bad\r"),
			("not found", "\r\roffice\r"),
			("demoacct", "j\r"),
			("invalid", "\rqq"),
		],
	)
	.await?;
	assert!(!root.join("config.yaml").exists());
	Ok(())
}

#[tokio::test]
async fn setup_picks_files_and_preserves_a_multiline_host_key() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let root = dir.path();
	fs::create_dir(root.join("keys"))?;
	for name in ["host", "client"] {
		ensure!(
			std::process::Command::new("ssh-keygen")
				.current_dir(root)
				.args([
					"-q",
					"-t",
					"ed25519",
					"-N",
					"",
					"-f",
					&format!("keys/{name}")
				])
				.status()?
				.success(),
			"ssh-keygen"
		);
	}
	let key = fs::read_to_string(root.join("keys/host"))?;
	let paste = format!("\x1b[200~{}\x1b[201~\r", key.replace('\n', "\r\n"));
	session(
		root,
		"setup",
		&[
			("Локальный", "jjjjjjjj\r"),
			("Ключ сервера", "jjjjj\rj\r"),
			(
				"Ввести путь",
				"\x1b[200~-----BEGIN OPENSSH PRIVATE KEY-----\x1b[201~",
			),
			("В поле пути", "\r\x1b"),
			("Ключ сервера", "k\rj\r\r"),
			("Ctrl+N", &paste),
			("BEGIN", "j\r\r"),
			("Backspace", "/keys\r\r/client.pub\r\r"),
			("client.pub", "\r"),
			("Prometheus", "\r\r"),
			("YAML?", "y"),
			("сохранена", "\r"),
		],
	)
	.await?;
	let yaml = fs::read_to_string(root.join("config.yaml"))?;
	let doc: serde_json::Value = noyalib::from_str(&yaml)?;
	let server = &doc["listeners"][0];
	assert_eq!(server["username"], "retr");
	assert_eq!(server["listen"], "0.0.0.0:2222");
	assert_eq!(server["hostKeyContent"], key);
	assert_eq!(
		server["authorizedKeys"],
		root.join("keys/client.pub").to_string_lossy().as_ref()
	);
	Ok(())
}

#[tokio::test]
async fn setup_pins_first_ssh_key_in_saved_profile() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let root = dir.path();
	let ([addr], _held) = common::reserve()?;
	for name in ["host", "client"] {
		ensure!(
			std::process::Command::new("ssh-keygen")
				.current_dir(root)
				.args(["-q", "-t", "ed25519", "-N", "", "-f", name])
				.status()?
				.success(),
			"ssh-keygen"
		);
	}
	fs::write(
		root.join("server.yaml"),
		format!(
			"server: {{listen: '{addr}', username: retr, hostKey: host, authorizedKeys: client.pub}}"
		),
	)?;
	let mut server = cli("run")
		.current_dir(root)
		.args(["-c", "server.yaml"])
		.spawn()?;
	timeout(Duration::from_secs(8), async {
		while tokio::net::TcpStream::connect(addr).await.is_err() {
			sleep(Duration::from_millis(25)).await;
		}
	})
	.await?;
	let fields = format!("j\r127.0.0.1\r\r\x15{}\rj\rjj\r\x1b[Fkk\r", addr.port());
	fs::create_dir(root.join(".ssh"))?;
	let known = root.join(".ssh/known_hosts");
	fs::write(
		&known,
		format!(
			"[127.0.0.1]:{} {}",
			addr.port(),
			fs::read_to_string(root.join("client.pub"))?
		),
	)?;
	session(
		root,
		"setup",
		&[
			("Локальный", "j\r"),
			("2222", &fields),
			("known_hosts", "\rqq"),
		],
	)
	.await?;
	assert!(!root.join("config.yaml").exists());
	fs::remove_file(known)?;
	session(
		root,
		"setup",
		&[
			("Локальный", "j\r"),
			("2222", &fields),
			("Prometheus", "\r\r"),
			("YAML?", "y"),
			("сохранена", "\r"),
		],
	)
	.await?;
	server.kill().await?;
	let yaml = fs::read_to_string(root.join("config.yaml"))?;
	let doc: serde_json::Value = noyalib::from_str(&yaml)?;
	let exit = &doc["upstreams"][0];
	assert_eq!(exit["agent"], true);
	let public = fs::read_to_string(root.join("host.pub"))?;
	assert_eq!(
		public.split_whitespace().take(2).collect::<Vec<_>>(),
		exit["serverHostKey"]
			.as_str()
			.unwrap()
			.split_whitespace()
			.take(2)
			.collect::<Vec<_>>()
	);
	assert_eq!(exit["port"], addr.port());
	assert!(
		cli("check")
			.current_dir(root)
			.args(["-c", "config.yaml"])
			.status()
			.await?
			.success()
	);
	Ok(())
}

#[tokio::test]
async fn setup_cancels_without_writing_then_saves_valid_config() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let path = dir.path().join("config.yaml");
	session(dir.path(), "setup", &[("Локальный", "\x03")]).await?;
	assert!(!path.exists());
	session(
		dir.path(),
		"setup",
		&[
			("Локальный", "\r\x1b[F\r"),
			("Prometheus", " \r\x1b[F\r"),
			("Проверить и сохранить", "\r"),
			("YAML?", "y"),
			("сохранена", "\r"),
		],
	)
	.await?;
	assert!(fs::read_to_string(&path)?.contains("dashboard"));
	assert!(cli("check").arg("-c").arg(path).status().await?.success());
	Ok(())
}

const MIXED: &str = "listeners:
  - {name: apps, type: mixed, listen: '127.0.0.1:7890', via: [local]}
upstreams:
  - {name: local, type: direct}
";

#[tokio::test]
async fn setup_copies_only_the_selected_web_link_after_confirmation() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let path = dir.path().join("config.yaml");
	let config = "listeners:
  - name: one
    type: telegramWeb
    listen: 127.0.0.1:443
    domain: other.example.com
    keys: [{name: Alice, secret: ddffffffffffffffffffffffffffffffff}]
    tls: {mode: auto}
    site: {theme: ceramics}
  - name: two
    type: telegramWeb
    listen: 127.0.0.2:443
    domain: proxy.example.com
    keys:
      - {name: Bob, secret: dd11111111111111111111111111111111}
      - {name: Tablet, secret: dd000102030405060708090a0b0c0d0e0f}
    tls: {mode: auto}
    site: {theme: ceramics}
upstreams: [{type: direct}]";
	fs::write(&path, config)?;
	let link = "tg://webproxy?server=proxy.example.com&secret=dd000102030405060708090a0b0c0d0e0f";
	let clipboard = format!("\x1b]52;c;{}\x07", STANDARD.encode(link));
	session(
		dir.path(),
		"setup",
		&[
			("QR-коды", "\x1b[F\r"),
			("выбор входа", "j\r"),
			("черновика", "\r"),
			("терминал.", "n"),
			("черновика", "j\r"),
			("терминал.", "y"),
			("секрет доступа", "\t"),
			("█", "c"),
			(&clipboard, "\rqq"),
		],
	)
	.await?;
	assert_eq!(fs::read_to_string(path)?, config);
	Ok(())
}

#[tokio::test]
async fn setup_writes_one_named_key_and_previews_its_secret() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let path = dir.path().join("config.yaml");
	session(
		dir.path(),
		"setup",
		&[
			("Локальный", "\x1b[Fk\r"),
			(
				"https-lanes",
				"j\rproxy.example.com\rjj\r\x15phone\r\x1b[F\r",
			),
			("Prometheus", "\rjjjj\r"),
			("dd", "\r\x1b[H\r"),
			("YAML?", "y"),
			("сохранена", "\r"),
		],
	)
	.await?;
	let config = fs::read_to_string(path)?;
	let root: serde_json::Value = noyalib::from_str(&config)?;
	let web = &root["listeners"][0];
	assert_eq!(web["keys"].as_array().unwrap().len(), 1);
	assert_eq!(web["keys"][0]["name"], "phone");
	assert!(web.get("secret").is_none());
	assert!(
		web["keys"][0]["secret"]
			.as_str()
			.is_some_and(|s| s.starts_with("dd") && s.len() == 34)
	);
	Ok(())
}

#[tokio::test]
async fn setup_only_disables_the_selected_key_for_the_running_process() -> Result<()> {
	use retriever_core::engine;
	let dir = tempfile::tempdir()?;
	let root = dir.path();
	let ([addr], _held) = common::reserve()?;
	let cert = rcgen::generate_simple_self_signed(vec!["proxy.example.com".into()])?;
	fs::write(root.join("cert.pem"), cert.cert.pem())?;
	fs::write(root.join("key.pem"), cert.signing_key.serialize_pem())?;
	let config = format!(
		"listeners:
  - name: tg
    type: telegramWeb
    listen: '{addr}'
    domain: proxy.example.com
    keys:
      - {{name: Laptop, secret: dd000102030405060708090a0b0c0d0e0f}}
      - {{name: Tablet, secret: dd11111111111111111111111111111111}}
    tls: {{mode: manual, cert: cert.pem, key: key.pem}}
    site: {{theme: ceramics}}
upstreams: [{{type: direct}}]"
	);
	let file = root.join("config.yaml");
	fs::write(&file, &config)?;
	let start = async || {
		common::start(
			cli("run").current_dir(root).args(["-c", "config.yaml"]),
			&[addr],
		)
		.await
	};
	let mut server = start().await?;
	let web = engine::telegram_web_access(&engine::document(&config)?)?
		.remove(0)
		.local();
	assert!(web.online());
	let original = web.list()?.remove(1);
	let toggle = async |keys: &str| {
		session(
			root,
			"setup",
			&[("QR-коды", &format!("\x1b[F\rj\r{keys}qq"))],
		)
		.await
	};
	toggle("j\rn").await?;
	assert!(web.list()?[1].enabled);
	toggle("j\ry").await?;
	let keys = web.list()?;
	assert!(keys[0].enabled && !keys[1].enabled);
	assert!(web.link(&keys[1].id).is_err());
	assert!(web.set_enabled(&original.id, true).is_err());
	toggle("\ry").await?;
	assert!(web.list()?[1].enabled);
	toggle("j\ry").await?;
	assert!(!web.list()?[1].enabled);
	// Другая копия YAML с новым ключом не должна повторно выдать отозванную ссылку.
	let edited = config.replace(
		"keys:",
		"keys:\n      - {name: Extra, secret: dd22222222222222222222222222222222}",
	);
	let other = engine::telegram_web_access(&engine::document(&edited)?)?
		.remove(0)
		.local();
	assert!(other.list().is_err());
	fs::write(&file, &edited)?;
	session(
		root,
		"setup",
		&[("QR-коды", "\x1b[F\r"), ("Отключён", "qq")],
	)
	.await?;
	assert_eq!(fs::read_to_string(&file)?, edited);
	fs::write(&file, &config)?;
	server.kill().await?;
	assert_eq!(fs::read_to_string(&file)?, config);
	let mut restarted = start().await?;
	assert!(web.online() && web.list()?.iter().all(|key| key.enabled));
	restarted.kill().await?;
	Ok(())
}

#[tokio::test]
async fn setup_restores_original_yaml_after_adding_dashboard() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let path = dir.path().join("config.yaml");
	let original = format!("# local profile\n{MIXED}");
	fs::write(&path, &original)?;
	session(
		dir.path(),
		"setup",
		&[
			("Редактировать", "jj\ry"),
			("Prometheus", " \r\x1b[F\r\r"),
			("YAML?", "y"),
			("сохранена", "\r"),
		],
	)
	.await?;
	assert!(fs::read_to_string(&path)?.contains("dashboard"));
	session(
		dir.path(),
		"setup",
		&[
			("резервную", "\x1b[F\r\r"),
			("YAML?", "y"),
			("сохранена", "\r"),
		],
	)
	.await?;
	assert_eq!(fs::read_to_string(path)?, original);
	Ok(())
}

#[tokio::test]
async fn localized_docker_fields_show_shell_hint_and_preview_without_writing() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let root = dir.path();
	let executable = format!("j\r{}/missing\rj\r", root.display());
	let config = format!("j\r{}/team's\rj\r", root.display());
	for (locale, rollback, directory, defaults, missing) in [
		(
			"ru",
			"Откат",
			"конфигурации",
			"стандартных настроек",
			"найдена",
		),
		("en", "Rollback", "directory", "default settings", "found"),
		("zh", "回滚", "配置目录", "使用默认设置", "找不到可执行文件"),
	] {
		session_with_locale(
			root,
			"env",
			locale,
			&[
				(rollback, "\r \r\r"),
				// После ввода прокси включаем mixed и задаём пути к программе и конфигурации.
				(directory, "\r\rhttp://127.0.0.1:3128\rjjjj\rjj\r"),
				("PATH", &executable),
				(defaults, &config),
				("team'\\''s'", "\rj\r"),
				(missing, "\r\x1b[F\rj\r"),
				("socks5h://127.0.0.1:3128", "\rqqq"),
			],
		)
		.await?;
		assert!(!root.join("team's").exists());
		assert!(!root.join(".config/retriever/environment.json").exists());
	}
	Ok(())
}

#[tokio::test]
async fn localized_hub_rejects_paths_and_requires_a_catalog_before_comparison() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let state = dir.path().join(".config/retriever/environment.json");
	for [
		locale,
		rollback,
		token,
		invalid,
		credentials,
		refresh,
		forget,
	] in [
		[
			"ru",
			"Откат",
			"чтения",
			"параметров",
			"Проверьте",
			"Сначала",
			"сохранятся",
		],
		[
			"en",
			"Rollback",
			"token",
			"parameters",
			"Check the Hub",
			"first",
			"unchanged",
		],
		[
			"zh",
			"回滚",
			"读取令牌",
			"参数",
			"请检查",
			"请先刷新",
			"保持不变",
		],
	] {
		session_with_locale(
			dir.path(),
			"env",
			locale,
			&[
				(rollback, "jj\r"),
				(token, "\rhttps://hub.example.org/path\r"),
				(invalid, "\rj\rtest\r"),
				("test", "j\r"),
				(credentials, "\rj\r"),
				(refresh, "\rjj\r"),
				(forget, "nqq"),
			],
		)
		.await?;
		assert!(!state.exists());
	}
	Ok(())
}

#[tokio::test]
async fn docker_engine_template_uses_local_http_address() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let root = dir.path();
	fs::write(root.join("config.yaml"), MIXED)?;
	session(
		root,
		"env",
		&[
			("Откат", "j\r"),
			("Docker Engine", "\rj\rj\r"),
			("7890", "\r\x1b[F\r\r"),
			("https-proxy", "yj\rdaemon.json\r"),
			("сохранён", "\rqqq"),
		],
	)
	.await?;
	let config: serde_json::Value = serde_json::from_slice(&fs::read(root.join("daemon.json"))?)?;
	assert_eq!(
		config["proxies"],
		serde_json::json!({
			"http-proxy": "http://127.0.0.1:7890",
			"https-proxy": "http://127.0.0.1:7890"
		})
	);
	assert_eq!(fs::read_to_string(root.join("config.yaml"))?, MIXED);
	Ok(())
}

#[tokio::test]
async fn configure_clients_together_then_undo_one() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let root = dir.path();
	let git = root.join(".gitconfig");
	let docker = root.join(".docker/config.json");
	fs::create_dir(root.join(".docker"))?;
	fs::write(&docker, r#"{"auths":{"registry":{"auth":"existing"}}}"#)?;
	session(
		root,
		"env",
		&[
			("Откат", "\r"),
			("Docker CLI", " jjjjj \r"),
			("Задать общие", "\r\r\r"),
			("Адрес без пути", "http://127.0.0.1:3128\r\x1b[F\r\x1b[F\r"),
			("связанные поля", "\r"),
			("Записать изменения?", "y"),
			("Изменения записаны", "\rq"),
		],
	)
	.await?;
	assert!(fs::read_to_string(&docker)?.contains("existing"));
	assert!(fs::read_to_string(&docker)?.contains("127.0.0.1:3128"));
	assert!(fs::read_to_string(&git)?.contains("127.0.0.1:3128"));
	session(
		root,
		"env",
		&[
			("Откат", "\x1b[F\r"),
			("последняя запись", "\r\r"),
			("Записать изменения?", "y"),
			("Изменения записаны", "\rq"),
		],
	)
	.await?;
	assert_eq!(
		fs::read_to_string(docker)?,
		r#"{"auths":{"registry":{"auth":"existing"}}}"#
	);
	assert!(fs::read_to_string(git)?.contains("127.0.0.1:3128"));
	Ok(())
}

#[tokio::test]
async fn dashboard_retries_authentication_and_local_stats_work_without_a_password() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let root = dir.path();
	let ([addr, proxy], _held) = common::reserve()?;
	let yaml = format!(
		"dashboard: {{listen: '{addr}', auth: {{username: alice, password: known}}}}
listeners: [{{name: branch, type: mixed, listen: '{proxy}', via: [edge]}}]
upstreams: [{{name: edge, type: direct}}]"
	);
	fs::write(root.join("config.yaml"), &yaml)?;
	let mut server = common::start(
		cli("run").current_dir(root).args(["-c", "config.yaml"]),
		&[addr, proxy],
	)
	.await?;
	session_with_locale(
		root,
		"tui",
		"ru_RU.UTF-8",
		&[
			("Обзор и статистика", "\r\r"),
			("Логин панели", "alice\r"),
			("Пароль панели", "wrong\r"),
			("Неверные данные", "alice\rknown\r"),
			("Получено", "qq"),
		],
	)
	.await?;
	session_with_locale(
		root,
		"tui",
		"en_US.UTF-8",
		&[
			("Overview and statistics", "\x1b[Fk\r\r"),
			("Received", "\t\r"),
			("branch", "\r3\r"),
			("Idle", "\r\x1b[Z\x1b[C"),
			("1h", "\x1b[Drjqj\r"),
			("passwordrequired", "\rj\r"),
			("listeners", "\rj\r"),
			("Startup settings", "\rj\r"),
			("Hubagents", "\r\x1b[Fk\r"),
			("upstreams.", "\rqq"),
		],
	)
	.await?;
	session_with_locale(
		root,
		"setup",
		"zh_CN.UTF-8",
		&[
			("检查并保存", "\r"),
			("编辑器异常退出", "\r\x1b[Fk\r\r"),
			("替换草稿", "n\r\ryjjjj\r"),
			("known", "\rq"),
		],
	)
	.await?;
	server.kill().await?;
	assert_eq!(fs::read_to_string(root.join("config.yaml"))?, yaml);
	Ok(())
}

#[tokio::test]
async fn stats_reads_the_running_instance_and_exits() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let ([addr], _held) = common::reserve()?;
	fs::write(
		dir.path().join("config.yaml"),
		format!("dashboard: {{listen: '{addr}'}}"),
	)?;
	let mut server = common::start(
		cli("run")
			.current_dir(dir.path())
			.args(["-c", "config.yaml"]),
		&[addr],
	)
	.await?;
	let result = session(
		dir.path(),
		"tui",
		&[
			("Обзор и статистика", "\r"),
			("Адрес панели", "\r"),
			("каждые", "23456"),
			("Панель без Hub", "qq"),
		],
	)
	.await;
	server.kill().await?;
	result
}

#[tokio::test]
async fn control_without_bot_or_dashboard_binds_approval_to_session_and_generation() -> Result<()> {
	use retriever_core::local::{Client, Reply, Request::*};
	let dir = tempfile::tempdir()?;
	let root = dir.path();
	let ([start, temp], _held) = common::reserve()?;
	let path = root.join("config.yaml");
	let original = format!("metrics: {{listen: '{start}'}}");
	let new = format!("metrics: {{listen: '{temp}'}}");
	fs::write(&path, &original)?;
	let mut server = common::start(cli("run").arg("-c").arg(&path), &[start]).await?;
	let mut a = Client::connect(&path).await?;
	let mut b = Client::connect(&path).await?;
	assert!(!a.state().await?.temporary);
	assert!(
		a.call(Statistics("range=5m".into()))
			.await?
			.text()?
			.contains("\"totals\"")
	);
	assert!(a.call(Services).await?.text()?.contains("SmartDNS"));
	assert!(a.call(ClearDns).await?.text()?.contains("очищен"));
	assert!(a.call(ClearMirror).await.is_err());
	assert!(a.call(Reconnect("none".into())).await.is_err());
	assert!(a.call(Refresh).await.is_err());
	assert!(
		a.call(Diagnose("http://user:pass@bad.test".into()))
			.await
			.is_err()
	);
	assert!(a.call(Agent("missing".into())).await.is_err());
	assert!(a.call(Check("not a document".into())).await.is_err());
	assert!(a.call(Apply { timed: true }).await.is_err());
	for client in [&mut a, &mut b] {
		let Reply::Checked {
			allowed, seconds, ..
		} = client.call(Check(new.clone())).await?
		else {
			panic!()
		};
		assert!(allowed);
		assert_eq!(seconds, 300);
	}
	let mut unknown = Client::connect(&path).await?;
	assert!(unknown.call(Apply { timed: false }).await.is_err());
	assert!(
		a.call(Apply { timed: true })
			.await?
			.text()?
			.contains("запущены")
	);
	assert!(b.call(Apply { timed: true }).await.is_err());
	assert!(unknown.call(ClearDns).await.is_err());
	drop(a);
	let mut a = Client::connect(&path).await?;
	let state = a.state().await?;
	assert!(state.temporary);
	let (id, remaining) = state.trial.unwrap();
	assert!(remaining > 0 && remaining <= 300);
	assert!(cli("health").arg("-c").arg(&path).status().await?.success());
	assert!(tokio::net::TcpStream::connect(temp).await.is_ok());
	assert!(tokio::net::TcpStream::connect(start).await.is_err());
	assert!(a.call(Check(new.clone())).await.is_err());
	assert!(a.call(Restore).await.is_err());
	assert!(
		a.call(Export { base: true })
			.await?
			.text()?
			.contains(&start.to_string())
	);
	assert!(
		a.call(Export { base: false })
			.await?
			.text()?
			.contains(&temp.to_string())
	);
	assert!(a.call(Undo(id + 1)).await?.text()?.contains("изменилось"));
	assert!(a.call(Undo(id)).await?.text()?.contains("восстановлена"));
	assert!(!a.state().await?.temporary);
	assert!(tokio::net::TcpStream::connect(start).await.is_ok());
	for timed in [true, false] {
		a.call(Check(new.clone())).await?;
		a.call(Apply { timed }).await?;
		let state = a.state().await?;
		if timed {
			let (trial, _) = state.trial.unwrap();
			assert!(a.call(Keep(trial)).await?.text()?.contains("отменён"));
		}
		let state = a.state().await?;
		assert!(state.temporary && state.trial.is_none());
		a.call(Restore).await?;
		assert!(!a.state().await?.temporary);
	}
	assert_eq!(fs::read_to_string(&path)?, original);
	server.kill().await?;
	Ok(())
}

#[tokio::test]
async fn update_check_rejects_an_insecure_mirror_without_replacing_files() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let path = dir.path().join("config.yaml");
	let original = "updates: {mirror: 'http://example.invalid'}";
	fs::write(&path, original)?;
	session(
		dir.path(),
		"tui",
		&[("Обновление", "\x1b[Fkk\r"), ("HTTPS", "\rq")],
	)
	.await?;
	let output = cli("update")
		.arg("--check")
		.arg("-c")
		.arg(&path)
		.output()
		.await?;
	assert!(!output.status.success());
	assert!(String::from_utf8_lossy(&output.stderr).contains("HTTPS"));
	assert_eq!(fs::read_to_string(path)?, original);
	Ok(())
}

#[tokio::test]
async fn local_menus_use_active_process_and_leave_disk_unchanged() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let root = dir.path();
	let ([addr], _held) = common::reserve()?;
	let original = format!("metrics: {{listen: '{addr}'}}");
	fs::write(root.join("config.yaml"), &original)?;
	let mut server = common::start(
		cli("run").current_dir(root).args(["-c", "config.yaml"]),
		&[addr],
	)
	.await?;
	session(
		root,
		"tui",
		&[
			("Обзор и статистика", "\x1b[Fk\r"),
			("Статистика входов", "\r"),
			("каждые", "qjjjjj\r"),
			("GeoIP", "\rjjj\ry"),
			("очищен", "\rqj\ry"),
			("REALITY_SHORT_ID", "\rq"),
		],
	)
	.await?;
	session(
		root,
		"setup",
		&[
			("QR-коды", "\x1b[Fkk\ry"),
			("результаты проверки", "\r\r"),
			("настройки?", "y"),
			("Результат применения", "\r"),
			("Оставить до перезапуска", "j\ry"),
			("восстановлена", "\rq"),
		],
	)
	.await?;
	assert_eq!(fs::read_to_string(root.join("config.yaml"))?, original);
	server.kill().await?;
	Ok(())
}

#[tokio::test]
async fn editor_changes_existing_bot_and_exports_only_one_upstream() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let root = dir.path();
	let file = root.join("config.yaml");
	let original="socks: {listen: '127.0.0.1:17890'}
upstreams:
 - {name: proxy, type: socks5, address: '127.0.0.1:17891'}
telegram: {token: '123:fixture', admins: [17], instanceName: local, transport: direct, doctorUrl: 'https://check.example.org/', rollbackTimeout: 45s}";
	fs::write(&file, original)?;
	session(
		root,
		"setup",
		&[
			("Редактировать", "jj\ry"),
			("Prometheus", "jj \r"),
			("Уведомления", "jjjj\rj\r"),
			("Таймер", "\x1b[F\r"),
			("Проверить и сохранить", "\r"),
			("YAML?", "y"),
			("сохранена", "\r"),
		],
	)
	.await?;
	let yaml = fs::read_to_string(&file)?;
	let doc: serde_json::Value = noyalib::from_str(&yaml)?;
	assert_eq!(doc["telegram"]["notifications"], true);
	assert_eq!(doc["telegram"]["token"], "123:fixture");
	assert_eq!(doc["telegram"]["rollbackTimeout"], "45s");
	assert!(doc["telegram"].get("via").is_none());
	let exits = retriever_core::profile::exports(&yaml)?;
	let clipboard = format!("\x1b]52;c;{}\x07", STANDARD.encode(&exits[0].link));
	session(
		root,
		"setup",
		&[
			("Шаблоны", "\x1b[Hjjjjjjjj\r"),
			("Редактор полей", "\r"),
			("SOCKS5", "qqj\r"),
			("17891", "\ry"),
			("секрет доступа", "c"),
			(&clipboard, "\rq"),
		],
	)
	.await?;
	assert_eq!(fs::read_to_string(&file)?, yaml);
	Ok(())
}

#[tokio::test]
async fn maintenance_updates_running_rules_and_cache_and_rejects_failed_doctor() -> Result<()> {
	use retriever_core::local::{Client, Reply, Request::*};
	let dir = tempfile::tempdir()?;
	let root = dir.path();
	let ([dns, sni, mirror, closed], _held) = common::reserve()?;
	let yaml = format!(
		"smartDns:
  publicIp: 192.0.2.123
  plain: {{listen: '{dns}'}}
  sni: {{listen: '{sni}'}}
  rules:
    proxy: {{files: [names.txt]}}
mirror:
  listen: '{mirror}'
  publicUrl: http://{mirror}
  auth: {{password: fixture}}
cache: {{enabled: true, directory: ./cache, maxSize: 1MiB}}
upstreams: [{{type: direct}}]"
	);
	fs::write(root.join("names.txt"), "first.example.org\n")?;
	let path = root.join("config.yaml");
	fs::write(&path, &yaml)?;
	let mut server = common::start(
		cli("run").current_dir(root).args(["-c", "config.yaml"]),
		&[dns, sni, mirror],
	)
	.await?;
	let mut client = Client::connect(&path).await?;
	let text = client.call(Services).await?.text()?;
	assert!(text.contains("файл №1") && !text.contains("names.txt") && !text.contains("fixture"));
	fs::write(root.join("names.txt"), "second.example.org\n")?;
	assert!(client.call(Refresh).await?.text()?.contains("завершено"));
	assert!(client.call(ClearMirror).await?.text()?.contains("кеша · 0"));
	let broken =
		format!("socks: {{listen: '{dns}'}}\nupstreams: [{{type: socks5, address: '{closed}'}}]");
	let Reply::Checked {
		allowed, report, ..
	} = client.call(Check(broken)).await?
	else {
		panic!()
	};
	assert!(!allowed && report.contains("заблокированы"));
	assert!(client.call(Apply { timed: false }).await.is_err());
	assert!(!client.state().await?.temporary);
	assert!(tokio::net::TcpStream::connect(mirror).await.is_ok());
	session(
		root,
		"tui",
		&[
			("Обзор и статистика", "\x1b[Fk\r"),
			("Статистика входов", "jjjjjjj\ry"),
			("завершено", "\rjj\ry"),
			("кеша · 0", "\rqq"),
		],
	)
	.await?;
	server.kill().await?;
	Ok(())
}
