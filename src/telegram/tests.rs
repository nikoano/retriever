mod changes;
mod ports;
mod remote;
use super::*;
use crate::ssh::tests::PORT_REBIND;
use std::sync::{
	Mutex,
	atomic::{AtomicBool, Ordering},
};

const FIXTURE: &str = r#"
telegram:
  token: "123:bot_SECRET"
  admins: [17, '18']
  instanceName: office
  serverIp: 192.0.2.10
  transport: upstreams
mirror:
  listen: 127.0.0.1:8000
  publicUrl: https://mirror.example.org
  auth:
    password: secretOfMirror
upstreams:
  - type: http
    address: cache.example.org:8080
    auth:
      username: private_name
      password: another_secret
"#;

const MENU_ID: i64 = 1001;

#[derive(Clone, Default)]
struct Mock(
	Arc<Mutex<Vec<(&'static str, Value)>>>,
	Arc<AtomicBool>,
	Arc<Mutex<Option<Value>>>,
	Arc<Mutex<Option<usize>>>,
);

#[async_trait::async_trait]
impl Rpc for Mock {
	async fn download(&self, id: &str) -> Result<Zeroizing<String>> {
		self.call("getFile", json!(id)).await?;
		Ok(Zeroizing::new(FIXTURE.to_owned()))
	}
	async fn upload(
		&self,
		chat: i64,
		name: &str,
		caption: &str,
		content: &[u8],
		link: Option<&str>,
	) -> Result<()> {
		let content = match std::str::from_utf8(content) {
			Ok(text) => json!(text),
			Err(_) => json!(content),
		};
		self.call(
			"sendDocument",
			json!({"chat_id":chat,"name":name,"caption":caption,"content":content,"link":link}),
		)
		.await?;
		Ok(())
	}
	async fn call(&self, method: &'static str, data: Value) -> Result<Value> {
		ensure!(!self.1.load(Ordering::Relaxed), "mock network unavailable");
		let mut calls = self.0.lock().unwrap();
		ensure!(
			*self.3.lock().unwrap() != Some(calls.len()),
			"mock delivery failed"
		);
		let result = match method {
			"getUpdates" => json!([]),
			"sendMessage" => json!({"message_id": MENU_ID + calls.len() as i64}),
			"editMessageText" => self
				.2
				.lock()
				.unwrap()
				.take()
				.unwrap_or_else(|| json!({"message_id": data["message_id"]})),
			_ => json!(true),
		};
		calls.push((method, data));
		Ok(result)
	}
}

struct Success;
#[async_trait::async_trait]
impl preflight::Doctor for Success {
	async fn run(&self, net: &Network, _: &url::Url) -> Result<Vec<crate::net::doctor::Probe>> {
		Ok(net
			.upstream_stats()
			.map(|(kind, _, _)| crate::net::doctor::Probe {
				kind,
				response: Ok(hyper::StatusCode::UNAUTHORIZED),
			})
			.collect())
	}
}

fn setup() -> Result<(Bot, Mock)> {
	let cfg: config::Config = noyalib::from_str(FIXTURE)?;
	let mock = Mock::default();
	let info = Info::new(&cfg)?;
	let bot = Bot {
		probe: Arc::new(Success),
		doctor_url: cfg.telegram.as_ref().unwrap().doctor_url()?,
		rollback_timeout: Duration::from_secs(300),
		refreshing: Arc::default(),
		control: None,
		api: Arc::new(mock.clone()),
		admins: vec![17, 18],
		languages: Arc::default(),
		info,
		// Только тестовая сеть без внешних выходов.
		net: Network::new(Vec::new(), true, true, false, &cfg.dns)?,
		cache: None,
		rules: None,
		started: Instant::now(),
		generation: None,
		session: nonce()?,
	};
	Ok((bot, mock))
}

#[tokio::test]
async fn stats_distinguish_received_and_sent_datagrams() -> Result<()> {
	let (bot, _) = setup()?;
	bot.net.metrics.udp(true, 100);
	bot.net.metrics.udp(true, 24);
	bot.net.metrics.udp(false, 77);
	let page = bot.stats().await;
	assert!(page.text.contains("Датаграммы ↓ 2 (124.0 Б)  ↑ 1 (77.0 Б)"));
	Ok(())
}

fn message(update_id: i64, id: i64, text: &str) -> Value {
	json!({"update_id":update_id,"message":{"message_id":update_id,"from":{"id":id,"is_bot":false},"chat":{"type":"private","id":id},"text":text}})
}
fn callback(id: i64, key: &str) -> Value {
	json!({"callback_query":{"id":"query","data":key,"from":{"id":id,"is_bot":false},"message":{"message_id":MENU_ID,"from":{"id":123,"is_bot":true},"chat":{"type":"private","id":id}}}})
}

fn press(bot: &Bot, id: i64, cmd: &str) -> Value {
	callback(id, &format!("{}-{cmd}", bot.session))
}

#[test]
fn validate_admins_token_and_transport() -> Result<()> {
	let mut settings: config::Config = noyalib::from_str(FIXTURE)?;
	assert_eq!(settings.telegram.as_ref().unwrap().admins, vec![17, 18]);
	assert!(Info::new(&settings)?.direct.is_none());
	settings.upstreams.clear();
	assert!(Info::new(&settings).is_err());
	settings.telegram.as_mut().unwrap().transport = Transport::Direct;
	assert!(Info::new(&settings)?.direct.is_some());
	let mut cfg = settings.telegram.take().unwrap();
	for invalid in ["", "1234", "1:", "1:/path", "1:secret\n", "prefix:token"] {
		cfg.token = invalid.into();
		assert!(cfg.validate().is_err());
	}
	cfg.token = "1:fixture".into();
	for admins in [vec![], vec![-1], vec![17, 0]] {
		cfg.admins = admins;
		assert!(cfg.validate().is_err());
	}
	Ok(())
}

#[tokio::test]
async fn private_chat_and_fresh_buttons_only() -> Result<()> {
	let (bot, mock) = setup()?;
	let bot = Arc::new(bot);
	let mut dialogs = HashMap::new();
	let mut bad = message(4, 17, "/menu");
	bad["message"]["chat"]["id"] = json!(18);
	let mut group = message(5, 17, "/start");
	group["message"]["chat"]["type"] = json!("group");
	let mut robot = message(6, 17, "/menu");
	robot["message"]["from"]["is_bot"] = json!(true);
	let current = format!("{}-clear-dns", bot.session);
	for item in [
		message(3, 19, "/start"),
		bad,
		group,
		robot,
		callback(17, "old-session-menu"),
		callback(55, &current),
	] {
		bot.update(&item, &mut dialogs).await?;
	}
	assert!(mock.0.lock().unwrap().is_empty());
	assert!(dialogs.is_empty());
	bot.update(&message(7, 17, "/menu"), &mut dialogs).await?;
	bot.update(&callback(17, &current), &mut dialogs).await?;
	let calls = mock.0.lock().unwrap();
	assert_eq!(calls.len(), 3);
	assert_eq!(calls[0].0, "sendMessage");
	assert_eq!(calls[1].0, "answerCallbackQuery");
	assert_eq!(calls[2].0, "editMessageText");
	assert_eq!(calls[2].1["message_id"], MENU_ID);
	assert_eq!(calls[2].1["chat_id"], 17);
	assert!(
		calls[2].1["text"]
			.as_str()
			.unwrap()
			.contains("Кеш DNS очищен")
	);
	let menu = &calls[0].1;
	assert_eq!(menu["chat_id"], 17);
	assert!(
		menu["reply_markup"]["inline_keyboard"][0][0]["callback_data"]
			.as_str()
			.unwrap()
			.starts_with(&bot.session)
	);
	assert_eq!(menu["link_preview_options"]["is_disabled"], true);
	Ok(())
}

#[tokio::test]
async fn offset_discards_old_and_duplicate_commands() -> Result<()> {
	let (bot, mock) = setup()?;
	let bot = Arc::new(bot);
	let mut dialogs = HashMap::new();
	let mut offset = -1;
	bot.updates(offset).await?;
	bot.deliver(&[message(20, 17, "/menu")], &mut offset, &mut dialogs)
		.await;
	assert_eq!(offset, 21);
	bot.updates(offset).await?;
	let update = message(21, 17, "/start");
	bot.deliver(&[update.clone(), update], &mut offset, &mut dialogs)
		.await;
	assert_eq!(offset, 22);
	let calls = mock.0.lock().unwrap();
	assert_eq!(calls.len(), 3);
	assert_eq!(calls[0].1["offset"], -1);
	assert_eq!(calls[1].1["offset"], 21);
	assert!(calls[1].1["timeout"].as_u64().unwrap() > 0);
	assert_eq!(calls[2].0, "sendMessage");
	Ok(())
}

#[tokio::test]
async fn cache_purge_confirmation_is_personal_and_single_use() -> Result<()> {
	let (mut bot, mock) = setup()?;
	let home = tempfile::tempdir()?;
	let cache_config =
		serde_json::from_value(json!({"enabled":true,"maxSize":"1MiB","directory":home.path()}))?;
	let cache = Cache::open(cache_config)?;
	let add = || async {
		let key = crate::cache::key("test", "test");
		let res = hyper::Response::builder()
			.header("Content-Length", 1)
			.body(axum::body::Body::from("a"))?;
		axum::body::to_bytes(cache.wrap(key, res, None, None).into_body(), 32).await?;
		Ok::<_, anyhow::Error>(())
	};
	add().await?;
	bot.cache = Some(Arc::downgrade(&cache));
	let bot = Arc::new(bot);
	let mut dialogs = HashMap::new();
	for label in ["Назад", "Отмена", "Главное меню"] {
		bot.update(&press(&bot, 17, "purge"), &mut dialogs).await?;
		let stale = last_button(&mock);
		let leave = instance_button(&mock, label);
		bot.update(&callback(17, &leave), &mut dialogs).await?;
		assert!(dialogs[&17].pending.is_none());
		if label != "Главное меню" {
			assert!(last_text(&mock).contains("Кеш ·"));
		}
		bot.update(&callback(17, &stale), &mut dialogs).await?;
		assert!(last_text(&mock).contains("истёк"));
		assert_eq!(cache.stats().0, 1);
	}
	bot.update(&press(&bot, 17, "purge"), &mut dialogs).await?;
	let key = last_button(&mock);
	bot.update(&callback(18, &key), &mut dialogs).await?;
	assert_eq!(cache.stats().0, 1);
	bot.update(&callback(17, &key), &mut dialogs).await?;
	assert_eq!(cache.stats().0, 0);
	add().await?;
	bot.update(&callback(17, &key), &mut dialogs).await?;
	assert_eq!(cache.stats().0, 1);
	Ok(())
}

#[test]
fn unsafe_urls_and_expired_confirmations() {
	for bad in [
		"127.0.0.1",
		"http://127.0.0.1",
		"localhost",
		"https://user:test@site.invalid",
		"https://example.org:2222/",
		"file:///tmp/test",
		"abc.example\n.test",
	] {
		assert!(report::domain(bad).is_none(), "{bad}");
	}
	assert_eq!(
		report::domain("https://SITE.example/token/secret?p=name#abc").as_deref(),
		Some("site.example")
	);
	let mut dialog = Dialog::default();
	let cmd = dialog.confirm(Action::Purge).unwrap();
	dialog.pending.as_mut().unwrap().at -= Duration::from_secs(100);
	assert_eq!(dialog.take(&cmd.rows[0][0].1), None);
}

#[tokio::test]
async fn route_explanation_and_diagnostics_do_not_leak_secrets() -> Result<()> {
	let (mut bot, mock) = setup()?;
	let cfg = noyalib::from_str("proxy: {domains: [example.org]}")?;
	bot.rules = Some(Rules::load(cfg, bot.net.clone()).await?);
	let bot = Arc::new(bot);
	let mut dialogs = HashMap::new();
	for key in [
		"config",
		"stats",
		"tls",
		"smartdns",
		"mirror",
		"upstreams",
		"dns",
	] {
		bot.update(&press(&bot, 17, key), &mut dialogs).await?;
	}
	let url = "https://example.org/path_secret?token=hidden_value";
	bot.update(&message(3, 17, url), &mut dialogs).await?;
	let calls = mock.0.lock().unwrap();
	assert_eq!(calls.len(), 15);
	for pair in calls[..14].as_chunks::<2>().0 {
		assert_eq!(pair[0].0, "answerCallbackQuery");
		assert_eq!(pair[1].0, "editMessageText");
		assert_eq!(pair[1].1["message_id"], MENU_ID);
	}
	let log = serde_json::to_string(&*calls)?;
	for secret in [
		"bot_SECRET",
		"hidden_value",
		"path_secret",
		"secretOfMirror",
		"another_secret",
		"private_name",
	] {
		assert!(!log.contains(secret));
	}
	let why = calls.last().unwrap().1["text"].as_str().unwrap();
	assert!(
		why.contains("office")
			&& why.contains("192.0.2.10")
			&& why.contains("example.org")
			&& why.contains("proxy"),
		"{why}"
	);
	Ok(())
}

#[tokio::test]
async fn notifications_only_on_change() -> Result<()> {
	let (mut bot, mock) = setup()?;
	let mut previous = HashMap::new();
	bot.net = Network::new(
		vec![Upstream::Direct],
		true,
		true,
		false,
		&Default::default(),
	)?;
	bot.notify_changes(&mut previous).await;
	assert!(mock.0.lock().unwrap().is_empty());
	let (_, exit, _) = bot.net.upstream_stats().next().unwrap();
	exit.record(false);
	bot.notify_changes(&mut previous).await;
	bot.notify_changes(&mut previous).await;
	assert_eq!(mock.0.lock().unwrap().len(), 2);
	exit.record(true);
	bot.notify_changes(&mut previous).await;
	bot.notify_changes(&mut previous).await;
	let calls = mock.0.lock().unwrap();
	assert_eq!(calls.len(), 4);
	assert!(calls.iter().all(|(m, _)| *m == "sendMessage"));
	Ok(())
}

#[tokio::test]
async fn long_alerts_retry_only_the_undelivered_batch() -> Result<()> {
	let (mut bot, mock) = setup()?;
	bot.admins = vec![17];
	let names: Vec<_> = (0..36).map(|i| format!("exit-{i:059}")).collect();
	let exits: Vec<_> = names
		.iter()
		.map(|name| format!("  - {{type: direct, name: {name}}}"))
		.collect();
	let mut cfg = config::parse(&crate::engine::document(&format!(
		"socks: {{listen: '127.0.0.1:1080', via: [{}]}}\nupstreams:\n{}",
		names.join(", "),
		exits.join("\n")
	))?)?;
	bot.net = Network::configured(&mut cfg, false)?;
	for (_, exit, _) in bot.net.upstream_stats() {
		exit.record(false);
	}
	let mut previous = HashMap::new();
	*mock.3.lock().unwrap() = Some(1);
	bot.notify_changes(&mut previous).await;
	assert_eq!(mock.0.lock().unwrap().len(), 1);
	*mock.3.lock().unwrap() = None;
	bot.notify_changes(&mut previous).await;
	assert_eq!(mock.0.lock().unwrap().len(), 3);
	bot.notify_changes(&mut previous).await;
	let calls = mock.0.lock().unwrap();
	assert_eq!(calls.len(), 3);
	let mut messages = String::new();
	for (method, data) in calls.iter() {
		assert_eq!(*method, "sendMessage");
		assert!(data.get("message_id").is_none());
		let text = data["text"].as_str().unwrap();
		assert!(text.chars().count() <= MESSAGE_CHARS);
		assert!(text.ends_with("завершилась ошибкой"));
		messages.push_str(text);
	}
	for name in names {
		assert_eq!(messages.matches(&name).count(), 1);
	}
	Ok(())
}

#[tokio::test]
async fn oversized_alert_resumes_at_a_character_boundary_without_blocking_others() -> Result<()> {
	let (mut bot, mock) = setup()?;
	bot.admins = vec![17];
	let dir = tempfile::tempdir()?;
	let domain = format!("{}.example.org", "я".repeat(4096));
	bot.info.certs.push((
		"first".into(),
		config::Tls::Auto {
			domain: domain.clone(),
			directory: dir.path().to_owned(),
			staging: false,
		},
	));
	bot.info.certs.push((
		"next".into(),
		config::Tls::Manual {
			domain: String::new(),
			cert: dir.path().join("missing.pem"),
			key: dir.path().join("missing.key"),
		},
	));
	let mut previous = HashMap::new();
	*mock.3.lock().unwrap() = Some(1);
	bot.notify_changes(&mut previous).await;
	assert_eq!(mock.0.lock().unwrap().len(), 1);
	*mock.3.lock().unwrap() = None;
	bot.notify_changes(&mut previous).await;
	let header = format!("{}\n\n", bot.header());
	let calls = mock.0.lock().unwrap();
	assert_eq!(calls.len(), 3);
	let text: String = calls
		.iter()
		.map(|(_, data)| {
			data["text"]
				.as_str()
				.unwrap()
				.strip_prefix(&header)
				.unwrap()
		})
		.collect();
	assert_eq!(
		text,
		format!(
			"⚠️ first · {domain} · ACME · сертификат недоступен\n⚠️ next · PEM · сертификат недоступен"
		)
	);
	Ok(())
}

#[tokio::test]
async fn manual_certificate_reports_date_and_hides_filenames() -> Result<()> {
	let _guard = PORT_REBIND.write().await;
	let (mut bot, _) = setup()?;
	let dir = tempfile::tempdir()?;
	let status = tokio::process::Command::new("openssl")
		.current_dir(dir.path())
		.args([
			"req",
			"-x509",
			"-newkey",
			"ec",
			"-pkeyopt",
			"ec_paramgen_curve:prime256v1",
			"-nodes",
			"-days",
			"1",
			"-subj",
			"/CN=test.example",
			"-keyout",
			"secret-key.pem",
			"-out",
			"sensitive-name.pem",
		])
		.output()
		.await?;
	ensure!(status.status.success(), "openssl request failed");
	bot.info.certs.push((
		"test".into(),
		config::Tls::Manual {
			domain: String::new(),
			key: dir.path().join("secret-key.pem"),
			cert: dir.path().join("sensitive-name.pem"),
		},
	));
	let (summary, warnings) = bot.certificates().await;
	assert!(summary.contains("UTC"));
	assert_eq!(warnings.len(), 1);
	assert!(warnings[0].text().contains("истекает"));
	assert!(!summary.contains("sensitive-name") && !summary.contains("secret-key"));
	Ok(())
}

#[tokio::test]
async fn outage_retains_last_alert_per_reason_without_replays() -> Result<()> {
	let (mut bot, mock) = setup()?;
	bot.net = Network::new(
		vec![Upstream::Direct],
		true,
		true,
		false,
		&Default::default(),
	)?;
	let (_, exit, _) = bot.net.upstream_stats().next().unwrap();
	let mut previous = HashMap::new();
	mock.1.store(true, Ordering::Relaxed);
	exit.record(false);
	bot.notify_changes(&mut previous).await;
	exit.record(true);
	bot.notify_changes(&mut previous).await;
	assert!(mock.0.lock().unwrap().is_empty());
	mock.1.store(false, Ordering::Relaxed);
	bot.notify_changes(&mut previous).await;
	bot.notify_changes(&mut previous).await;
	let calls = mock.0.lock().unwrap();
	assert_eq!(calls.len(), 2);
	assert!(
		calls[0].1["text"]
			.as_str()
			.unwrap()
			.contains("Снято предупреждение")
	);
	Ok(())
}

#[tokio::test]
async fn mixed_addresses_report_one_route_and_each_reason() -> Result<()> {
	let (mut bot, _) = setup()?;
	let cfg = noyalib::from_str("proxy: {cidrs: ['1.1.1.0/24']}")?;
	bot.rules = Some(Rules::load(cfg, bot.net.clone()).await?);
	bot.info.smart_address = Some("192.0.2.3".parse()?);
	bot.info.smart_domain = Some("resolver.example".to_owned());
	let ips = ["8.8.8.8".parse()?, "1.1.1.1".parse()?];
	let text = bot.explain("site.example", &ips, "TLS").text;
	for expected in [
		"Маршрут · proxy",
		"8.8.8.8\ndirect",
		"1.1.1.1\nproxy",
		"1.1.1.0/24",
		"192.0.2.3",
	] {
		assert!(text.contains(expected), "{expected} in {text}");
	}
	assert!(
		bot.explain("site.example", &ips[..1], "TLS")
			.text
			.contains("Маршрут · direct")
	);
	assert!(
		bot.explain("resolver.example", &ips, "TLS")
			.text
			.contains("Маршрут · direct")
	);
	Ok(())
}

#[tokio::test]
async fn sources_paginate_without_paths_and_refresh_leaves_poll_available() -> Result<()> {
	let (mut bot, mock) = setup()?;
	let root = tempfile::tempdir()?;
	let mut files = Vec::new();
	for i in 1..=8 {
		let path = root.path().join(format!("sensitive-path-{i}"));
		std::fs::write(&path, format!("test{i}.example.org\n"))?;
		files.push(path);
	}
	let cfg = serde_json::from_value(json!({"proxy":{"files":files}}))?;
	let rules = Rules::load(cfg, bot.net.clone()).await?;
	bot.rules = Some(rules.clone());
	let bot = Arc::new(bot);
	let mut dialogs = HashMap::new();
	bot.update(&press(&bot, 17, "sources"), &mut dialogs)
		.await?;
	let key = {
		let sent = mock.0.lock().unwrap();
		assert_eq!(sent[0].0, "answerCallbackQuery");
		assert_eq!(sent[1].0, "editMessageText");
		let answer = &sent[1].1;
		let first = answer["text"].as_str().unwrap();
		assert!(first.contains("1/2") && first.contains("файл №6"));
		assert!(!first.contains("файл №7") && !first.contains("sensitive-path"));
		answer["reply_markup"]["inline_keyboard"][0][0]["callback_data"]
			.as_str()
			.unwrap()
			.to_owned()
	};
	bot.update(&callback(17, &key), &mut dialogs).await?;
	let last = mock.0.lock().unwrap().last().unwrap().1["text"]
		.as_str()
		.unwrap()
		.to_owned();
	assert!(last.contains("2/2") && last.contains("файл №8"));
	assert!(!last.contains("sensitive-path"));
	let refresh = callback(17, &format!("{}-refresh", bot.session));
	let lock = bot.refreshing.lock().await;
	bot.update(&refresh, &mut dialogs).await?;
	assert!(
		mock.0.lock().unwrap().last().unwrap().1["text"]
			.as_str()
			.unwrap()
			.contains("уже выполняется")
	);
	drop(lock);
	std::fs::write(&files[0], "new.example.org\n")?;
	bot.update(&refresh, &mut dialogs).await?;
	bot.update(&message(2, 17, "/menu"), &mut dialogs).await?;
	let ready = timeout(Duration::from_secs(5), bot.refreshing.lock()).await?;
	drop(ready);
	assert_eq!(
		rules.domain("new.example.org"),
		Some(crate::smart_dns::rules::Route::Proxy)
	);
	assert_eq!(rules.domain("test1.example.org"), None);
	timeout(Duration::from_secs(5), async {
		loop {
			if mock.0.lock().unwrap().iter().any(|(m, r)| {
				*m == "sendMessage" && r["text"].as_str().unwrap().contains("Доменов 8")
			}) {
				break;
			}
			tokio::task::yield_now().await;
		}
	})
	.await?;
	Ok(())
}

async fn wait_message(mock: &Mock, expected: &str) -> Result<()> {
	timeout(Duration::from_secs(10), async {
		loop {
			if mock.0.lock().unwrap().last().is_some_and(|(method, data)| {
				*method == "sendMessage"
					&& data["text"].as_str().is_some_and(|s| s.contains(expected))
			}) {
				return;
			}
			sleep(Duration::from_millis(5)).await;
		}
	})
	.await
	.context("expected Telegram message")
}

fn last_button(mock: &Mock) -> String {
	let calls = mock.0.lock().unwrap();
	let key = calls.last().unwrap().1["reply_markup"]["inline_keyboard"][0][0]["callback_data"]
		.as_str()
		.unwrap();
	assert!(key.len() <= 64 && key.contains("-ok-"));
	key.to_owned()
}
fn last_text(mock: &Mock) -> String {
	mock.0.lock().unwrap().last().unwrap().1["text"]
		.as_str()
		.unwrap()
		.to_owned()
}

#[tokio::test]
async fn temporary_config_replaces_services_and_recovers_without_persisting() -> Result<()> {
	let _guard = PORT_REBIND.read().await;
	use crate::runtime::{Outcome, Supervisor};
	use tokio::io::{AsyncReadExt, AsyncWriteExt};
	use tokio::net::{TcpListener, TcpStream};
	let dir = tempfile::tempdir()?;
	let path = dir.path().join("startup.yaml");
	let (a, _primary) = crate::ssh::tests::reserve_tcp()?;
	let (b, _alternate) = crate::ssh::tests::reserve_tcp()?;
	let busy = TcpListener::bind("127.0.0.1:0").await?;
	let input = format!(
		"telegram: {{token: '123:SECRET', admins: [17,18]}}\nsocks: {{listen: '{a}'}}\nupstreams: [{{type: direct}}]\n"
	);
	std::fs::write(&path, &input)?;
	let original = config::document(Some(&path), &["telegram.instanceName=cli".into()], false)?;
	let address = crate::reverse_health::address(&config::parse(&original)?)?;
	let (control, server) = Supervisor::new(original.clone(), address.clone()).await?;
	let (tx, rx) = tokio::sync::oneshot::channel::<bool>();
	let worker = tokio::spawn(server.run(async { rx.await.unwrap_or(false) }));
	let (mut bot, mock) = setup()?;
	bot.control = Some(control.clone());
	let metrics = control.current().unwrap().net.metrics.clone();
	let before = bot.menu();
	*metrics.available_update.lock().unwrap() = Some("2.0.0".into());
	let after = bot.menu();
	assert!(after.text.contains("Доступна новая версия Retriever 2.0.0"));
	assert_eq!(before.rows, after.rows);
	let bot = Arc::new(bot);
	let mut dialogs = HashMap::new();
	let mut stream = TcpStream::connect(a).await?;
	stream.write_all(&[5, 1, 0]).await?;
	assert_eq!(stream.read_u16().await?, 0x0500);
	// Неудачная проверка оставляет исходную сессию открытой.
	assert!(matches!(
		control.change(Some(wizard::parse("http: {}")?)).await?,
		Outcome::Invalid(_)
	));
	assert!(!control.current().unwrap().net.shutdown.stop.is_cancelled());
	bot.update(&press(&bot, 18, "config-base"), &mut dialogs)
		.await?;
	let stale = last_button(&mock);
	let yaml = format!(
		"telegram: {{token: '4:OTHER', admins: [1]}}\nhttp: {{listen: '{b}'}}\nupstreams: [{{type: direct}}]"
	);
	bot.update(&press(&bot, 17, "draft-import"), &mut dialogs)
		.await?;
	bot.update(&message(1, 17, &yaml), &mut dialogs).await?;
	bot.update(&press(&bot, 17, "draft-check"), &mut dialogs)
		.await?;
	assert!(last_text(&mock).contains("прошла проверку"));
	bot.update(&press(&bot, 17, "draft-apply"), &mut dialogs)
		.await?;
	wait_message(&mock, "Применить черновик?").await?;
	let apply = last_button(&mock);
	assert!(!control.current().unwrap().temporary);
	bot.update(&callback(17, &apply), &mut dialogs).await?;
	wait_message(&mock, "Службы запущены").await?;
	assert!(last_text(&mock).starts_with("⚠️ Работает временная"));
	assert!(TcpStream::connect(a).await.is_err());
	TcpStream::connect(b).await?;
	crate::health(config::parse(&original)?).await?;
	let current = control.current().unwrap();
	assert!(current.temporary);
	assert_eq!(current.document["telegram"], original["telegram"]);
	bot.update(&press(&bot, 17, "config"), &mut dialogs).await?;
	assert!(last_text(&mock).contains(&b.to_string()));
	bot.update(&callback(18, &stale), &mut dialogs).await?;
	assert!(last_text(&mock).contains("истёк"));
	// Неудачный bind восстанавливает последнюю рабочую версию, даже временную.
	let conflict = wizard::parse(&yaml.replace(&b.to_string(), &busy.local_addr()?.to_string()))?;
	assert!(matches!(
		control.change(Some(conflict)).await?,
		Outcome::Restored(_)
	));
	assert!(control.current().unwrap().temporary);
	TcpStream::connect(b).await?;
	bot.update(&press(&bot, 17, "config-temp"), &mut dialogs)
		.await?;
	let export = last_button(&mock);
	bot.update(&callback(17, &export), &mut dialogs).await?;
	{
		let calls = mock.0.lock().unwrap();
		let docs: Vec<_> = calls.iter().filter(|(k, _)| *k == "sendDocument").collect();
		assert_eq!(docs.len(), 1);
		let doc = &docs[0].1;
		assert!(doc["caption"].as_str().unwrap().starts_with("⚠️"));
		assert_eq!(
			wizard::parse(doc["content"].as_str().unwrap())?,
			*current.document
		);
	}
	bot.update(&press(&bot, 17, "config-restore"), &mut dialogs)
		.await?;
	let restore = last_button(&mock);
	bot.update(&callback(17, &restore), &mut dialogs).await?;
	wait_message(&mock, "Службы запущены").await?;
	assert!(!last_text(&mock).contains("⚠️"));
	TcpStream::connect(a).await?;
	assert!(TcpStream::connect(b).await.is_err());
	assert!(matches!(
		control.change(Some(wizard::parse(&yaml)?)).await?,
		Outcome::Applied
	));
	tx.send(true).unwrap();
	worker.await??;
	assert_eq!(std::fs::read_to_string(&path)?, input);
	assert_eq!(std::fs::read_dir(dir.path())?.count(), 1);
	let (control, server) = Supervisor::new(original, address).await?;
	assert!(!control.current().unwrap().temporary);
	TcpStream::connect(a).await?;
	assert!(TcpStream::connect(b).await.is_err());
	server.run(std::future::ready(false)).await
}

#[tokio::test]
async fn exports_are_complete_confirmed_and_private() -> Result<()> {
	let _guard = PORT_REBIND.read().await;
	use crate::runtime::Supervisor;
	let (mut bot, mock) = setup()?;
	let (addr, _reserved) = crate::ssh::tests::reserve_tcp()?;
	let long = format!("SECRET\n{}\nend\n", "word\n".repeat(900));
	let mut base = wizard::parse(&FIXTURE.replace("127.0.0.1:8000", &addr.to_string()))?;
	base["mirror"]["auth"]["password"] = noyalib::Value::String(long.clone());
	let (control, server) = Supervisor::new(base.clone(), None).await?;
	bot.control = Some(control);
	let bot = Arc::new(bot);
	let mut dialogs = HashMap::new();
	bot.update(&press(&bot, 17, "config-base"), &mut dialogs)
		.await?;
	let key = last_button(&mock);
	bot.update(&callback(18, &key), &mut dialogs).await?;
	bot.update(&callback(19, &key), &mut dialogs).await?;
	let mut group = callback(17, &key);
	group["callback_query"]["message"]["chat"]["type"] = json!("group");
	bot.update(&group, &mut dialogs).await?;
	assert!(
		mock.0
			.lock()
			.unwrap()
			.iter()
			.all(|(m, _)| *m != "sendDocument")
	);
	bot.update(&callback(17, &key), &mut dialogs).await?;
	bot.update(&callback(17, &key), &mut dialogs).await?;
	let mut file = message(7, 17, "");
	let msg = file["message"].as_object_mut().unwrap();
	msg.remove("text");
	msg.insert(
		"document".into(),
		json!({"file_id":"attachment","file_size":1024}),
	);
	bot.update(&file, &mut dialogs).await?;
	assert!(mock.0.lock().unwrap().iter().all(|(m, _)| *m != "getFile"));
	bot.update(&press(&bot, 17, "draft-import"), &mut dialogs)
		.await?;
	bot.update(&file, &mut dialogs).await?;
	assert!(dialogs[&17].wizard.is_some());
	assert!(dialogs[&18].wizard.is_none());
	bot.update(&press(&bot, 17, "draft-download"), &mut dialogs)
		.await?;
	let key = last_button(&mock);
	bot.update(&callback(17, &key), &mut dialogs).await?;
	server.run(std::future::ready(false)).await?;
	let calls = mock.0.lock().unwrap();
	let docs: Vec<_> = calls.iter().filter(|(m, _)| *m == "sendDocument").collect();
	assert_eq!(docs.len(), 2);
	assert_eq!(docs[0].1["chat_id"], 17);
	assert_eq!(wizard::parse(docs[0].1["content"].as_str().unwrap())?, base);
	assert_eq!(
		wizard::parse(docs[1].1["content"].as_str().unwrap())?,
		wizard::parse(FIXTURE)?
	);
	for (method, v) in calls.iter() {
		if *method != "sendDocument" {
			assert!(!v.to_string().contains("SECRET"));
		}
	}
	Ok(())
}

#[tokio::test]
async fn web_access_lifecycle_is_private_and_bound_to_the_current_key() -> Result<()> {
	let _guard = PORT_REBIND.read().await;
	let (mut bot, mock) = setup()?;
	let dir = tempfile::tempdir()?;
	let tls = rcgen::generate_simple_self_signed(vec!["web.invalid".into()])?;
	let cert = dir.path().join("cert.pem");
	let key = dir.path().join("key.pem");
	std::fs::write(&cert, tls.cert.pem())?;
	std::fs::write(&key, tls.signing_key.serialize_pem())?;
	let (address, _reserved) = crate::ssh::tests::reserve_tcp()?;
	let secret = "dd000102030405060708090a0b0c0d0e0f";
	let base = wizard::parse(&format!(
		"
telegram: {{token: '123:SECRET', admins: [17, 18]}}
listeners:
  - name: tg
    type: telegramWeb
    domain: web.invalid
    listen: '{address}'
    keys:
      - {{name: Анна, secret: '{secret}'}}
      - {{name: Рабочий ноутбук, secret: dd101112131415161718191a1b1c1d1e1f}}
    site: {{theme: ceramics}}
    tls: {{mode: manual, cert: '{}', key: '{}'}}
upstreams: [{{type: direct}}]",
		cert.display(),
		key.display()
	))?;
	let (control, server) = crate::runtime::Supervisor::new(base.clone(), None).await?;
	let view = control.current().unwrap();
	assert!(
		view.info
			.as_ref()
			.unwrap()
			.notice()
			.contains("Сайт будет доступен публично")
	);
	bot.control = Some(control);
	let bot = Arc::new(bot);
	let mut dialogs = HashMap::new();
	bot.update(&press(&bot, 17, "config"), &mut dialogs).await?;
	let choose = |label| callback(17, &instance_button(&mock, label));
	for label in ["Создать", "Шаблоны", "Telegram WEB"] {
		bot.update(&choose(label), &mut dialogs).await?;
	}
	bot.update(&message(7, 17, "web.invalid"), &mut dialogs)
		.await?;
	for label in [
		"auto",
		"ceramics",
		"https-lanes",
		"Напрямую",
		"По умолчанию",
	] {
		bot.update(&choose(label), &mut dialogs).await?;
	}
	let draft = editor::draft(&dialogs[&17]).unwrap();
	let web = &draft["listeners"][0];
	assert!(web.get("secret").is_none());
	assert_eq!(web["keys"].as_sequence().unwrap().len(), 1);
	assert_eq!(web["keys"][0]["name"].as_str(), Some("main"));
	let generated = web["keys"][0]["secret"].as_str().unwrap().to_owned();
	assert_ne!(generated, secret);
	crate::config::parse(draft)?;
	bot.update(&press(&bot, 17, "config"), &mut dialogs).await?;
	bot.update(&choose("Telegram WEB · доступы"), &mut dialogs)
		.await?;
	let select = choose("tg");
	bot.update(&select, &mut dialogs).await?;
	let list = last_text(&mock);
	assert!(
		list.contains("Анна")
			&& list.contains("Рабочий ноутбук")
			&& list.contains("IP")
			&& list.contains("до перезапуска")
	);
	let anna = choose("Анна");
	bot.update(&anna, &mut dialogs).await?;
	bot.update(&choose("Ссылка и QR-код"), &mut dialogs).await?;
	assert!(last_text(&mock).contains("содержат секрет"));
	let confirm = last_button(&mock);
	bot.update(&callback(18, &confirm), &mut dialogs).await?;
	let mut group = callback(17, &confirm);
	group["callback_query"]["message"]["chat"]["type"] = json!("group");
	bot.update(&group, &mut dialogs).await?;
	assert!(
		mock.0
			.lock()
			.unwrap()
			.iter()
			.all(|(m, _)| *m != "sendDocument")
	);
	bot.update(&callback(17, &confirm), &mut dialogs).await?;
	bot.update(&callback(17, &confirm), &mut dialogs).await?;
	assert!(last_text(&mock).contains("истёк"));
	// Старая кнопка одноразовая, даже если доступ ещё не изменился.
	bot.update(&anna, &mut dialogs).await?;
	assert!(last_text(&mock).contains("устарел"));
	bot.update(&select, &mut dialogs).await?;
	// Второй администратор отключил ключ, пока первый подтверждал отправку.
	bot.update(&choose("Рабочий ноутбук"), &mut dialogs).await?;
	bot.update(&choose("Ссылка и QR-код"), &mut dialogs).await?;
	let pending = last_button(&mock);
	bot.update(&press(&bot, 18, "config-web"), &mut dialogs)
		.await?;
	for label in ["tg", "Рабочий ноутбук", "Отключить"] {
		bot.update(&callback(18, &instance_button(&mock, label)), &mut dialogs)
			.await?;
	}
	let question = last_text(&mock);
	assert!(question.contains("до перезапуска") && question.contains("YAML"));
	bot.update(&callback(18, &last_button(&mock)), &mut dialogs)
		.await?;
	assert!(last_text(&mock).contains("отключён"));
	assert!(
		!mock
			.0
			.lock()
			.unwrap()
			.last()
			.unwrap()
			.1
			.to_string()
			.contains("Ссылка и QR-код")
	);
	bot.update(&callback(17, &pending), &mut dialogs).await?;
	assert!(last_text(&mock).contains("устарел"));
	bot.update(&select, &mut dialogs).await?;
	assert!(last_text(&mock).contains("⚪ Рабочий ноутбук"));
	for label in ["Рабочий ноутбук", "Включить", "Подтвердить"] {
		bot.update(&choose(label), &mut dialogs).await?;
	}
	assert!(last_text(&mock).contains("включён"));
	assert_eq!(
		bot.control
			.as_ref()
			.unwrap()
			.current()
			.unwrap()
			.document
			.as_ref(),
		&base
	);
	let wrong = press(&bot, 17, &format!("config-web-{:x}-0", view.generation + 1));
	bot.update(&wrong, &mut dialogs).await?;
	assert!(last_text(&mock).contains("устарел"));
	server.run(std::future::ready(false)).await?;
	let calls = mock.0.lock().unwrap();
	let docs = calls
		.iter()
		.filter(|(m, _)| *m == "sendDocument")
		.collect::<Vec<_>>();
	assert_eq!(docs.len(), 1);
	let file = &docs[0].1;
	let link = format!("tg://webproxy?server=web.invalid&secret={secret}");
	assert_eq!(file["name"], "telegram-web.png");
	assert_eq!(file["chat_id"], 17);
	assert_eq!(file["link"], link);
	assert_eq!(file["content"], json!(crate::qr::png(&link)?));
	for (method, data) in calls.iter() {
		let text = data.to_string();
		assert!(!text.contains(&generated) && !text.contains("dd101112131415161718191a1b1c1d1e1f"));
		if *method != "sendDocument" {
			assert!(!text.contains(secret) && !text.contains("tg://webproxy"));
		}
	}
	Ok(())
}

#[tokio::test]
async fn qr_only_exports_one_confirmed_upstream_from_the_same_private_draft() -> Result<()> {
	let _guard = PORT_REBIND.read().await;
	let (mut bot, mock) = setup()?;
	let (addr, _reserved) = crate::ssh::tests::reserve_tcp()?;
	let base = wizard::parse(&FIXTURE.replace("127.0.0.1:8000", &addr.to_string()))?;
	let (control, server) = crate::runtime::Supervisor::new(base, None).await?;
	bot.control = Some(control);
	let bot = Arc::new(bot);
	let mut dialogs = HashMap::new();
	bot.update(&message(1, 17, "/start"), &mut dialogs).await?;
	let qr = callback(17, &instance_button(&mock, "QR-код"));
	bot.update(&qr, &mut dialogs).await?;
	assert!(last_text(&mock).contains("нет выходов"));

	let yaml = r#"
telegram: {token: "123:SECRET"}
management: {agent: {profiles: [{upstreams: [{type: http, address: "HIDDEN:8080"}]}]}}
upstreams:
  - {type: direct}
  - {type: ssh, privateKey: /SECRET}
  - {type: https, address: "example.org:443", caFile: /SECRET}
  - {type: socks5, address: "proxy.test:8080", auth: {username: user, password: "${SECRET}"}}
  - {type: socks5, address: "relay.test:1080", auth: {username: user, password: "mySECRET"}}
"#;
	let expected = crate::profile::export(&wizard::parse(yaml)?["upstreams"][4])?;
	let png = crate::qr::png(&expected.link)?;
	bot.update(&press(&bot, 17, "draft-import"), &mut dialogs)
		.await?;
	bot.update(&message(2, 17, yaml), &mut dialogs).await?;
	let draft_qr = instance_button(&mock, "QR-код");
	bot.update(&callback(17, &draft_qr), &mut dialogs).await?;
	assert_eq!(last_text(&mock).matches("недоступен").count(), 4);
	let next = instance_button(&mock, "Далее →");
	bot.update(&callback(17, &next), &mut dialogs).await?;
	let select = instance_button(&mock, &expected.label);
	bot.update(&callback(17, &select), &mut dialogs).await?;
	assert!(last_text(&mock).contains("закрытый ключ SSH"));
	let key = last_button(&mock);
	bot.update(&callback(18, &key), &mut dialogs).await?;
	let mut group = callback(17, &key);
	group["callback_query"]["message"]["chat"]["type"] = json!("group");
	bot.update(&group, &mut dialogs).await?;
	assert!(
		mock.0
			.lock()
			.unwrap()
			.iter()
			.all(|(m, _)| *m != "sendDocument")
	);
	bot.update(&callback(17, &key), &mut dialogs).await?;
	bot.update(&callback(17, &key), &mut dialogs).await?;
	assert!(last_text(&mock).contains("истёк"));
	bot.update(&callback(17, &select), &mut dialogs).await?;
	let key = last_button(&mock);
	bot.update(&press(&bot, 17, "draft-base"), &mut dialogs)
		.await?;
	bot.update(&callback(17, &key), &mut dialogs).await?;
	assert!(last_text(&mock).contains("истёк"));
	bot.update(&callback(17, &select), &mut dialogs).await?;
	assert!(last_text(&mock).contains("устарел"));
	server.run(std::future::ready(false)).await?;

	let calls = mock.0.lock().unwrap();
	let docs = calls
		.iter()
		.filter(|(m, _)| *m == "sendDocument")
		.collect::<Vec<_>>();
	assert_eq!(docs.len(), 1);
	assert_eq!(docs[0].1["chat_id"], 17);
	assert_eq!(docs[0].1["name"], "retriever.png");
	assert_eq!(docs[0].1["content"], json!(png));
	for (_, data) in calls.iter() {
		let text = data.to_string();
		for secret in ["SECRET", "HIDDEN", "retriever://"] {
			assert!(!text.contains(secret));
		}
	}
	Ok(())
}

#[tokio::test]
async fn restart_reacquires_cache_and_only_the_bot_survives_double_failure() -> Result<()> {
	use crate::runtime::{Outcome, Supervisor};
	use tokio::net::TcpListener;
	let dir = tempfile::tempdir()?;
	let rebind = PORT_REBIND.read().await;
	let (addr, _reserved) = crate::ssh::tests::reserve_tcp()?;
	let value = wizard::parse(&format!(
		"{}\ncache:\n  enabled: true\n  maxSize: 1MiB\n  directory: {}\n",
		FIXTURE.replace("127.0.0.1:8000", &addr.to_string()),
		dir.path().display()
	))?;
	let (control, server) = Supervisor::new(value.clone(), None).await?;
	let (tx, rx) = tokio::sync::oneshot::channel::<bool>();
	let worker = tokio::spawn(server.run(async { rx.await.unwrap_or(false) }));
	let original = control.current().unwrap();
	assert!(matches!(
		control.change(Some(value.clone())).await?,
		Outcome::Applied
	));
	assert!(
		original
			.cache
			.as_ref()
			.unwrap()
			.ptr_eq(control.current().unwrap().cache.as_ref().unwrap())
	);
	let mut changed = value.clone();
	changed["cache"]["maxSize"] = noyalib::Value::String("2MiB".into());
	assert_eq!(control.change(Some(changed)).await?, Outcome::Applied);
	assert!(original.cache.as_ref().unwrap().upgrade().is_none());
	assert!(
		control
			.current()
			.unwrap()
			.cache
			.as_ref()
			.unwrap()
			.upgrade()
			.is_some()
	);
	tx.send(false).unwrap();
	worker.await??;
	// При восстановлении не хватает файла, прочитанного во время запуска.
	let tls = dir.path().join("ca.pem");
	drop(rebind);
	let spawn = PORT_REBIND.write().await;
	let status = std::process::Command::new("openssl")
		.args([
			"req",
			"-x509",
			"-newkey",
			"ec",
			"-pkeyopt",
			"ec_paramgen_curve:prime256v1",
			"-nodes",
			"-keyout",
			"/dev/null",
			"-subj",
			"/CN=test.invalid",
			"-days",
			"1",
			"-out",
		])
		.arg(&tls)
		.output()?
		.status;
	assert!(status.success());
	let _guard = spawn.downgrade();
	let doc = wizard::parse(
		&FIXTURE
			.replace("127.0.0.1:8000", &addr.to_string())
			.replace(
				"type: http",
				&format!("type: https\n    caFile: {}", tls.display()),
			),
	)?;
	let (control, server) = Supervisor::new(doc, None).await?;
	let (tx, rx) = tokio::sync::oneshot::channel::<bool>();
	let worker = tokio::spawn(server.run(async { rx.await.unwrap_or(false) }));
	let occupied = TcpListener::bind("127.0.0.1:0").await?;
	std::fs::remove_file(tls)?;
	let collision =
		wizard::parse(&FIXTURE.replace("127.0.0.1:8000", &occupied.local_addr()?.to_string()))?;
	let failed = control.change(Some(collision)).await?;
	assert!(matches!(failed, Outcome::Stopped(_, Some(_))));
	let report = failed.to_string();
	assert!(report.contains(&occupied.local_addr()?.to_string()));
	assert!(report.contains("Ошибка восстановления") && report.contains("Службы остановлены"));
	assert!(!report.contains("ca.pem") && !report.contains("SECRET"));
	let (mut bot, mock) = setup()?;
	bot.control = Some(control.clone());
	let bot = Arc::new(bot);
	let mut dialogs = HashMap::new();
	bot.update(&press(&bot, 17, "upstreams"), &mut dialogs)
		.await?;
	assert!(last_text(&mock).starts_with("⛔"));
	assert!(last_text(&mock).contains("Не удалось запустить службы"));
	assert!(matches!(
		control.change(Some(value)).await?,
		Outcome::Applied
	));
	tx.send(true).unwrap();
	worker.await??;
	Ok(())
}

#[tokio::test(start_paused = true)]
async fn resume_interrupts_poll_and_backoff_without_resetting_bot_or_temporary_config() -> Result<()>
{
	#[derive(Default)]
	struct InterruptedPoll(Mutex<Vec<i64>>);

	#[async_trait::async_trait]
	impl Rpc for InterruptedPoll {
		async fn call(&self, method: &'static str, data: Value) -> Result<Value> {
			assert_eq!(method, "getUpdates");
			let attempt = {
				let mut offsets = self.0.lock().unwrap();
				offsets.push(data["offset"].as_i64().unwrap());
				offsets.len()
			};
			match attempt {
				1 => Ok(json!([{"update_id":42}])),
				3 => anyhow::bail!("disconnected"),
				_ => std::future::pending().await,
			}
		}

		async fn download(&self, _: &str) -> Result<Zeroizing<String>> {
			unreachable!()
		}
		async fn upload(&self, _: i64, _: &str, _: &str, _: &[u8], _: Option<&str>) -> Result<()> {
			unreachable!()
		}
	}

	let _guard = PORT_REBIND.read().await;
	let (addr, _reserved) = crate::ssh::tests::reserve_tcp()?;
	let doc = wizard::parse(&format!(
		"telegram: {{token: '123:SECRET', admins: [17]}}\nsocks: {{listen: '{addr}'}}\nupstreams: [{{type: direct}}]"
	))?;
	let (control, _server) = crate::runtime::Supervisor::start_with(doc, None, true, None).await?;
	let before = control.current().unwrap();
	let (mut bot, _) = setup()?;
	let api = Arc::new(InterruptedPoll::default());
	bot.api = api.clone();
	bot.control = Some(control.clone());
	let bot = Arc::new(bot);
	let mut poll = std::pin::pin!(bot.poll(false));
	assert!(futures_util::poll!(&mut poll).is_pending());
	assert_eq!(*api.0.lock().unwrap(), [-1, 43]);
	control.recover();
	assert!(futures_util::poll!(&mut poll).is_pending());
	assert_eq!(*api.0.lock().unwrap(), [-1, 43, 43]);
	control.recover();
	assert!(futures_util::poll!(&mut poll).is_pending());
	assert_eq!(*api.0.lock().unwrap(), [-1, 43, 43, 43]);
	assert!(Arc::ptr_eq(&before, &control.current().unwrap()));
	assert!(before.temporary);
	Ok(())
}

fn instance_button(mock: &Mock, suffix: &str) -> String {
	let calls = mock.0.lock().unwrap();
	let data = &calls.last().unwrap().1;
	for row in data["reply_markup"]["inline_keyboard"].as_array().unwrap() {
		for button in row.as_array().unwrap() {
			let key = button["callback_data"].as_str().unwrap();
			assert!(key.len() <= 64);
			if button["text"].as_str().unwrap().ends_with(suffix) {
				return key.into();
			}
		}
	}
	panic!("нет кнопки {suffix}");
}

#[tokio::test]
async fn hub_menu_is_read_only_scoped_to_admin_and_configuration() -> Result<()> {
	use crate::{
		dashboard::Certificate,
		management::Report,
		metrics::{CacheView, ExitView, ListenerView, SessionView, SshView},
		runtime::{Outcome, Supervisor},
	};
	let _lock = PORT_REBIND.read().await;
	let (mut bot, mock) = setup()?;
	assert!(
		!bot.menu()
			.rows
			.iter()
			.flatten()
			.any(|(_, key)| key == "instances")
	);
	assert!(bot.instances("").text.contains("выключен"));
	let (addr, _reserved) = crate::ssh::tests::reserve_tcp()?;
	let doc = |name: &str| {
		wizard::parse(&format!(
			r#"
telegram: {{token: '123:SECRET', admins: [17], transport: direct}}
management:
  hub:
    listen: '{addr}'
    clients:
      - {{name: {name}, token: '0123456789abcdef0123456789abcdef'}}
"#
		))
	};
	let (control, server) = Supervisor::new(doc("station")?, None).await?;
	let (tx, rx) = tokio::sync::oneshot::channel();
	let worker = tokio::spawn(server.run(async { rx.await.unwrap_or(false) }));
	bot.control = Some(control.clone());
	bot.admins = vec![17];
	let bot = Arc::new(bot);
	let (_, hub) = bot.hub().unwrap();
	let mut dialogs = HashMap::new();
	bot.update(&message(1, 99, "/start"), &mut dialogs).await?;
	bot.update(
		&callback(99, &format!("{}-instances", bot.session)),
		&mut dialogs,
	)
	.await?;
	assert!(mock.0.lock().unwrap().is_empty());
	bot.update(&message(2, 17, "/start"), &mut dialogs).await?;
	let list = instance_button(&mock, "Экземпляры");
	bot.update(&callback(17, &list), &mut dialogs).await?;
	assert!(last_text(&mock).contains("ожидается первый отчёт"));
	let station = instance_button(&mock, "station");
	bot.update(&callback(17, &station), &mut dialogs).await?;
	assert!(last_text(&mock).contains("только чтение"));

	let mut report = Report::default();
	report.metrics.totals.rx = 2048;
	report.metrics.totals.tx = 8192;
	report.current.cpu_percent = Some(12.5);
	report.current.rss_bytes = Some(1024);
	report.metrics.dns.requests = 31;
	report.metrics.udp.packets_in = 7;
	report.metrics.cache = Some(CacheView {
		files: 6,
		..Default::default()
	});
	report.metrics.listeners = (0..5)
		.map(|i| ListenerView {
			name: format!("local-{i}"),
			kind: "http".into(),
			listen: "127.0.0.1:1080".into(),
			via: vec!["east".into()],
			..Default::default()
		})
		.collect();
	report.metrics.upstreams = vec![ExitView {
		name: "east".into(),
		kind: "ssh".into(),
		status: "ok".into(),
		ssh: Some(SshView {
			connections: 1,
			max_connections: 4,
			channels: 3,
			sessions: vec![SessionView {
				id: 33,
				age_secs: 5000,
				channels: 3,
				..Default::default()
			}],
			..Default::default()
		}),
		..Default::default()
	}];
	report.certificates = vec![Certificate {
		listener: "local-1".into(),
		source: "PEM",
		expires: Some("2030-01-01".into()),
		days_left: Some(20),
	}];
	report.temporary = true;
	hub.update("station", report);

	bot.update(&callback(17, &list), &mut dialogs).await?;
	assert!(last_text(&mock).contains("2.0 КиБ"));
	bot.update(&callback(17, &station), &mut dialogs).await?;
	let summary = last_text(&mock);
	for target in [
		"station",
		"назад",
		"Временная конфигурация клиента",
		"12.5%",
		"1.0 КиБ",
		"запросов 31",
		"датаграммы ↓ 7",
		"файлов 6",
	] {
		assert!(summary.contains(target), "{summary}");
	}
	let links = [
		("Входы", "local-0"),
		("Выходы", "Сессий 1/4"),
		("Сессии SSH", "#33"),
		("Сертификаты", "2030-01-01"),
	]
	.map(|(label, text)| (instance_button(&mock, label), text));
	for (key, target) in links {
		bot.update(&callback(17, &key), &mut dialogs).await?;
		assert!(last_text(&mock).contains(target));
		let page = mock.0.lock().unwrap().last().unwrap().1.to_string();
		assert!(!page.contains("Переподключить") && !page.contains("Очистить"));
		if target == "local-0" {
			let next = instance_button(&mock, "Далее →");
			bot.update(&callback(17, &next), &mut dialogs).await?;
			assert!(last_text(&mock).contains("local-4"));
		}
	}
	let mut alerts = HashMap::new();
	let initial = mock.0.lock().unwrap().len();
	let live = bot.snapshot();
	assert!(live.info.summary().contains(&format!("Hub · {addr}")));
	live.notify_changes(&mut alerts).await;
	hub.update(
		"station",
		Report {
			stopped: true,
			..Default::default()
		},
	);
	live.notify_changes(&mut alerts).await;
	assert_eq!(mock.0.lock().unwrap().len(), initial);
	mock.1.store(true, Ordering::Relaxed);
	live.notify_changes(&mut alerts).await;
	mock.1.store(false, Ordering::Relaxed);
	live.notify_changes(&mut alerts).await;
	live.notify_changes(&mut alerts).await;
	assert_eq!(mock.0.lock().unwrap().len(), initial + 1);
	assert!(last_text(&mock).contains("Клиент station · 🔴 нет связи"));
	hub.update("station", Report::default());
	live.notify_changes(&mut alerts).await;
	live.notify_changes(&mut alerts).await;
	assert_eq!(mock.0.lock().unwrap().len(), initial + 2);
	assert!(last_text(&mock).contains("связь восстановлена"));
	drop(live);
	let pages = format!("{:?}", mock.0.lock().unwrap());
	for secret in [
		"0123456789abcdef",
		"SECRET",
		"secretOfMirror",
		"another_secret",
	] {
		assert!(!pages.contains(secret));
	}
	assert_eq!(
		control.change(Some(doc("replacement")?)).await?,
		Outcome::Applied
	);
	bot.update(&callback(17, &station), &mut dialogs).await?;
	let stale = last_text(&mock);
	assert!(stale.contains("Список экземпляров изменился") && !stale.contains("replacement"));
	tx.send(false).unwrap();
	worker.await??;
	Ok(())
}

#[test]
fn hub_overview_pages_survive_missing_data_and_large_agent_counters() -> Result<()> {
	use crate::{
		management::{Hub, Report},
		metrics::{ExitView, ListenerView, SessionView, SshView, TrafficView},
	};
	let (bot, _) = setup()?;
	let hub = Hub::fixture(&["a", "b", "c", "d", "e", "f", "g"]);
	for name in ["a", "g"] {
		let t = TrafficView {
			active: u64::MAX,
			total: u64::MAX,
			rx: u64::MAX,
			tx: u64::MAX,
			errors: u64::MAX,
		};
		let mut report = Report::default();
		report.metrics.totals = t.clone();
		let sessions = vec![
			SessionView {
				id: u64::MAX,
				age_secs: u64::MAX,
				channels: u64::MAX,
				open_us: u64::MAX,
				rtt_us: u64::MAX,
				rx: u64::MAX,
				tx: u64::MAX
			};
			7
		];
		report.metrics.upstreams = vec![
			ExitView {
				name: "x".repeat(64),
				kind: "s".repeat(64),
				status: "ok".into(),
				traffic: t.clone(),
				ssh: Some(SshView {
					connections: u64::MAX,
					max_connections: u64::MAX,
					handshakes: u64::MAX,
					channels: u64::MAX,
					queued: u64::MAX,
					disconnects: u64::MAX,
					failures: u64::MAX,
					open_us: u64::MAX,
					rtt_us: u64::MAX,
					sessions
				}),
			};
			4
		];
		report.metrics.listeners = vec![
			ListenerView {
				name: format!("{}:{}", "s".repeat(64), "p".repeat(35)),
				kind: "k".repeat(64),
				listen: "[2001:db8:ffff:ffff:ffff:ffff:ffff:ffff]:65535".into(),
				via: vec!["x".repeat(64); 10],
				traffic: t
			};
			4
		];
		hub.update(name, report);
	}
	let view = |key: &str| bot.instance_page(&hub, u64::MAX, key);
	let page = view("");
	assert!(page.text.contains("32.0 ЭиБ"));
	assert!(!page.text.contains("🟢 g"));
	let next = &page
		.rows
		.iter()
		.flatten()
		.find(|(k, _)| k == "Далее →")
		.unwrap()
		.1;
	assert!(view(next.strip_prefix("i-").unwrap()).text.contains("🟢 g"));
	let key = |tab: &str| format!("{:x}-0-{tab}-0", u64::MAX);
	for tab in ["m", "in", "out", "ssh", "tls"] {
		let page = view(&key(tab));
		assert!(
			page.text.chars().count() < 1800,
			"{tab} {}",
			page.text.chars().count()
		);
		if tab == "m" {
			assert!(
				page.text.contains("CPU —")
					&& page.text.contains("RSS —")
					&& page.text.contains("Кеш зеркала выключен")
			);
		}
		for (_, key) in page.rows.iter().flatten() {
			assert!(bot.session.len() + 1 + key.len() <= 64);
		}
	}
	for stale in [
		key("bad"),
		"0".into(),
		format!("{:x}-bad-m-0", u64::MAX),
		format!("{:x}-0-m-1-extra", u64::MAX),
	] {
		assert!(view(&stale).text.contains("Список экземпляров изменился"));
	}
	Ok(())
}

#[test]
fn management_draft_warns_about_statistics_without_leaking_address_or_token() -> Result<()> {
	let mut settings: config::Config = noyalib::from_str(FIXTURE)?;
	settings.management = noyalib::from_str(
		"agent: {url: 'https://hub.never-shown.example', token: 'secret-never-shown'}",
	)?;
	let info = Info::describe(&settings)?;
	assert!(info.notice().contains("management.agent"));
	assert!(info.summary().contains("Agent"));
	assert!(!info.summary().contains("never-shown") && !info.notice().contains("never-shown"));
	Ok(())
}

#[tokio::test]
async fn input_follows_the_replacement_panel_and_failed_prompts_release_the_dialog() -> Result<()> {
	let _guard = PORT_REBIND.read().await;
	let (mut bot, mock) = setup()?;
	let (addr, _reserved) = crate::ssh::tests::reserve_tcp()?;
	let base = wizard::parse(&FIXTURE.replace("127.0.0.1:8000", &addr.to_string()))?;
	let (control, server) = crate::runtime::Supervisor::new(base, None).await?;
	bot.control = Some(control);
	let bot = Arc::new(bot);
	let mut dialogs = HashMap::new();
	let import = press(&bot, 17, "draft-import");

	*mock.2.lock().unwrap() = Some(json!({"message_id": 42}));
	bot.update(&import, &mut dialogs).await?;
	assert_eq!(dialogs[&17].input_message, Some(42));
	for (result, expected) in [(json!(true), 42), (json!({"message_id": 43}), 43)] {
		*mock.2.lock().unwrap() = Some(result);
		bot.update(&message(1, 17, "/menu"), &mut dialogs).await?;
		assert_eq!(mock.0.lock().unwrap().last().unwrap().1["message_id"], 42);
		assert!(dialogs[&17].importing);
		assert_eq!(dialogs[&17].input_message, Some(expected));
	}
	bot.update(&message(2, 17, FIXTURE), &mut dialogs).await?;
	assert_eq!(mock.0.lock().unwrap().last().unwrap().1["message_id"], 43);
	assert!(dialogs[&17].input_message.is_none());

	let field = callback(17, &instance_button(&mock, "＋ Поле"));
	*mock.2.lock().unwrap() = Some(json!({"message_id": 44}));
	bot.update(&field, &mut dialogs).await?;
	assert_eq!(dialogs[&17].input_message, Some(44));
	let mut cancel = callback(17, &instance_button(&mock, "Отмена"));
	cancel["callback_query"]["message"]["message_id"] = json!(44);
	bot.update(&cancel, &mut dialogs).await?;
	assert!(!dialogs[&17].editing);
	assert!(dialogs[&17].input_message.is_none());
	assert_eq!(mock.0.lock().unwrap().last().unwrap().1["message_id"], 44);

	let field = callback(17, &instance_button(&mock, "＋ Поле"));
	mock.1.store(true, Ordering::Relaxed);
	assert!(bot.update(&field, &mut dialogs).await.is_err());
	assert!(!dialogs[&17].editing);
	assert!(!dialogs[&17].wizard.as_ref().unwrap().waiting());
	assert!(dialogs[&17].input_message.is_none());
	assert!(bot.update(&import, &mut dialogs).await.is_err());
	assert!(!dialogs[&17].importing);
	assert!(dialogs[&17].input_message.is_none());
	mock.1.store(false, Ordering::Relaxed);
	bot.update(&message(3, 17, "/menu"), &mut dialogs).await?;
	assert!(last_text(&mock).contains("Подключений"));
	assert_eq!(mock.0.lock().unwrap().last().unwrap().0, "sendMessage");
	assert_eq!(editor::draft(&dialogs[&17]), Some(&wizard::parse(FIXTURE)?));
	server.run(std::future::ready(false)).await
}

#[tokio::test]
async fn commands_only_open_the_menu_and_navigation_edits_the_clicked_message() -> Result<()> {
	let (bot, mock) = setup()?;
	let bot = Arc::new(bot);
	let mut dialogs = HashMap::new();
	for text in [
		"/stats",
		"/config",
		"/help",
		"/qr",
		"/instances",
		"/cancel",
		"clear-dns",
		"stats",
		"/why example.com",
	] {
		bot.update(&message(1, 17, text), &mut dialogs).await?;
		assert!(last_text(&mock).contains("Выберите действие"), "{text}");
	}
	for text in ["/start", "/menu"] {
		bot.update(&message(2, 17, text), &mut dialogs).await?;
		assert!(last_text(&mock).contains("Подключений"));
		assert_eq!(mock.0.lock().unwrap().last().unwrap().0, "sendMessage");
	}
	for label in ["Статистика", "Входы", "Назад", "Главное меню"] {
		let mut update = callback(17, &instance_button(&mock, label));
		update["callback_query"]["message"]["message_id"] = json!(42);
		bot.update(&update, &mut dialogs).await?;
		let calls = mock.0.lock().unwrap();
		assert_eq!(calls[calls.len() - 2].0, "answerCallbackQuery");
		let (method, reply) = calls.last().unwrap();
		assert_eq!(*method, "editMessageText");
		assert_eq!(reply["message_id"], 42);
	}
	assert!(last_text(&mock).contains("Подключений"));
	Ok(())
}

#[tokio::test]
async fn repeat_diagnosis_is_scoped_to_its_message() -> Result<()> {
	let (bot, mock) = setup()?;
	let bot = Arc::new(bot);
	let mut dialogs = HashMap::new();
	bot.update(&message(1, 17, "first.example"), &mut dialogs)
		.await?;
	let first = callback(17, &instance_button(&mock, "Проверить повторно"));
	bot.update(&message(2, 17, "second.example"), &mut dialogs)
		.await?;
	let id = dialogs[&17].last_host.as_ref().unwrap().0;
	bot.update(&first, &mut dialogs).await?;
	assert!(last_text(&mock).contains("устарела"));
	let mut latest = first;
	latest["callback_query"]["message"]["message_id"] = json!(id);
	bot.update(&latest, &mut dialogs).await?;
	assert!(last_text(&mock).contains("second.example"));
	Ok(())
}

#[tokio::test]
async fn language_follows_private_sender_and_callbacks_without_changing_keys() -> Result<()> {
	let (bot, mock) = setup()?;
	let bot = Arc::new(bot);
	let mut dialogs = HashMap::new();
	for (code, expected, stats) in [
		("en-US", "Upstreams · none", "📊 Statistics"),
		("zh-Hans", "出口 · 无", "📊 统计"),
		("ru", "Выходы · нет", "📊 Статистика"),
		("xx", "Выходы · нет", "📊 Статистика"),
	] {
		let mut start = message(1, 17, "/start");
		start["message"]["from"]["language_code"] = json!(code);
		bot.update(&start, &mut dialogs).await?;
		assert!(last_text(&mock).contains(expected));
		assert_eq!(
			instance_button(&mock, stats),
			format!("{}-stats", bot.session)
		);
	}
	let mut click = press(&bot, 17, "config");
	click["callback_query"]["from"]["language_code"] = json!("zh-CN");
	click["callback_query"]["message"]["from"]["language_code"] = json!("en");
	bot.update(&click, &mut dialogs).await?;
	assert!(last_text(&mock).contains("镜像"));
	assert!(last_text(&mock).contains("通知已关闭"));
	assert_eq!(bot.language(17), Language::Zh);
	assert_eq!(bot.language(18), Language::Ru);
	click["callback_query"]["from"]["language_code"] = json!("en");
	click["callback_query"]["message"]["chat"]["type"] = json!("group");
	bot.update(&click, &mut dialogs).await?;
	assert_eq!(bot.language(17), Language::Zh);
	bot.update(&message(2, 17, "/menu"), &mut dialogs).await?;
	assert_eq!(bot.language(17), Language::Ru);
	Ok(())
}

#[tokio::test]
async fn alerts_use_each_admin_language_without_replaying_on_language_change() -> Result<()> {
	let (mut bot, mock) = setup()?;
	bot.net = Network::new(
		vec![Upstream::Direct],
		true,
		true,
		false,
		&Default::default(),
	)?;
	let bot = Arc::new(bot);
	let mut dialogs = HashMap::new();
	for (id, code) in [(17, "en"), (18, "zh-CN")] {
		let mut start = message(1, id, "/start");
		start["message"]["from"]["language_code"] = json!(code);
		bot.update(&start, &mut dialogs).await?;
	}
	let (_, exit, _) = bot.net.upstream_stats().next().unwrap();
	let mut previous = HashMap::new();
	exit.record(false);
	bot.notify_changes(&mut previous).await;
	{
		let calls = mock.0.lock().unwrap();
		assert_eq!(calls.len(), 4);
		assert_eq!(calls[2].1["chat_id"], 17);
		assert!(
			calls[2].1["text"]
				.as_str()
				.unwrap()
				.contains("Last attempt")
		);
		assert_eq!(calls[3].1["chat_id"], 18);
		assert!(calls[3].1["text"].as_str().unwrap().contains("尝试失败"));
	}
	bot.update(&message(2, 17, "/menu"), &mut dialogs).await?;
	bot.notify_changes(&mut previous).await;
	assert_eq!(mock.0.lock().unwrap().len(), 5);
	exit.record(true);
	bot.notify_changes(&mut previous).await;
	let calls = mock.0.lock().unwrap();
	assert!(
		calls[5].1["text"]
			.as_str()
			.unwrap()
			.contains("Снято предупреждение")
	);
	assert!(calls[6].1["text"].as_str().unwrap().contains("警报已解除"));
	Ok(())
}

#[tokio::test]
async fn localized_reports_and_buttons_keep_callback_data_stable() -> Result<()> {
	let (mut bot, _) = setup()?;
	bot.net = Network::new(
		vec![Upstream::Direct],
		true,
		true,
		false,
		&Default::default(),
	)?;
	for section in [
		"menu",
		"stats",
		"listeners",
		"upstreams",
		"mirror",
		"dns",
		"smartdns",
		"config",
		"diagnose",
		"tls",
		"instances",
	] {
		let page = bot.page(&mut Dialog::default(), section).await?;
		let keys = |page: &Page| {
			page.rows
				.iter()
				.flatten()
				.map(|(_, key)| key.clone())
				.collect::<Vec<_>>()
		};
		let expected = keys(&page);
		for lang in [Language::En, Language::Zh] {
			let mut dialog = Dialog::default();
			let page = lang.scope(bot.page(&mut dialog, section)).await?;
			assert_eq!(keys(&page), expected);
			for text in std::iter::once(&page.text)
				.chain(page.rows.iter().flatten().map(|(label, _)| label))
			{
				assert!(
					!text.contains(['ё', 'Ё']) && !text.contains(|c| ('А'..='я').contains(&c)),
					"{section}: {text}"
				);
			}
		}
	}
	Ok(())
}

#[tokio::test]
async fn localized_diagnostics_distinguish_missing_ips_and_truncated_results() -> Result<()> {
	let (mut bot, _) = setup()?;
	bot.info.smart_domain = Some("resolver.example".into());
	bot.info.smart_address = Some("192.0.2.3".parse()?);
	let ips = ["8.8.8.8".parse()?; 6];
	let host = "site.example";
	assert!(
		Language::En
			.sync_scope(|| bot.sources(0).text)
			.contains("DNS only")
	);
	assert!(
		Language::Zh
			.sync_scope(|| bot.explain(host, &ips, "TLS").text)
			.contains("未改写地址")
	);
	let cfg = noyalib::from_str("proxy: {cidrs: ['1.1.1.0/24']}")?;
	bot.rules = Some(Rules::load(cfg, bot.net.clone()).await?);
	let mut all = ips.to_vec();
	all.push("1.1.1.1".parse()?);
	for (language, no_ip, more, proxy, empty) in [
		(
			Language::En,
			"Cannot determine",
			"first 6",
			"Route · proxy",
			"No sources to refresh",
		),
		(
			Language::Zh,
			"无法确定路由",
			"前 6 个",
			"路由 · proxy",
			"没有可刷新的数据源",
		),
	] {
		language.sync_scope(|| {
			assert!(bot.sources(0).text.contains(empty));
			assert!(bot.explain(host, &[], "TLS").text.contains(no_ip));
			let page = bot.explain(host, &all, "TLS");
			for label in [more, proxy, "192.0.2.3"] {
				assert!(page.text.contains(label), "{}", page.text);
			}
			assert!(!page.text.contains("1.1.1.1"));
		});
	}
	Ok(())
}
