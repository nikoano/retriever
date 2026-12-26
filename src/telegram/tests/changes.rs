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
	control: Control,
	stop: oneshot::Sender<bool>,
	task: JoinHandle<Result<()>>,
	addr: std::net::SocketAddr,
}
impl Running {
	async fn start() -> Result<Self> {
		let addr = TcpListener::bind("127.0.0.1:0").await?.local_addr()?;
		let doc = wizard::parse(&format!(
			"telegram: {{token: '123:SECRET', admins: [17,18], transport: direct}}\nsocks: {{listen: '{addr}'}}\nupstreams: [{{type: direct}}]\n"
		))?;
		let (control, server) = Supervisor::new(doc, None).await?;
		let (stop, rx) = oneshot::channel();
		let task = tokio::spawn(server.run(async { rx.await.unwrap_or(false) }));
		Ok(Self {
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
fn press(bot: &Bot, id: i64, cmd: &str) -> Value {
	callback(id, &format!("{}-{cmd}", bot.session))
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
	bot.update(&message(2, 18, "/status"), &mut dialogs).await?;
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
	let rev = Some(previous.started);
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
	let rev = Some(now.started);
	assert_eq!(
		control.submit(rev, trial(Duration::from_secs(60)))?.await?,
		Outcome::Applied
	);
	let next = control.trial().unwrap().id;
	let current = Some(control.current().unwrap().started);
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
	bot.update(&message(2, 18, "/status"), &mut dialogs).await?;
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
				service.control.current().map(|v| v.started),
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
