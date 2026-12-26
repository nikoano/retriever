mod changes;
use super::*;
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

#[derive(Clone, Default)]
struct Mock(Arc<Mutex<Vec<(&'static str, Value)>>>, Arc<AtomicBool>);

#[async_trait::async_trait]
impl Rpc for Mock {
	async fn download(&self, id: &str) -> Result<Zeroizing<String>> {
		self.call("getFile", json!(id)).await?;
		Ok(Zeroizing::new(FIXTURE.to_owned()))
	}
	async fn upload(&self, chat: i64, name: &str, caption: &str, content: &str) -> Result<()> {
		self.call(
			"sendDocument",
			json!({"chat_id":chat,"name":name,"caption":caption,"content":content}),
		)
		.await?;
		Ok(())
	}
	async fn call(&self, method: &'static str, data: Value) -> Result<Value> {
		ensure!(!self.1.load(Ordering::Relaxed), "mock network unavailable");
		self.0.lock().unwrap().push((method, data));
		Ok(if method == "getUpdates" {
			json!([])
		} else {
			json!(true)
		})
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
		info,
		// Только тестовая сеть без внешних выходов.
		net: Network::new(Vec::new(), true, true, false, &cfg.dns)?,
		cache: None,
		rules: None,
		started: Instant::now(),
		session: nonce()?,
	};
	Ok((bot, mock))
}

fn message(update_id: i64, id: i64, text: &str) -> Value {
	json!({"update_id":update_id,"message":{"from":{"id":id,"is_bot":false},"chat":{"type":"private","id":id},"text":text}})
}
fn callback(id: i64, key: &str) -> Value {
	json!({"callback_query":{"id":"query","data":key,"from":{"id":id,"is_bot":false},"message":{"chat":{"type":"private","id":id}}}})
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
	let mut bad = message(4, 17, "/stats");
	bad["message"]["chat"]["id"] = json!(18);
	let mut group = message(5, 17, "/start");
	group["message"]["chat"]["type"] = json!("group");
	let mut robot = message(6, 17, "/help");
	robot["message"]["from"]["is_bot"] = json!(true);
	let current = format!("{}-clear-dns", bot.session);
	for item in [
		message(3, 19, "/config"),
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
	assert_eq!(calls[1].0, "answerCallbackQuery");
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
	bot.deliver(&[message(20, 17, "/config")], &mut offset, &mut dialogs)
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
	bot.update(
		&callback(17, &format!("{}-purge", bot.session)),
		&mut dialogs,
	)
	.await?;
	let key = mock.0.lock().unwrap()[1].1["reply_markup"]["inline_keyboard"][0][0]["callback_data"]
		.as_str()
		.unwrap()
		.to_string();
	assert!(key.len() <= 64);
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
	let cmd = dialog.confirm(Action::Reconnect(3)).unwrap();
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
	for text in [
		"/config",
		"/stats",
		"/tls",
		"/smartdns",
		"/mirror",
		"/upstreams",
		"/dns",
		"https://example.org/path_secret?token=hidden_value",
	] {
		bot.update(&message(3, 17, text), &mut dialogs).await?;
	}
	let calls = mock.0.lock().unwrap();
	assert_eq!(calls.len(), 8);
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
	assert_eq!(mock.0.lock().unwrap().len(), 4);
	Ok(())
}

#[tokio::test]
async fn manual_certificate_reports_date_and_hides_filenames() -> Result<()> {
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
		"test",
		config::Tls::Manual {
			key: dir.path().join("secret-key.pem"),
			cert: dir.path().join("sensitive-name.pem"),
		},
	));
	let (summary, warnings) = bot.certificates().await;
	assert!(summary.contains("UTC"));
	assert_eq!(warnings.len(), 1);
	assert!(warnings[0].contains("истекает"));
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
	bot.update(&message(1, 17, "/sources"), &mut dialogs)
		.await?;
	let key = {
		let sent = mock.0.lock().unwrap();
		let answer = &sent[0].1;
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
	bot.update(&message(2, 17, "/status"), &mut dialogs).await?;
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
			if mock.0.lock().unwrap().last().is_some_and(|(_, data)| {
				data["text"].as_str().is_some_and(|s| s.contains(expected))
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
	use crate::runtime::{Outcome, Supervisor};
	use tokio::io::{AsyncReadExt, AsyncWriteExt};
	use tokio::net::{TcpListener, TcpStream};
	let dir = tempfile::tempdir()?;
	let path = dir.path().join("startup.yaml");
	let primary = TcpListener::bind("127.0.0.1:0").await?;
	let alternate = TcpListener::bind("127.0.0.1:0").await?;
	let busy = TcpListener::bind("127.0.0.1:0").await?;
	let a = primary.local_addr()?;
	let b = alternate.local_addr()?;
	let input = format!(
		"telegram: {{token: '123:SECRET', admins: [17,18]}}\nsocks: {{listen: '{a}'}}\nupstreams: [{{type: direct}}]\n"
	);
	std::fs::write(&path, &input)?;
	let original = config::document(Some(&path), &["telegram.instanceName=cli".into()], false)?;
	let address = crate::reverse_health::address(&config::parse(&original)?)?;
	drop(primary);
	let (control, server) = Supervisor::new(original.clone(), address.clone()).await?;
	let (tx, rx) = tokio::sync::oneshot::channel::<bool>();
	let worker = tokio::spawn(server.run(async { rx.await.unwrap_or(false) }));
	let (mut bot, mock) = setup()?;
	bot.control = Some(control.clone());
	let bot = Arc::new(bot);
	let mut dialogs = HashMap::new();
	let press = |id, key: &str| callback(id, &format!("{}-{key}", bot.session));
	let mut stream = TcpStream::connect(a).await?;
	stream.write_all(&[5, 1, 0]).await?;
	assert_eq!(stream.read_u16().await?, 0x0500);
	// Неудачная проверка оставляет исходную сессию открытой.
	assert!(matches!(
		control.change(Some(wizard::parse("http: {}")?)).await?,
		Outcome::Invalid
	));
	assert!(!control.current().unwrap().net.shutdown.stop.is_cancelled());
	bot.update(&press(18, "config-base"), &mut dialogs).await?;
	let stale = last_button(&mock);
	let yaml = format!(
		"telegram: {{token: '4:OTHER', admins: [1]}}\nhttp: {{listen: '{b}'}}\nupstreams: [{{type: direct}}]"
	);
	bot.update(&press(17, "draft-import"), &mut dialogs).await?;
	bot.update(&message(1, 17, &yaml), &mut dialogs).await?;
	bot.update(&press(17, "draft-check"), &mut dialogs).await?;
	assert!(last_text(&mock).contains("прошла проверку"));
	bot.update(&press(17, "draft-apply"), &mut dialogs).await?;
	wait_message(&mock, "Применить черновик?").await?;
	let apply = last_button(&mock);
	assert!(!control.current().unwrap().temporary);
	drop(alternate);
	bot.update(&callback(17, &apply), &mut dialogs).await?;
	wait_message(&mock, "Службы запущены").await?;
	assert!(last_text(&mock).starts_with("⚠️ Работает временная"));
	assert!(TcpStream::connect(a).await.is_err());
	TcpStream::connect(b).await?;
	crate::health(config::parse(&original)?).await?;
	let current = control.current().unwrap();
	assert!(current.temporary);
	assert_eq!(current.document["telegram"], original["telegram"]);
	bot.update(&message(2, 17, "/config"), &mut dialogs).await?;
	assert!(last_text(&mock).contains(&b.to_string()));
	bot.update(&callback(18, &stale), &mut dialogs).await?;
	assert!(last_text(&mock).contains("истёк"));
	// Неудачный bind восстанавливает последнюю рабочую версию, даже временную.
	let conflict = wizard::parse(&yaml.replace(&b.to_string(), &busy.local_addr()?.to_string()))?;
	assert!(matches!(
		control.change(Some(conflict)).await?,
		Outcome::Restored
	));
	assert!(control.current().unwrap().temporary);
	TcpStream::connect(b).await?;
	bot.update(&press(17, "config-temp"), &mut dialogs).await?;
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
	bot.update(&press(17, "config-restore"), &mut dialogs)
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
	use crate::runtime::Supervisor;
	let (mut bot, mock) = setup()?;
	let addr = tokio::net::TcpListener::bind("127.0.0.1:0")
		.await?
		.local_addr()?;
	let long = format!("SECRET\n{}\nend\n", "word\n".repeat(900));
	let mut base = wizard::parse(&FIXTURE.replace("127.0.0.1:8000", &addr.to_string()))?;
	base["mirror"]["auth"]["password"] = noyalib::Value::String(long.clone());
	let (control, server) = Supervisor::new(base.clone(), None).await?;
	bot.control = Some(control);
	let bot = Arc::new(bot);
	let mut dialogs = HashMap::new();
	let press = |id, key: &str| callback(id, &format!("{}-{key}", bot.session));
	bot.update(&press(17, "config-base"), &mut dialogs).await?;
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
	bot.update(&press(17, "draft-import"), &mut dialogs).await?;
	bot.update(&file, &mut dialogs).await?;
	assert!(dialogs[&17].wizard.is_some());
	assert!(dialogs[&18].wizard.is_none());
	bot.update(&press(17, "draft-download"), &mut dialogs)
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
async fn restart_reacquires_cache_and_only_the_bot_survives_double_failure() -> Result<()> {
	use crate::runtime::{Outcome, Supervisor};
	use tokio::net::TcpListener;
	let dir = tempfile::tempdir()?;
	let addr = TcpListener::bind("127.0.0.1:0").await?.local_addr()?;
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
	assert!(matches!(
		control.change(Some(collision)).await?,
		Outcome::Stopped
	));
	let (mut bot, mock) = setup()?;
	bot.control = Some(control.clone());
	let bot = Arc::new(bot);
	let mut dialogs = HashMap::new();
	bot.update(&message(5, 17, "/upstreams"), &mut dialogs)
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
