use super::*;
use crate::{
	net::doctor::Probe,
	runtime::{Command, Control, Outcome, Supervisor},
};
use hyper::StatusCode;
use std::sync::atomic::AtomicUsize;
use tokio::{
	net::{TcpListener, TcpStream},
	sync::{Notify, oneshot},
	task::JoinHandle,
};

struct Running {
	_rebind: tokio::sync::RwLockReadGuard<'static, ()>,
	control: Control,
	stop: oneshot::Sender<bool>,
	task: JoinHandle<Result<()>>,
	addr: std::net::SocketAddr,
}
impl Running {
	async fn start() -> Result<Self> {
		let rebind = PORT_REBIND.read().await;
		let (addr, _reserved) = crate::ssh::tests::reserve_tcp()?;
		let doc = wizard::parse(&format!(
			"telegram: {{token: '123:SECRET', admins: [17,18], transport: direct}}\nsocks: {{listen: '{addr}'}}\nupstreams: [{{type: direct}}]\n"
		))?;
		let (control, server) = Supervisor::new(doc, None).await?;
		let (stop, rx) = oneshot::channel();
		let task = tokio::spawn(server.run(async { rx.await.unwrap_or(false) }));
		Ok(Self {
			_rebind: rebind,
			control,
			stop,
			task,
			addr,
		})
	}
	fn doc(&self, exits: &str) -> String {
		format!("http: {{listen: '{}'}}\nupstreams: {exits}\n", self.addr)
	}
	async fn finish(self) -> Result<()> {
		self.stop.send(false).unwrap();
		self.task.await?
	}
}

#[derive(Default)]
struct Controlled {
	go: Notify,
	count: AtomicUsize,
}
#[async_trait::async_trait]
impl preflight::Doctor for Controlled {
	async fn run(&self, net: &Network, url: &url::Url) -> Result<Vec<Probe>> {
		assert_eq!(url.as_str(), crate::net::doctor::DEFAULT_URL);
		self.count.fetch_add(1, Ordering::Relaxed);
		self.go.notified().await;
		Ok(net
			.upstream_stats()
			.enumerate()
			.map(|(i, (kind, _, _))| Probe {
				kind,
				response: match i {
					0 => Err(anyhow::anyhow!("SECRET credentials in provider error")),
					1 => Ok(StatusCode::UNAUTHORIZED),
					_ => Ok(StatusCode::SERVICE_UNAVAILABLE),
				},
			})
			.collect())
	}
}

fn button(mock: &Mock, index: usize) -> String {
	let calls = mock.0.lock().unwrap();
	let key = calls.last().unwrap().1["reply_markup"]["inline_keyboard"][index][0]["callback_data"]
		.as_str()
		.unwrap();
	assert!(key.len() <= 64);
	key.to_owned()
}

#[tokio::test]
async fn wizard_takes_commands_literally_and_cancels_only_by_button() -> Result<()> {
	let service = Running::start().await?;
	let (mut bot, mock) = setup()?;
	bot.control = Some(service.control.clone());
	let bot = Arc::new(bot);
	let mut dialogs = HashMap::new();
	let click = |label: &str| callback(17, &instance_button(&mock, label));
	bot.update(&message(1, 17, "/start"), &mut dialogs).await?;
	bot.update(&click("Настройки"), &mut dialogs).await?;
	bot.update(&click("Импорт YAML"), &mut dialogs).await?;
	bot.update(&message(2, 17, FIXTURE), &mut dialogs).await?;
	for field in ["upstreams", "Элемент 1", "auth", "password"] {
		bot.update(&click(field), &mut dialogs).await?;
	}
	let values = [
		"/qr",
		"/start",
		"/menu",
		"/cancel",
		"/instances",
		"  /config  ",
	];
	for (i, value) in values.into_iter().enumerate() {
		bot.update(&click("Ввести значение"), &mut dialogs).await?;
		bot.update(&message(3 + i as i64, 17, value), &mut dialogs)
			.await?;
		let draft = dialogs[&17].wizard.as_ref().unwrap();
		assert!(!draft.waiting());
		assert_eq!(
			draft.value()["upstreams"][0]["auth"]["password"].as_str(),
			Some(value)
		);
		assert!(!last_text(&mock).contains(value));
	}
	let previous = dialogs[&17].wizard.as_ref().unwrap().value().clone();
	bot.update(&click("Ввести значение"), &mut dialogs).await?;
	bot.update(&click("Отмена"), &mut dialogs).await?;
	assert!(!dialogs[&17].editing);
	bot.update(&click("Назад"), &mut dialogs).await?;
	assert!(last_text(&mock).contains("› auth") && !last_text(&mock).contains("› password"));
	bot.update(&click("Главное меню"), &mut dialogs).await?;
	bot.update(&click("Настройки"), &mut dialogs).await?;
	bot.update(&click("Импорт YAML"), &mut dialogs).await?;
	bot.update(&message(9, 17, "/menu"), &mut dialogs).await?;
	assert!(dialogs[&17].importing);
	bot.update(&click("Отмена"), &mut dialogs).await?;
	assert!(!dialogs[&17].importing);
	assert_eq!(dialogs[&17].wizard.as_ref().unwrap().value(), &previous);
	{
		let calls = mock.0.lock().unwrap();
		assert_eq!(calls[0].0, "sendMessage");
		assert!(calls[1..].iter().all(|(method, data)| match *method {
			"answerCallbackQuery" => true,
			"editMessageText" => data["message_id"] == MENU_ID && data["chat_id"] == 17,
			_ => false,
		}));
	}
	service.finish().await
}

#[tokio::test]
async fn exported_draft_warns_about_missing_files_in_agent_profiles() -> Result<()> {
	let service = Running::start().await?;
	let (mut bot, mock) = setup()?;
	bot.control = Some(service.control.clone());
	let bot = Arc::new(bot);
	let mut dialogs = HashMap::new();
	let dir = tempfile::tempdir()?;
	let missing = dir.path().join("missing.pem");
	let doc = format!(
		r#"
upstreams: [{{type: direct}}]
management:
  agent:
    url: 'https://hub.example.org'
    token: 'test-fixture-client-token'
    role: admin
    profiles:
      backup:
        upstreams: [{{type: https, address: '127.0.0.1:443', caFile: '{}'}}]
        socks: {{listen: '127.0.0.1:1080'}}
"#,
		missing.display()
	);
	bot.update(&press(&bot, 17, "draft-import"), &mut dialogs)
		.await?;
	bot.update(&message(1, 17, &doc), &mut dialogs).await?;
	bot.update(&press(&bot, 17, "draft-download"), &mut dialogs)
		.await?;
	let key = last_button(&mock);
	bot.update(&callback(17, &key), &mut dialogs).await?;
	service.finish().await?;
	let calls = mock.0.lock().unwrap();
	let (_, data) = calls.iter().find(|(m, _)| *m == "sendDocument").unwrap();
	let caption = data["caption"].as_str().unwrap();
	assert!(caption.contains("Для отдельного запуска нужна правка"));
	assert!(!caption.contains("missing.pem"));
	Ok(())
}

#[test]
fn meeting_preflight_only_shows_typed_errors() {
	let error = anyhow::Error::new(crate::meeting::Error::TemporarilyUnavailable)
		.context("https://vk.com/call/join/SECRET");
	assert_eq!(
		editor::invalid(Some(&error)).text,
		"Сервис встреч временно недоступен. Повторите позже."
	);
	let text = anyhow::anyhow!("meeting provider unavailable: SECRET");
	assert!(preflight::meeting_error(&text).is_none());
	assert!(!editor::invalid(Some(&text)).text.contains("SECRET"));
}

#[tokio::test]
async fn meeting_drafts_report_unavailable_adapter_before_network_checks() -> Result<()> {
	let service = Running::start().await?;
	let (mut bot, mock) = setup()?;
	let probe = Arc::new(Controlled::default());
	bot.probe = probe.clone();
	bot.control = Some(service.control.clone());
	let bot = Arc::new(bot);
	let mut dialogs = HashMap::new();
	let fixture = crate::turn::tests::Fixture::new("udp", "127.0.0.1:51820".parse()?).await?;
	let relay = json!({
		"provider":"vk", "meetingLink":"https://vk.com/call/join/SECRET",
		"peer":fixture.relay["peer"], "privateKeyContent":fixture.relay["privateKeyContent"],
		"publicKey":fixture.relay["publicKey"]
	});
	let doc = json!({"listeners":[{"type":"turnUdp","name":"call","listen":"127.0.0.1:19090","turnRelay":relay}]});
	bot.update(&press(&bot, 17, "draft-import"), &mut dialogs)
		.await?;
	bot.update(&message(1, 17, &doc.to_string()), &mut dialogs)
		.await?;
	bot.update(&press(&bot, 17, "draft-check"), &mut dialogs)
		.await?;
	assert!(last_text(&mock).contains("нет адаптера"));
	for command in ["draft-doctor", "draft-apply"] {
		bot.update(&press(&bot, 17, command), &mut dialogs).await?;
		wait_message(&mock, "нет адаптера").await?;
	}
	assert_eq!(probe.count.load(Ordering::Relaxed), 0);
	assert!(!service.control.current().unwrap().temporary);
	{
		let calls = mock.0.lock().unwrap();
		let key = relay["privateKeyContent"].as_str().unwrap();
		assert!(
			calls
				.iter()
				.any(|(_, data)| data.to_string().contains("площадке встречи"))
		);
		for (_, data) in calls.iter() {
			let text = data.to_string();
			assert!(!text.contains("SECRET") && !text.contains(key) && !text.contains("-ok-"));
		}
	}
	fixture.stop().await?;
	service.finish().await
}

#[tokio::test]
async fn turn_udp_without_via_needs_a_working_receiver_before_approval() -> Result<()> {
	let service = Running::start().await?;
	let target = tokio::net::UdpSocket::bind("127.0.0.1:0").await?;
	for (protocol, mixed) in [("udp", false), ("tcp", false), ("tcp", true)] {
		let fixture = crate::turn::tests::Fixture::new(protocol, target.local_addr()?).await?;
		let mut doc = json!({"listeners":[{"type":"turnUdp","name":"relay","listen":"127.0.0.1:19090","turnRelay":fixture.relay}]});
		if mixed {
			doc["http"] = json!({"listen":service.addr});
			doc["upstreams"] = json!([{"type":"direct"}]);
		}
		let (mut bot, mock) = setup()?;
		bot.control = Some(service.control.clone());
		let bot = Arc::new(bot);
		let mut dialogs = HashMap::new();
		bot.update(&press(&bot, 17, "draft-import"), &mut dialogs)
			.await?;
		bot.update(&message(1, 17, &doc.to_string()), &mut dialogs)
			.await?;
		bot.update(&press(&bot, 17, "draft-apply"), &mut dialogs)
			.await?;
		if protocol == "udp" {
			wait_message(&mock, "Применить черновик?").await?;
			assert!(last_text(&mock).contains("turnUdp прошли проверку"));
			last_button(&mock);
		} else {
			wait_message(&mock, "Изменения заблокированы").await?;
			assert!(last_text(&mock).contains("turnUdp"));
			assert!(
				!mock
					.0
					.lock()
					.unwrap()
					.last()
					.unwrap()
					.1
					.to_string()
					.contains("-ok-")
			);
		}
		assert!(!service.control.current().unwrap().temporary);
		assert_eq!(
			target.try_recv(&mut [0]).unwrap_err().kind(),
			std::io::ErrorKind::WouldBlock
		);
		fixture.stop().await?;
	}
	service.finish().await
}

#[tokio::test]
async fn doctor_runs_before_each_apply_and_keeps_polling() -> Result<()> {
	let service = Running::start().await?;
	let (mut bot, mock) = setup()?;
	let probe = Arc::new(Controlled::default());
	bot.probe = probe.clone();
	bot.control = Some(service.control.clone());
	let bot = Arc::new(bot);
	let mut dialogs = HashMap::new();
	let doc =
		service.doc("[{type: direct}, {type: direct}, {type: socks5,address: '127.0.0.1:1'}]");
	bot.update(&press(&bot, 17, "draft-import"), &mut dialogs)
		.await?;
	bot.update(&message(1, 17, &doc), &mut dialogs).await?;
	bot.update(&press(&bot, 17, "draft-doctor"), &mut dialogs)
		.await?;
	probe.go.notify_one();
	wait_message(&mock, "Часть выходов").await?;
	assert_eq!(probe.count.load(Ordering::Relaxed), 1);
	assert!(last_text(&mock).contains("1 из 3"));
	assert!(!service.control.current().unwrap().temporary);
	bot.update(&press(&bot, 17, "draft-apply"), &mut dialogs)
		.await?;
	bot.update(&message(2, 18, "/menu"), &mut dialogs).await?;
	assert!(last_text(&mock).contains("Подключений"));
	// Второй администратор не может подтвердить чужое применение.
	probe.go.notify_one();
	wait_message(&mock, "Применить черновик?").await?;
	let timed = button(&mock, 1);
	assert_eq!(probe.count.load(Ordering::Relaxed), 2);
	bot.update(&callback(18, &timed), &mut dialogs).await?;
	assert!(last_text(&mock).contains("истёк"));
	assert!(!service.control.current().unwrap().temporary);
	bot.update(&callback(17, &timed), &mut dialogs).await?;
	wait_message(&mock, "Службы запущены").await?;
	assert!(last_text(&mock).contains("Автооткат"));
	let keep = button(&mock, 0);
	assert!(service.control.trial().is_some());
	bot.update(&callback(17, &keep), &mut dialogs).await?;
	wait_message(&mock, "Таймер отменён").await?;
	assert!(service.control.trial().is_none() && service.control.current().unwrap().temporary);
	bot.update(&callback(17, &timed), &mut dialogs).await?;
	assert!(last_text(&mock).contains("истёк"));
	assert!(
		mock.0
			.lock()
			.unwrap()
			.iter()
			.all(|(_, data)| !data.to_string().contains("SECRET"))
	);
	service.finish().await
}

#[tokio::test]
async fn failed_doctor_and_changed_draft_never_stop_the_active_listener() -> Result<()> {
	let service = Running::start().await?;
	let (mut bot, mock) = setup()?;
	let probe = Arc::new(Controlled::default());
	bot.probe = probe.clone();
	bot.control = Some(service.control.clone());
	let bot = Arc::new(bot);
	let mut dialogs = HashMap::new();
	let doc = service.doc("[{type: direct}]");
	let original = service.control.current().unwrap();
	bot.update(&press(&bot, 17, "draft-import"), &mut dialogs)
		.await?;
	bot.update(&message(1, 17, &doc), &mut dialogs).await?;
	bot.update(&press(&bot, 17, "draft-apply"), &mut dialogs)
		.await?;
	probe.go.notify_one();
	wait_message(&mock, "Изменения заблокированы").await?;
	assert!(
		!mock
			.0
			.lock()
			.unwrap()
			.last()
			.unwrap()
			.1
			.to_string()
			.contains("-ok-")
	);
	bot.update(&press(&bot, 17, "draft-import"), &mut dialogs)
		.await?;
	bot.update(
		&message(2, 17, &service.doc("[]").replace("http:", "metrics:")),
		&mut dialogs,
	)
	.await?;
	bot.update(&press(&bot, 17, "draft-apply"), &mut dialogs)
		.await?;
	probe.go.notify_one();
	wait_message(&mock, "Выходов нет").await?;
	let old = last_button(&mock);
	bot.update(&press(&bot, 17, "draft-import"), &mut dialogs)
		.await?;
	bot.update(&message(3, 17, &doc), &mut dialogs).await?;
	bot.update(&callback(17, &old), &mut dialogs).await?;
	assert!(last_text(&mock).contains("истёк"));
	assert!(Arc::ptr_eq(&original, &service.control.current().unwrap()));
	let _stream = TcpStream::connect(service.addr).await?;
	service.finish().await
}

#[tokio::test]
async fn timer_reverts_to_previous_temporary_config_without_telegram() -> Result<()> {
	let service = Running::start().await?;
	let control = &service.control;
	let first = wizard::parse(&service.doc("[{type: direct}]"))?;
	assert_eq!(control.change(Some(first)).await?, Outcome::Applied);
	let previous = control.current().unwrap();
	let rev = Some(previous.generation);
	let doc = wizard::parse(&service.doc("[]").replace("http:", "metrics:"))?;
	let trial = |delay| Command::Apply {
		document: doc.clone(),
		trial: Some((17, delay)),
	};
	let mut events = control.notifications();
	let rx = control.submit(rev, trial(Duration::from_millis(150)))?;
	assert!(control.submit(rev, Command::Restore).is_err());
	assert_eq!(rx.await?, Outcome::Applied);
	let id = control.trial().unwrap().id;
	assert_eq!(
		control.submit(rev, Command::Restore)?.await?,
		Outcome::Stale
	);
	let (owner, status) = timeout(Duration::from_secs(8), events.recv()).await??;
	assert_eq!((owner, status), (17, Outcome::RolledBack));
	let now = control.current().unwrap();
	assert!(now.temporary && now.trial.is_none() && now.document == previous.document);
	let rev = Some(now.generation);
	assert_eq!(
		control.submit(rev, trial(Duration::from_secs(60)))?.await?,
		Outcome::Applied
	);
	let next = control.trial().unwrap().id;
	let current = Some(control.current().unwrap().generation);
	assert_ne!(id, next);
	assert_eq!(
		control.submit(current, Command::Keep(id))?.await?,
		Outcome::Stale
	);
	assert_eq!(
		control.submit(current, Command::Undo(next))?.await?,
		Outcome::RolledBack
	);
	assert!(control.current().unwrap().document == previous.document);
	service.finish().await
}

#[tokio::test]
async fn generation_is_confirmed_and_personal() -> Result<()> {
	let service = Running::start().await?;
	let (mut bot, mock) = setup()?;
	bot.control = Some(service.control.clone());
	let bot = Arc::new(bot);
	let mut dialogs = HashMap::new();
	bot.update(&press(&bot, 17, "config-keys"), &mut dialogs)
		.await?;
	let key = last_button(&mock);
	assert!(!last_text(&mock).contains("REALITY_PRIVATE_KEY="));
	for id in [18, 17, 17] {
		bot.update(&callback(id, &key), &mut dialogs).await?;
	}
	{
		let calls = mock.0.lock().unwrap();
		let responses = calls
			.iter()
			.filter(|(_, v)| {
				v["text"]
					.as_str()
					.is_some_and(|s| s.contains("REALITY_PRIVATE_KEY="))
			})
			.collect::<Vec<_>>();
		assert_eq!(responses.len(), 1);
		let data = &responses[0].1;
		assert!(data["chat_id"] == 17);
		for field in ["VLESS_UUID=", "REALITY_PUBLIC_KEY=", "REALITY_SHORT_ID="] {
			assert!(data["text"].as_str().unwrap().contains(field));
		}
	}
	assert!(!service.control.current().unwrap().temporary);
	service.finish().await
}

#[test]
fn rejects_bad_diagnostic_targets_and_ssh_options() {
	for bad in [
		"doctorUrl: http://site.test",
		"doctorUrl: https://user:pass@site.test/",
		"doctorUrl: https://site.test/?token=SECRET",
		"rollbackTimeout: 0s",
	] {
		let doc = wizard::parse(&FIXTURE.replace("instanceName: office", bad)).unwrap();
		assert!(config::parse(&doc).is_err());
	}
	for opts in [
		"pool: {minConnections: 2, maxConnections: 1}",
		"reverse: [{listen: '127.0.0.1:8999', target: 'bad'}]",
	] {
		let value=wizard::parse(&format!("socks: {{listen: '127.0.0.1:8099'}}\nupstreams:\n  - type: ssh\n    host: site.test\n    username: user\n    {opts}")).unwrap();
		assert!(config::parse(&value).is_err());
	}
}

#[tokio::test]
async fn switching_waits_for_cache_users_while_bot_stays_available() -> Result<()> {
	let service = Running::start().await?;
	let (mut bot, mock) = setup()?;
	bot.control = Some(service.control.clone());
	let bot = Arc::new(bot);
	let mut dialogs = HashMap::new();
	let doc = service.doc("[{type: direct}]");
	bot.update(&press(&bot, 17, "draft-import"), &mut dialogs)
		.await?;
	bot.update(&message(1, 17, &doc), &mut dialogs).await?;
	bot.update(&press(&bot, 17, "draft-apply"), &mut dialogs)
		.await?;
	wait_message(&mock, "Применить черновик?").await?;
	let approval = last_button(&mock);
	let guard = service.control.cache_guard()?;
	timeout(
		Duration::from_secs(2),
		bot.update(&callback(17, &approval), &mut dialogs),
	)
	.await??;
	bot.update(&message(2, 18, "/menu"), &mut dialogs).await?;
	assert!(last_text(&mock).contains("Подключений"));
	assert!(
		!service
			.control
			.current()
			.unwrap()
			.net
			.shutdown
			.stop
			.is_cancelled()
	);
	assert!(
		service
			.control
			.submit(
				service.control.current().map(|v| v.generation),
				Command::Restore
			)
			.is_err()
	);
	drop(guard);
	wait_message(&mock, "Службы запущены").await?;
	assert!(service.control.current().unwrap().temporary);
	service.finish().await
}

#[tokio::test]
async fn bind_failure_reports_only_the_address_and_rollback() -> Result<()> {
	let service = Running::start().await?;
	let occupied = TcpListener::bind("127.0.0.1:0").await?;
	let addr = occupied.local_addr()?;
	let dir = tempfile::tempdir()?;
	let tls =
		rcgen::generate_simple_self_signed(vec!["first.invalid".into(), "second.invalid".into()])?;
	let cert = dir.path().join("SECRET.crt");
	let key = dir.path().join("SECRET.key");
	std::fs::write(&cert, tls.cert.pem())?;
	std::fs::write(&key, tls.signing_key.serialize_pem())?;
	let mut yaml = String::from("upstreams: [{type: direct}]\nlisteners:\n");
	for name in ["first", "second"] {
		yaml.push_str(&format!(
			"  - name: {name}
    type: https
    listen: '{addr}'
    auth: {{username: admin, password: SECRET}}
    tls: {{mode: manual, domain: {name}.invalid, cert: '{}', key: '{}'}}
",
			cert.display(),
			key.display()
		));
	}
	let (mut bot, mock) = setup()?;
	bot.control = Some(service.control.clone());
	let bot = Arc::new(bot);
	let mut dialogs = HashMap::new();
	bot.update(&press(&bot, 17, "draft-import"), &mut dialogs)
		.await?;
	bot.update(&message(1, 17, &yaml), &mut dialogs).await?;
	bot.update(&press(&bot, 17, "draft-apply"), &mut dialogs)
		.await?;
	wait_message(&mock, "Применить черновик?").await?;
	bot.update(&callback(17, &last_button(&mock)), &mut dialogs)
		.await?;
	wait_message(&mock, "Предыдущие настройки восстановлены").await?;
	let text = last_text(&mock);
	assert!(text.contains(&format!("SNI {addr}")) && text.contains("уже занят"));
	assert!(!text.contains("SECRET") && !text.contains(&*dir.path().to_string_lossy()));
	assert!(!service.control.current().unwrap().temporary);
	TcpStream::connect(service.addr).await?;
	service.finish().await
}

#[tokio::test]
async fn real_doctor_uses_every_exit_and_redacts_errors() -> Result<()> {
	use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
	let a = TcpListener::bind("127.0.0.1:0").await?;
	let b = TcpListener::bind("127.0.0.1:0").await?;
	let service = Running::start().await?;
	let (mut bot, mock) = setup()?;
	bot.control = Some(service.control.clone());
	bot.probe = Arc::new(preflight::Https);
	bot.doctor_url = url::Url::parse("https://check.example.invalid/up")?;
	let bot = Arc::new(bot);
	let mut dialogs = HashMap::new();
	let doc=service.doc(&format!("[{{type: http, address: '{}',auth: {{username: a,password: SECRET}}}},{{type: http, address: '{}'}}]",a.local_addr()?,b.local_addr()?));
	bot.update(&press(&bot, 17, "draft-import"), &mut dialogs)
		.await?;
	bot.update(&message(1, 17, &doc), &mut dialogs).await?;
	bot.update(&press(&bot, 17, "draft-apply"), &mut dialogs)
		.await?;
	// Обе проверки должны начаться до получения ответа от первого прокси.
	let (left, right) = timeout(Duration::from_secs(5), async {
		tokio::try_join!(a.accept(), b.accept())
	})
	.await??;
	for socket in [left.0, right.0] {
		let mut stream = BufReader::new(socket);
		let mut line = String::new();
		stream.read_line(&mut line).await?;
		assert_eq!(line, "CONNECT check.example.invalid:443 HTTP/1.1\r\n");
		stream
			.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n")
			.await?;
	}
	wait_message(&mock, "Изменения заблокированы").await?;
	assert!(last_text(&mock).contains("0 из 2"));
	assert!(!service.control.current().unwrap().temporary);
	assert!(
		mock.0
			.lock()
			.unwrap()
			.iter()
			.all(|(_, data)| !data.to_string().contains("SECRET"))
	);
	service.finish().await
}

#[tokio::test]
async fn reconnect_buttons_belong_to_one_configuration() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let key = dir.path().join("key");
	crate::ssh::tests::keypair(&key)?;
	let public = std::fs::read_to_string(key.with_extension("pub"))?;
	let ssh = |name| {
		format!(
			"{{type: ssh, name: {name}, host: 127.0.0.1, username: test, privateKey: '{}', serverHostKey: '{}'}}",
			key.display(),
			public.trim()
		)
	};
	let service = Running::start().await?;
	let exits = |a, b| wizard::parse(&service.doc(&format!("[{}, {}]", ssh(a), ssh(b))));
	let (mut bot, mock) = setup()?;
	bot.control = Some(service.control.clone());
	let bot = Arc::new(bot);
	let mut dialogs = HashMap::new();
	assert_eq!(
		service.control.change(Some(exits("de", "fi")?)).await?,
		Outcome::Applied
	);
	bot.update(&press(&bot, 17, "upstreams"), &mut dialogs)
		.await?;
	let old = button(&mock, 0);
	bot.update(&callback(17, &old), &mut dialogs).await?;
	let confirm = button(&mock, 0);
	assert_eq!(
		service.control.change(Some(exits("fi", "de")?)).await?,
		Outcome::Applied
	);
	bot.update(&callback(17, &confirm), &mut dialogs).await?;
	assert!(last_text(&mock).contains("истёк"));
	bot.update(&callback(17, &old), &mut dialogs).await?;
	assert!(dialogs[&17].pending.is_none(), "{}", last_text(&mock));
	bot.update(&press(&bot, 17, "upstreams"), &mut dialogs)
		.await?;
	let current = button(&mock, 1);
	bot.update(&callback(17, &current), &mut dialogs).await?;
	assert!(last_text(&mock).contains("de"));
	let confirm = button(&mock, 0);
	bot.update(&callback(17, &confirm), &mut dialogs).await?;
	assert!(last_text(&mock).contains("запрошено"));
	service.finish().await
}

#[tokio::test]
async fn background_doctor_keeps_request_language_while_another_admin_uses_the_bot() -> Result<()> {
	let service = Running::start().await?;
	let (mut bot, mock) = setup()?;
	let probe = Arc::new(Controlled::default());
	bot.probe = probe.clone();
	bot.control = Some(service.control.clone());
	let bot = Arc::new(bot);
	let mut dialogs = HashMap::new();
	bot.update(&press(&bot, 17, "draft-base"), &mut dialogs)
		.await?;
	let mut check = press(&bot, 17, "draft-doctor");
	check["callback_query"]["from"]["language_code"] = json!("zh-Hans");
	bot.update(&check, &mut dialogs).await?;
	assert!(last_text(&mock).contains("Doctor 正在"));
	let mut other = message(1, 18, "/menu");
	other["message"]["from"]["language_code"] = json!("en");
	bot.update(&other, &mut dialogs).await?;
	assert!(last_text(&mock).contains("Connections"));
	probe.go.notify_one();
	wait_message(&mock, "没有可用出口").await?;
	assert!(instance_button(&mock, "设置").ends_with("-config"));
	assert!(mock.0.lock().unwrap().iter().any(|(_, data)| {
		data["chat_id"] == 17
			&& data["text"]
				.as_str()
				.is_some_and(|s| s.contains("连接、DNS 或 TLS 失败"))
	}));
	service.finish().await
}

#[test]
fn localized_meeting_failures_do_not_echo_the_invitation() {
	use crate::meeting::Error;
	for (reason, en, zh) in [
		(Error::ConfirmationRequired, "Confirm joining", "确认加入"),
		(Error::Denied, "denied access", "拒绝连接"),
		(Error::Ended, "meeting has ended", "会议已结束"),
		(Error::Expired, "access has expired", "已过期"),
		(
			Error::InvalidSession,
			"invalid session data",
			"无效的会话数据",
		),
	] {
		let error = anyhow::Error::new(reason).context("https://meeting.invalid/SECRET");
		for (language, expected) in [(Language::En, en), (Language::Zh, zh)] {
			let page = language.sync_scope(|| editor::invalid(Some(&error)));
			assert!(
				page.text.contains(expected) && !page.text.contains("SECRET"),
				"{}",
				page.text
			);
		}
	}
}

#[tokio::test]
async fn localized_trial_rejects_replacement_and_rolls_back_for_the_owner() -> Result<()> {
	let service = Running::start().await?;
	let (mut bot, mock) = setup()?;
	bot.control = Some(service.control.clone());
	let bot = Arc::new(bot);
	let mut dialogs = HashMap::new();
	let mut timer = Box::pin(bot.timer_notifications());
	assert!(futures_util::poll!(&mut timer).is_pending());
	let trial = |delay| -> Result<_> {
		let revision = service.control.current().map(|view| view.generation);
		service.control.submit(
			revision,
			Command::Apply {
				document: wizard::parse(&service.doc("[{type: direct}]"))?,
				trial: Some((17, delay)),
			},
		)
	};
	assert_eq!(trial(Duration::from_secs(60))?.await?, Outcome::Applied);
	let serial = service.control.trial().unwrap().id;
	for (key, expected) in [
		("draft-temp", "Draft"),
		("draft-check", "temporary configuration passed"),
		("draft-apply", "Finish the current trial"),
		("draft-clear", "Automatic rollback"),
	] {
		let mut event = press(&bot, 17, key);
		event["callback_query"]["from"]["language_code"] = json!("en");
		bot.update(&event, &mut dialogs).await?;
		assert!(last_text(&mock).contains(expected), "{}", last_text(&mock));
	}
	assert!(dialogs[&17].wizard.is_none());
	assert_eq!(service.control.trial().unwrap().id, serial);
	let mut undo = press(&bot, 17, &format!("config-undo-{serial}"));
	undo["callback_query"]["from"]["language_code"] = json!("zh-CN");
	bot.update(&undo, &mut dialogs).await?;
	assert!(last_text(&mock).contains("结束试运行"));
	let mut confirm = callback(17, &last_button(&mock));
	confirm["callback_query"]["from"]["language_code"] = json!("zh-CN");
	bot.update(&confirm, &mut dialogs).await?;
	wait_message(&mock, "已恢复上一个可用配置").await?;
	assert!(service.control.trial().is_none());
	assert_eq!(trial(Duration::from_millis(150))?.await?, Outcome::Applied);
	tokio::select! {
		_ = &mut timer => panic!("Канал уведомлений закрыт"),
		result = wait_message(&mock, "回滚倒计时已结束") => result?,
	}
	assert_eq!(mock.0.lock().unwrap().last().unwrap().1["chat_id"], 17);
	assert!(last_text(&mock).contains("已恢复上一个可用配置"));
	assert!(!service.control.current().unwrap().temporary);
	service.finish().await
}

#[tokio::test]
async fn blocked_listener_prevents_approval_even_when_another_route_passes() -> Result<()> {
	let probe = Controlled::default();
	let doc = wizard::parse(
		"upstreams: [{name: down, type: direct}, {name: up, type: direct}]
listeners:
 - {name: isolated, type: socks5, listen: '127.0.0.1:1080', via: [down]}
 - {name: ready, type: socks5, listen: '127.0.0.1:1081', via: [up]}",
	)?;
	let url = url::Url::parse(crate::net::doctor::DEFAULT_URL)?;
	for (lang, warning) in [
		(Language::En, "Changes are blocked"),
		(Language::Zh, "已阻止更改"),
	] {
		let net = crate::prepare(&mut config::parse(&doc)?)?;
		probe.go.notify_one();
		let (lines, status, allowed) = lang
			.scope(preflight::check(net, vec![], &probe, &url))
			.await?;
		assert!(!allowed && status.contains(warning), "{status}");
		assert!(lines.iter().any(|line| line.starts_with("isolated → ❌")));
		assert!(lines.iter().any(|line| line == "ready → up"));
		assert!(!lines.join(" ").contains("SECRET"));
	}
	Ok(())
}
