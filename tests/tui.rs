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
		.env("HOME", dir)
		.env("PATH", "/usr/bin:/bin")
		.env("TERM", "xterm-256color")
		.current_dir(dir)
		.args(["-c", "config.yaml"])
		.stdin(pty.slave.try_clone()?)
		.stdout(pty.slave.try_clone()?)
		.spawn()?;
	let mut buf = [0; 16384];
	let mut screen = Vec::new();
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
				if String::from_utf8_lossy(&screen).contains(wait) {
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
async fn setup_writes_one_named_key_and_masks_its_secret() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let path = dir.path().join("config.yaml");
	session(
		dir.path(),
		"setup",
		&[
			("Локальный", "\x1b[Fk\r"),
			(
				"https-lanes",
				"j\rproxy.example.com\rj\r\x15phone\r\x1b[F\r",
			),
			("Prometheus", "\rjjjj\r"),
			("••••••", "\r\x1b[H\r"),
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
			("https-proxy", "ydaemon.json\r"),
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
