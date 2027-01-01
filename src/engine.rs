// Управление встроенным экземпляром. Интерфейс не открывает сетевых портов для команд.
pub use crate::dashboard::{Certificate, Sample, Storage as History};
pub use crate::metrics::{ExitView, Snapshot, SshView};
pub use crate::net::network_signature;
pub use crate::ssh::inspect_host;
use crate::{
	DEFAULT_URL,
	config::{self, Config, Input, Tls, Upstream},
	dashboard, metrics,
	runtime::{self, Command, Control, Outcome, Supervisor},
};
use anyhow::{Context, Result, ensure};
use noyalib::Value;
use std::{
	net::{IpAddr, SocketAddr},
	sync::Arc,
};
use tokio::{sync::oneshot, task::JoinHandle};

pub struct Entry {
	pub name: String,
	pub kind: &'static str,
	pub listen: String,
	pub domain: Option<String>,
	pub via: Vec<String>,
}

#[derive(Default)]
pub struct Layout {
	pub web_inputs: Vec<WebAccess>,
	pub entries: Vec<Entry>,
	pub exits: Vec<(String, &'static str)>,
	pub http: Option<SocketAddr>,
	pub mirror: Option<String>,
	pub dns: Option<IpAddr>,
}

pub fn reverse_name(upstream: &str, addr: SocketAddr) -> String {
	format!("reverse:{upstream}:{}", addr.port())
}

pub fn document(yaml: &str) -> Result<Value> {
	let mut value = noyalib::from_str(yaml)
		.map_err(|e| anyhow::anyhow!("invalid YAML at {:?}", e.location()))?;
	config::expand(&mut value)?;
	Ok(value)
}

fn layout(cfg: &Config) -> Result<Layout> {
	let mut view = Layout::default();
	let mut add = |route: &config::Route, kind, listen, domain| {
		view.entries.push(Entry {
			name: route.name.clone(),
			kind,
			listen,
			domain,
			via: route.via.iter().map(|&i| cfg.names[i].clone()).collect(),
		});
	};
	for b in &cfg.listeners {
		let addr = b.kind.listen();
		if let Input::TelegramWeb(web) = &b.kind {
			view.web_inputs.push(web.access(&b.route.name));
		}
		if let Input::Http(l) | Input::Mixed(l) = &b.kind
			&& addr.ip().is_loopback()
			&& matches!(l.tls, Tls::Off)
			&& l.auth.is_none()
		{
			view.http.get_or_insert(addr);
		}
		add(
			&b.route,
			b.kind.label(),
			addr.to_string(),
			b.kind.domain().map(str::to_owned),
		);
	}
	if let (Some(m), Some(r)) = (&cfg.mirror, &cfg.mirror_route) {
		view.mirror = Some(m.public_url.clone());
		add(r, "mirror", m.addresses(), None);
	}
	if let (Some(d), Some(r)) = (&cfg.smart_dns, &cfg.dns_route) {
		add(
			r,
			"smartDns",
			d.listeners()
				.into_iter()
				.map(|a| a.to_string())
				.collect::<Vec<_>>()
				.join(", "),
			None,
		);
		if !cfg.dns.system()
			&& let Some(addr) = d.plain_addr()
			&& addr.port() == 53
			&& addr.ip().is_loopback()
		{
			view.dns = Some(addr.ip());
		}
	}
	for (name, addr) in [
		(":hub", cfg.management.hub.as_ref().map(|l| l.listen)),
		(":dashboard", cfg.dashboard.as_ref().map(|l| l.listen)),
		(":metrics", cfg.metrics.as_ref().map(|l| l.listen)),
	] {
		if let Some(addr) = addr {
			view.entries.push(Entry {
				name: name.into(),
				kind: &name[1..],
				listen: addr.to_string(),
				domain: None,
				via: vec![],
			});
		}
	}
	for (name, exit) in cfg.names.iter().zip(&cfg.upstreams) {
		if let Some((host, _)) = exit.first_hop()?
			&& host.parse::<IpAddr>().is_err()
		{
			view.dns = None;
		}
		let kind = match exit {
			Upstream::Direct => "direct",
			Upstream::Ssh(s) => {
				for rule in &s.reverse {
					view.entries.push(Entry {
						name: reverse_name(name, rule.listen),
						kind: "reverse",
						listen: rule.listen.to_string(),
						domain: None,
						via: vec![name.clone(), rule.target.clone()],
					});
				}
				"ssh"
			}
			Upstream::Vless(_) => "vless",
			Upstream::Http(_) => "http",
			Upstream::Https(_) => "https",
			Upstream::Socks5(_) => "socks5",
		};
		view.exits.push((name.clone(), kind));
	}
	Ok(view)
}

pub fn describe(value: &Value) -> Result<Layout> {
	layout(&config::parse(value)?)
}

pub use crate::telegram_web::access::{WebAccess, WebKey};

pub fn telegram_web_access(doc: &Value) -> Result<Vec<WebAccess>> {
	Ok(describe(doc)?.web_inputs)
}

/// Все записи профиля для интерфейса. Занятость портов проверяется среди включённых входов.
pub fn describe_profile(doc: &Value, disabled: &[String]) -> Result<Layout> {
	if disabled.is_empty() {
		return describe(doc);
	}
	Ok(profile(doc.clone(), disabled, false)?.0)
}

pub fn active_listeners(doc: Value, disabled: &[String]) -> Result<Option<Value>> {
	filter_listeners(doc, disabled, false)
}

pub(crate) fn filter_listeners(
	doc: Value,
	disabled: &[String],
	keep_agent: bool,
) -> Result<Option<Value>> {
	Ok(profile(doc, disabled, keep_agent)?.1)
}

fn profile(
	mut doc: Value,
	disabled: &[String],
	keep_agent: bool,
) -> Result<(Layout, Option<Value>)> {
	if disabled.is_empty() {
		return Ok((describe(&doc)?, Some(doc)));
	}
	let cfg = config::decode(&doc)?;
	cfg.validate_entries()?;
	let layout = layout(&cfg)?;
	let off = |name: &str| disabled.iter().any(|id| id == name);
	if !keep_agent && layout.entries.iter().all(|l| off(&l.name)) {
		return Ok((layout, None));
	}

	for key in Config::short_form_keys() {
		if let Some(item) = doc.get(key)
			&& off(item.get("name").and_then(Value::as_str).unwrap_or(key))
		{
			doc.remove(key);
		}
	}
	if off(":hub")
		&& let Some(management) = doc.get_mut("management")
	{
		management.remove("hub");
		if management.get("agent").is_none() {
			doc.remove("management");
		}
	}
	for name in [":metrics", ":dashboard"] {
		if off(name) {
			doc.remove(&name[1..]);
		}
	}
	for key in ["tunnels", "listeners"] {
		if let Some(items) = doc.get_mut(key).and_then(Value::as_sequence_mut) {
			// Закрепляем имена до фильтрации, чтобы не сдвигались номера остальных туннелей.
			if key == "tunnels" {
				for (i, tunnel) in items.iter_mut().enumerate() {
					if let Some(mapping) = tunnel.as_mapping_mut()
						&& !mapping.contains_key("name")
					{
						mapping.insert("name", Value::String(Config::tunnel_name(i)));
					}
				}
			}
			items.retain(|v| !v.get("name").and_then(Value::as_str).is_some_and(off));
		}
	}
	if let Some(items) = doc.get_mut("upstreams").and_then(Value::as_sequence_mut) {
		for (upstream, (name, _)) in items.iter_mut().zip(&layout.exits) {
			if let Some(rules) = upstream.get_mut("reverse").and_then(Value::as_sequence_mut) {
				rules.retain(|rule| {
					!rule
						.get("listen")
						.and_then(Value::as_str)
						.and_then(|s| s.parse().ok())
						.is_some_and(|addr| off(&reverse_name(name, addr)))
				});
			}
		}
	}
	if layout
		.entries
		.iter()
		.any(|l| l.kind == "mirror" && off(&l.name))
	{
		doc.remove("cache");
	}
	config::parse(&doc)?;
	Ok((layout, Some(doc)))
}

pub fn validate(value: &Value) -> Result<()> {
	let mut cfg = config::parse(value)?;
	cfg.management.check_profiles()?;
	if cfg.telegram.is_some() {
		crate::telegram::Info::new(&cfg)?;
	}
	crate::prepare(&mut cfg)?;
	Ok(())
}

fn diagnostic_failure(error: &anyhow::Error) -> String {
	error
		.downcast_ref::<crate::meeting::Error>()
		.map(ToString::to_string)
		.unwrap_or_else(|| "unavailable".into())
}

// Не раскрываем сообщения об ошибках от внешнего сервера в журнале интерфейса.
pub async fn diagnose(value: &Value) -> Result<Vec<String>> {
	let mut cfg = config::parse(value)?;
	cfg.management.check_profiles()?;
	cfg.check_meetings()?;
	runtime::disable_forwards(&mut cfg);
	let net = crate::prepare(&mut cfg)?;
	let results = net.probes(&url::Url::parse(DEFAULT_URL)?).await?;
	let (labels, routes) = net.describe_checks(&results);
	let mut lines = Vec::new();
	for binding in &cfg.listeners {
		if let Input::TurnUdp(local) = &binding.kind {
			let status = match local.check().await {
				Ok(()) => "OK".to_owned(),
				Err(error) => diagnostic_failure(&error),
			};
			lines.push(format!("{} · TURN {status}", binding.route.name));
		}
	}
	for (label, probe) in labels.into_iter().zip(results) {
		let status = probe
			.response
			.map(|s| format!("HTTP {s}"))
			.unwrap_or_else(|e| diagnostic_failure(&e));
		lines.push(format!("{label} · {status}"));
	}
	for (name, route) in routes {
		lines.push(format!(
			"{name} → {}",
			route.as_deref().unwrap_or("unavailable")
		));
	}
	Ok(lines)
}

pub struct Engine {
	control: Control,
	worker: JoinHandle<Result<()>>,
	stop: oneshot::Sender<bool>,
	history: Arc<History>,
	_sampler: tokio_util::task::AbortOnDropHandle<()>,
}

impl Engine {
	pub async fn start(document: Value) -> Result<Self> {
		Self::start_with(document, false, None).await
	}

	pub async fn start_with(document: Value, temporary: bool, base: Option<Value>) -> Result<Self> {
		let bot = if document.get("telegram").is_some_and(|v| !v.is_null()) {
			let source = base
				.as_ref()
				.filter(|v| temporary && v.get("telegram") == document.get("telegram"))
				.unwrap_or(&document);
			Some(runtime::Management::prepare(&mut config::parse(source)?)?)
		} else {
			None
		};
		let (control, mut server) = Supervisor::start_with(document, None, temporary, base).await?;
		if let Some(bot) = bot {
			server.attach(bot);
		}
		let (stop, rx) = oneshot::channel();
		let history = Arc::new(History::default());
		let sampler = dashboard::sampler(
			control.current().context("stopped")?.net.metrics.clone(),
			history.clone(),
			dashboard::day(),
		);
		let worker = tokio::spawn(server.run(async { rx.await.unwrap_or(false) }));
		Ok(Self {
			control,
			worker,
			stop,
			history,
			_sampler: sampler,
		})
	}

	pub fn is_finished(&self) -> bool {
		self.worker.is_finished()
	}
	pub fn generation(&self) -> Option<u64> {
		self.control.current().map(|v| v.generation)
	}
	pub fn temporary(&self) -> bool {
		self.control.current().is_some_and(|v| v.temporary)
	}
	pub fn current(&self) -> Option<Arc<Value>> {
		self.control.current().map(|v| v.document.clone())
	}
	pub fn same_management(&self, value: &Value) -> bool {
		self.control.same_management(value)
	}

	pub async fn apply(&self, document: Value, temporary: bool) -> Result<()> {
		ensure!(
			self.same_management(&document),
			"Telegram settings require a restart"
		);
		let command = if temporary {
			Command::Apply {
				document,
				trial: None,
			}
		} else {
			Command::Configure(document)
		};
		let result = self.control.submit(self.generation(), command)?.await?;
		ensure!(result == Outcome::Applied, "{result}");
		Ok(())
	}
	pub fn stats(&self) -> Option<Snapshot> {
		let v = self.control.current()?;
		let cache = v.cache.as_ref().and_then(|c| c.upgrade());
		Some(metrics::snapshot(&v.net, cache.as_deref()))
	}
	pub fn certificates(&self) -> Vec<Certificate> {
		self.control
			.current()
			.map(|view| view.certificates.snapshot())
			.unwrap_or_default()
	}

	pub fn history(&self) -> Arc<History> {
		self.history.clone()
	}

	pub async fn address(&self, generation: u64, index: usize) -> Result<(IpAddr, u128)> {
		let view = self.control.current().context("stopped")?;
		ensure!(
			view.generation == generation && index < view.net.upstream_stats().count(),
			"stale upstream"
		);
		let net = view.net.subset(
			&[index],
			view.net.shutdown.clone(),
			view.net.metrics.clone(),
		);
		let start = std::time::Instant::now();
		let request = async {
			let url = url::Url::parse("https://api64.ipify.org/")?;
			let conn = net.smart_https(&url).await?;
			let req = hyper::Request::get("/")
				.header("Host", "api64.ipify.org")
				.header("Connection", "close")
				.body(axum::body::Body::empty())?;
			let res = crate::net::exchange(conn, req).await?;
			ensure!(
				res.status() == 200,
				"IP service returned HTTP {}",
				res.status()
			);
			let raw = axum::body::to_bytes(axum::body::Body::new(res.into_body()), 128).await?;
			Ok::<_, anyhow::Error>(std::str::from_utf8(&raw)?.trim().parse::<IpAddr>()?)
		};
		let ip = tokio::time::timeout(std::time::Duration::from_secs(30), request).await??;
		Ok((ip, start.elapsed().as_millis()))
	}

	pub fn recover(&self) {
		self.control.recover();
	}

	pub fn reconnect(&self, generation: u64, index: usize) -> Result<()> {
		let v = self.control.current().context("stopped")?;
		ensure!(generation == v.generation, "stale upstream");
		v.net.reconnect_ssh(index)
	}
	pub async fn clear_cache(&self) -> Result<usize> {
		let _guard = self.control.cache_guard()?;
		let cache = self
			.control
			.current()
			.and_then(|v| v.cache.as_ref()?.upgrade())
			.context("cache disabled")?;
		cache.clear().await
	}
	pub async fn stop(self) -> Result<()> {
		let _ = self.stop.send(true);
		self.worker.await?
	}
}

pub async fn clear_cache(value: &Value) -> Result<usize> {
	let cfg = config::parse(value)?;
	let cache = cfg.cache.filter(|c| c.enabled).context("cache disabled")?;
	crate::cache::Cache::open(cache)?.clear().await
}

#[cfg(test)]
mod tests {
	use super::*;
	use tokio::net::{TcpListener, TcpStream};

	#[tokio::test]
	async fn apply_reports_bind_and_recovery_without_configuration_secrets() -> Result<()> {
		let _guard = crate::ssh::tests::PORT_REBIND.read().await;
		let occupied = TcpListener::bind("127.0.0.1:0").await?;
		let busy = occupied.local_addr()?;
		let addr = TcpListener::bind("127.0.0.1:0").await?.local_addr()?;
		let base = document(&format!(
			"socks: {{listen: '{addr}'}}\nupstreams: [{{type: direct}}]"
		))?;
		let candidate = document(&format!(
			"http: {{listen: '{busy}', auth: {{username: u, password: SECRET}}}}\nupstreams: [{{type: direct}}]"
		))?;
		let engine = Engine::start(base.clone()).await?;
		for temporary in [true, false] {
			let error = engine
				.apply(candidate.clone(), temporary)
				.await
				.unwrap_err();
			let text = format!("{error:#}");
			assert!(text.contains(&busy.to_string()) && text.contains("уже занят"));
			assert!(text.contains("восстановлены") && !text.contains("SECRET"));
			assert_eq!(engine.current().as_deref(), Some(&base));
			TcpStream::connect(addr).await?;
		}
		let invalid = document("http: {listen: SECRET}")?;
		let error = engine.apply(invalid, true).await.unwrap_err();
		assert!(error.to_string().contains("не изменены"));
		assert!(!format!("{error:#}").contains("SECRET"));
		engine.stop().await
	}

	#[test]
	fn disabled_entries_do_not_reserve_ports_or_acme_names() -> Result<()> {
		let base = "http: {name: main, listen: '127.0.0.1:443', tls: {mode: auto, domain: shared.example.org}}
listeners:
  - {name: spare, type: https, listen: '127.0.0.1:443', tls: {mode: auto, domain: shared.example.org}}
upstreams: [{type: direct}]";
		for text in [
			base.to_string(),
			base.replace(
				"type: https, listen: '127.0.0.1:443'",
				"type: https, listen: '127.0.0.1:8443'",
			),
			base.replace(
				"http: {name: main, listen: '127.0.0.1:443', tls: {mode: auto, domain: shared.example.org}}",
				"socks: {name: main, listen: '127.0.0.1:443'}",
			),
		] {
			let doc = document(&text)?;
			assert!(describe_profile(&doc, &[]).is_err());
			assert!(active_listeners(doc.clone(), &[]).is_err());
			for disabled in ["main", "spare"] {
				let off = [disabled.into()];
				let full = describe_profile(&doc, &off)?;
				assert_eq!(full.entries.len(), 2);
				assert_eq!(
					full.entries[1].domain.as_deref(),
					Some("shared.example.org")
				);
				let active = active_listeners(doc.clone(), &off)?.unwrap();
				let view = describe(&active)?;
				assert_eq!(view.entries.len(), 1);
				assert_ne!(view.entries[0].name, disabled);
			}
			assert!(active_listeners(doc, &["main".into(), "spare".into()])?.is_none());
		}
		Ok(())
	}

	#[test]
	fn disabled_names_apply_to_aliases_listeners_and_individual_forwards() -> Result<()> {
		let original = document(
			r#"
socks: {name: local, listen: '127.0.0.1:1080'}
dashboard: {listen: '127.0.0.1:9091'}
listeners:
  - {name: dashboard, type: http, listen: '127.0.0.1:3128'}
  - {name: packages, type: mirror, listen: '127.0.0.1:8000', publicUrl: 'http://127.0.0.1:8000', auth: {enabled: false}}
cache: {enabled: true, ttl: 30s}
upstreams:
  - name: office
    type: ssh
    host: relay.test
    username: me
    agent: true
    reverse:
      - {listen: '127.0.0.1:8081', target: '127.0.0.1:81'}
      - {listen: '127.0.0.1:8082', target: '127.0.0.1:82'}
"#,
		)?;
		let disabled = ["local", ":dashboard", "packages", "reverse:office:8081"].map(String::from);
		let doc = active_listeners(original.clone(), &disabled)?.unwrap();
		assert!(doc.get("cache").is_none());
		let layout = describe(&doc)?;
		let names = layout
			.entries
			.iter()
			.map(|l| l.name.as_str())
			.collect::<Vec<_>>();
		assert_eq!(names, ["dashboard", "reverse:office:8082"]);
		assert_eq!(active_listeners(original.clone(), &[])?, Some(original));
		Ok(())
	}

	#[tokio::test]
	async fn desktop_reads_certificates_and_history_without_a_dashboard() -> Result<()> {
		use base64::{Engine as _, engine::general_purpose::STANDARD};
		use std::time::Duration;
		let dir = tempfile::tempdir()?;
		let secret = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519)?;
		let cert =
			rcgen::CertificateParams::new(vec!["desktop.test".into()])?.self_signed(&secret)?;
		let pem = |name: &str, label: &str, data: &[u8]| -> Result<String> {
			let path = dir.path().join(name);
			std::fs::write(
				&path,
				format!(
					"-----BEGIN {label}-----\n{}\n-----END {label}-----\n",
					STANDARD.encode(data)
				),
			)?;
			Ok(path.to_string_lossy().into_owned())
		};
		let crt = pem("chain.pem", "CERTIFICATE", cert.der().as_ref())?;
		let key = pem("priv.pem", "PRIVATE KEY", &secret.serialize_der())?;
		let addr = TcpListener::bind("127.0.0.1:0").await?.local_addr()?;
		let config = document(&format!(
			"listeners: [{{name: local, type: https, listen: '{addr}', tls: {{mode: manual, cert: '{crt}', key: '{key}'}}}}]\nupstreams: [{{type: direct}}]"
		))?;
		let engine = Engine::start(config).await?;
		let timeline = engine.history();
		tokio::time::timeout(Duration::from_secs(8), async {
			loop {
				if !engine.certificates().is_empty() && !timeline.samples(86400).is_empty() {
					break;
				}
				tokio::time::sleep(Duration::from_millis(25)).await;
			}
		})
		.await?;
		let certs = engine.certificates();
		assert_eq!(certs.len(), 1);
		assert_eq!(certs[0].listener, "local");
		assert_eq!(certs[0].source, "PEM");
		assert!(certs[0].days_left.is_some_and(|d| d > 0));
		let config = document(&format!(
			"http: {{listen: '{addr}'}}\nupstreams: [{{type: direct}}]"
		))?;
		engine.apply(config, true).await?;
		assert!(engine.certificates().is_empty());
		assert!(Arc::ptr_eq(&timeline, &engine.history()));
		engine.stop().await
	}

	#[tokio::test]
	async fn managed_instance_can_reconfigure_without_a_bot() -> Result<()> {
		let first = TcpListener::bind("127.0.0.1:0").await?;
		let second = TcpListener::bind("127.0.0.1:0").await?;
		let (a, b) = (first.local_addr()?, second.local_addr()?);
		let config = |listen| {
			document(&format!(
				"http: {{listen: '{listen}'}}\nupstreams: [{{type: direct}}]"
			))
		};
		let base = config(a)?;
		validate(&base)?;
		let layout = describe(&base)?;
		assert_eq!(layout.http, Some(a));
		assert_eq!(layout.entries[0].via, vec!["1"]);
		assert_eq!(layout.exits[0].1, "direct");
		drop(first);
		let engine = Engine::start(base.clone()).await?;
		let version = engine.generation().unwrap();
		assert!(!engine.is_finished());
		assert!(engine.apply(config(b)?, true).await.is_err());
		assert!(TcpStream::connect(a).await.is_ok());
		drop(second);
		engine.apply(config(b)?, true).await?;
		assert!(engine.temporary());
		assert!(TcpStream::connect(b).await.is_ok());
		assert_eq!(engine.stats().unwrap().listeners[0].listen, b.to_string());
		assert!(engine.history().current().at_ms > 0);
		assert!(engine.certificates().is_empty());
		assert!(engine.reconnect(version, 0).is_err());
		assert!(engine.address(version, 0).await.is_err());
		assert!(engine.clear_cache().await.is_err());
		engine.apply(base.clone(), false).await?;
		assert!(!engine.temporary());
		assert_eq!(*engine.current().unwrap(), base);
		engine.stop().await?;
		assert!(TcpStream::connect(a).await.is_err());
		Ok(())
	}

	#[test]
	fn local_system_settings_reject_a_resolver_loop() -> Result<()> {
		let test = |dns: &str, proxy: &str| {
			let doc = document(&format!(
				"dns: {{mode: {dns}}}\nsmartDns: {{plain: {{listen: '127.0.0.1:53'}}}}\nupstreams: [{{type: socks5, address: '{proxy}'}}]"
			))?;
			describe(&doc)
		};
		let loopback = "127.0.0.1:1080";
		assert!(test("auto", loopback)?.dns.is_some());
		assert!(test("system", loopback)?.dns.is_none());
		assert!(test("auto", "proxy.example:1080")?.dns.is_none());
		let via = |upstream, relay| {
			describe(&document(&format!(
				"smartDns: {{plain: {{listen: '127.0.0.1:53'}}}}\nupstreams: [{{type: socks5, address: '{upstream}', httpsRelay: {{address: 'edge.invalid:443'{relay}}}}}]"
			))?)
		};
		assert!(via(loopback, "")?.dns.is_none());
		assert!(
			via("proxy.invalid:1080", ", ip: '192.0.2.1'")?
				.dns
				.is_some()
		);
		Ok(())
	}

	#[tokio::test]
	async fn telegram_route_changes_only_with_persistent_configuration() -> Result<()> {
		use tokio::time::{Duration, timeout};
		let _guard = crate::ssh::tests::PORT_REBIND.read().await;
		let first = TcpListener::bind("127.0.0.1:0").await?;
		let second = TcpListener::bind("127.0.0.1:0").await?;
		let local = TcpListener::bind("127.0.0.1:0").await?.local_addr()?;
		let cfg = |addr| {
			document(&format!(
				"telegram: {{token: '123:fixture', admins: [17], via: [relay]}}\nupstreams: [{{type: http, name: relay,address: '{addr}'}}]\nsocks: {{listen: '{local}'}}"
			))
		};
		// HTTP-заглушки останавливают CONNECT до отправки токена. Внешней сети не требуется.
		let a = cfg(first.local_addr()?)?;
		let b = cfg(second.local_addr()?)?;
		let engine = Engine::start(a).await?;
		let (_socket, _) = timeout(Duration::from_secs(3), first.accept()).await??;
		engine.apply(b.clone(), true).await?;
		assert!(
			timeout(Duration::from_millis(100), second.accept())
				.await
				.is_err()
		);
		engine.apply(b.clone(), false).await?;
		assert_eq!(engine.current().as_deref(), Some(&b));
		let (_next, _) = timeout(Duration::from_secs(3), second.accept()).await??;
		engine.stop().await
	}

	#[tokio::test]
	async fn trial_started_before_base_is_running() -> Result<()> {
		use tokio::io::{AsyncReadExt, AsyncWriteExt};
		let _guard = crate::ssh::tests::PORT_REBIND.read().await;
		let port = TcpListener::bind("127.0.0.1:0").await?.local_addr()?;
		let trial = document(&format!("dashboard: {{listen: '{port}'}}"))?;
		let base = document(&format!(
			"socks: {{listen: '{port}'}}\nupstreams: [{{type: direct}}]"
		))?;
		let engine = Engine::start_with(trial.clone(), true, Some(base.clone())).await?;
		assert!(engine.temporary());
		let mut socket = TcpStream::connect(port).await?;
		socket
			.write_all(b"GET /stats.json HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
			.await?;
		let mut response = String::new();
		socket.read_to_string(&mut response).await?;
		let stats: serde_json::Value =
			serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1)?;
		assert_eq!(stats["temporary"], true);
		assert_eq!(engine.control.change(None).await?, Outcome::Applied);
		assert_eq!(engine.current().as_deref(), Some(&base));
		assert!(!engine.temporary());
		engine.stop().await
	}
}
