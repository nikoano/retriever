use super::*;
use crate::{
	metrics,
	net::doctor::Probe,
	runtime::{Command, Failure, Outcome, Supervisor},
};
use tokio::{
	io::{AsyncReadExt, AsyncWriteExt},
	net::{TcpListener, TcpStream},
};
use tokio_socks::tcp::Socks5Stream;

async fn exchange(client: &mut TcpStream, server: &mut TcpStream) -> Result<()> {
	client.write_all(b"ping").await?;
	assert_eq!(server.read_u32().await?, u32::from_be_bytes(*b"ping"));
	server.write_all(b"pong").await?;
	assert_eq!(client.read_u32().await?, u32::from_be_bytes(*b"pong"));
	Ok(())
}

#[tokio::test]
async fn reload_and_rollback_preserve_the_other_ssh_channel() -> Result<()> {
	timeout(Duration::from_secs(20), exercise()).await?
}

async fn exercise() -> Result<()> {
	let _guard = PORT_REBIND.read().await;
	let dir = tempfile::tempdir()?;
	for name in ["host", "user"] {
		crate::ssh::tests::keypair(&dir.path().join(name))?;
	}
	let key = std::fs::read_to_string(dir.path().join("host.pub"))?;
	let path = dir.path().display();
	let (a, _stable) = crate::ssh::tests::reserve_tcp()?;
	let (b, _initial) = crate::ssh::tests::reserve_tcp()?;
	let (c, _replacement) = crate::ssh::tests::reserve_tcp()?;
	let (ssh, _ssh) = crate::ssh::tests::reserve_tcp()?;
	let (dash, _dashboard) = crate::ssh::tests::reserve_tcp()?;
	let busy = TcpListener::bind("127.0.0.1:0").await?;
	let target = TcpListener::bind("127.0.0.1:0").await?;
	let doc = |addr| {
		wizard::parse(&format!(
			r#"
telegram: {{token: "12:fixture", admins: [17], via: [relay]}}
upstreams:
  - {{name: relay, type: ssh, host: 127.0.0.1, port: {}, username: test, privateKey: "{path}/user", serverHostKey: "{}"}}
  - {{name: other, type: direct}}
listeners:
  - {{name: stable, type: socks5, listen: "{a}", via: [relay]}}
  - {{name: changing, type: socks5, listen: "{addr}", via: [other]}}
server: {{listen: "{ssh}", username: test, hostKey: "{path}/host", authorizedKeys: "{path}/user.pub"}}
dashboard: {{listen: "{dash}"}}
"#,
			ssh.port(),
			key.trim()
		))
	};
	let initial = doc(b)?;
	let health = crate::reverse_health::address(&config::parse(&initial)?)?;
	let (control, server) = Supervisor::new(initial.clone(), health).await?;
	let (tx, rx) = tokio::sync::oneshot::channel::<bool>();
	let worker = tokio::spawn(server.run(async { rx.await.unwrap_or(false) }));
	let mut client = Socks5Stream::connect(a, target.local_addr()?)
		.await?
		.into_inner();
	let (mut endpoint, _) = target.accept().await?;
	exchange(&mut client, &mut endpoint).await?;
	let snapshot = || metrics::snapshot(&control.current().unwrap().net, None);
	let session = || snapshot().upstreams[0].ssh.as_ref().unwrap().sessions[0].id;
	let id = session();
	let mut events = control.notifications();
	let rev = control.current().map(|v| v.generation);
	assert_eq!(
		control
			.submit(
				rev,
				Command::Apply {
					document: doc(c)?,
					trial: Some((17, Duration::from_secs(1)))
				}
			)?
			.await?,
		Outcome::Applied
	);
	exchange(&mut client, &mut endpoint).await?;
	assert_eq!(session(), id);
	assert!(TcpStream::connect(b).await.is_err());
	TcpStream::connect(c).await?;
	let stats = snapshot();
	let stable = stats.listeners.iter().find(|l| l.name == "stable").unwrap();
	assert_eq!(stable.traffic.active, 1);
	assert_eq!(stable.traffic.total, 1);
	assert!(stable.traffic.rx >= 8 && stable.traffic.tx >= 8);
	assert_eq!(events.recv().await?, (17, Outcome::RolledBack));
	assert_eq!(session(), id);
	assert!(TcpStream::connect(c).await.is_err());
	TcpStream::connect(b).await?;
	exchange(&mut client, &mut endpoint).await?;
	let failed = control.change(Some(doc(busy.local_addr()?)?)).await?;
	assert!(matches!(failed, Outcome::Restored(_)));
	assert!(failed.to_string().contains(&busy.local_addr()?.to_string()));
	assert_eq!(session(), id);
	crate::health(config::parse(&initial)?).await?;
	exchange(&mut client, &mut endpoint).await?;
	let (mut bot, mock) = setup()?;
	bot.control = Some(control.clone());
	let bot = Arc::new(bot);
	let mut dialogs = HashMap::new();
	bot.update(&press(&bot, 17, "listeners"), &mut dialogs)
		.await?;
	assert!(last_text(&mock).contains("stable") && last_text(&mock).contains("relay"));
	bot.update(&press(&bot, 17, "upstreams"), &mut dialogs)
		.await?;
	assert!(last_text(&mock).contains("relay") && last_text(&mock).contains("other"));
	tx.send(false).unwrap();
	worker.await??;
	Ok(())
}

#[test]
fn doctor_evaluates_only_matching_routes_in_order() -> Result<()> {
	let doc = wizard::parse(
		r#"
upstreams:
  - {name: dead, type: direct}
  - {name: live, type: direct}
listeners:
  - {name: one, type: socks5, listen: '127.0.0.1:1111', via: [dead]}
  - {name: two, type: http, listen: '127.0.0.1:2222', via: [dead,live]}
  - {name: three, type: mirror, listen: '127.0.0.1:3333', via: [live], publicUrl: 'http://127.0.0.1:3333', auth: {enabled: false}}
"#,
	)?;
	let mut cfg = config::parse(&doc)?;
	let network = crate::prepare(&mut cfg)?;
	let reports = [503, 401, 502].map(|s| Probe {
		kind: "direct",
		response: Ok(hyper::StatusCode::from_u16(s).unwrap()),
	});
	let (labels, paths) = network.describe_checks(&reports);
	assert_eq!(labels, ["dead (proxy)", "live (proxy)", "live (mirror)"]);
	assert_eq!(
		paths,
		[
			("one".into(), None),
			("two".into(), Some("live".into())),
			("three".into(), None)
		]
	);
	Ok(())
}

#[test]
fn control_transport_rejects_bad_names_and_conflicting_selection() -> Result<()> {
	for extra in [
		"via: []",
		"via: [foo]",
		"via: [1,1]",
		"via: [relay]\n  transport: direct",
	] {
		let yaml = format!(
			"telegram:\n  token: '123:SECRET'\n  admins: [17]\n  {extra}\nupstreams: [{{name: relay, type: direct}}]\nsocks: {{listen: '127.0.0.1:1234'}}"
		);
		assert!(
			config::parse(&wizard::parse(&yaml)?)
				.and_then(|cfg| Info::new(&cfg))
				.is_err()
		);
	}
	Ok(())
}

#[tokio::test]
async fn explicit_defaults_keep_live_socks_but_route_changes_disconnect() -> Result<()> {
	let _guard = PORT_REBIND.read().await;
	timeout(Duration::from_secs(10), async {
		let target = TcpListener::bind("127.0.0.1:0").await?;
		let (addr, _reserved) = crate::ssh::tests::reserve_tcp()?;
		let document = |extra| {
			wizard::parse(&format!(
				"telegram: {{token: '12:fixture', admins: [17]}}\nupstreams: [{{type: direct, name: a}}, {{type: direct, name: b}}]\nsocks: {{listen: '{addr}'{extra}}}"
			))
		};
		let initial = document("")?;
		let health = crate::reverse_health::address(&config::parse(&initial)?)?;
		let (control, server) = Supervisor::new(initial, health).await?;
		let (tx, rx) = tokio::sync::oneshot::channel::<bool>();
		let worker = tokio::spawn(server.run(async { rx.await.unwrap_or(false) }));
		let mut client = Socks5Stream::connect(addr, target.local_addr()?).await?.into_inner();
		let (mut endpoint, _) = target.accept().await?;
		exchange(&mut client, &mut endpoint).await?;
		for extra in [", udp: false", ", via: [a, b], tls: {mode: off}"] {
			assert_eq!(control.change(Some(document(extra)?)).await?, Outcome::Applied);
			exchange(&mut client, &mut endpoint).await?;
		}
		assert_eq!(control.change(Some(document(", via: [b, a]")?)).await?, Outcome::Applied);
		assert_eq!(client.read(&mut [0]).await?, 0);
		tx.send(false).unwrap();
		worker.await??;
		Ok(())
	}).await?
}

#[tokio::test]
async fn temporary_bot_cannot_access_another_profiles_base() -> Result<()> {
	let _guard = PORT_REBIND.read().await;
	let (local, _reserved) = crate::ssh::tests::reserve_tcp()?;
	let doc = |admin| {
		wizard::parse(&format!(
			"telegram: {{token: '123:fixture', admins: [{admin}], transport: direct}}\nupstreams: [{{type: direct}}]\nsocks: {{listen: '{local}'}}"
		))
	};
	for old in [None, Some(doc(18)?)] {
		let current = doc(17)?;
		let (control, server) = Supervisor::start_with(current.clone(), None, true, old).await?;
		let (term, stop) = tokio::sync::oneshot::channel::<bool>();
		let task = tokio::spawn(server.run(async { stop.await.unwrap_or(false) }));
		let (mut bot, _) = setup()?;
		bot.control = Some(control.clone());
		let mut dialog = Dialog::default();
		assert!(control.base().is_none());
		for stale in ["draft-base", "config-base", "config-restore"] {
			let page = bot.edit(&mut dialog, stale)?;
			assert!(dialog.pending.is_none() && dialog.wizard.is_none());
			assert!(page.rows.iter().flatten().all(|(_, key)| !matches!(
				key.as_str(),
				"draft-base" | "config-base" | "config-restore"
			)));
		}
		assert_eq!(
			control.change(None).await?,
			Outcome::Invalid(Failure::Config)
		);
		let revision = control.current().map(|v| v.generation);
		assert_eq!(
			control
				.submit(revision, Command::Configure(doc(18)?))?
				.await?,
			Outcome::Invalid(Failure::Config)
		);
		assert!(control.base().is_none());
		assert_eq!(
			control
				.submit(revision, Command::Configure(current.clone()))?
				.await?,
			Outcome::Applied
		);
		assert_eq!(control.base().as_deref(), Some(&current));
		term.send(false).unwrap();
		task.await??;
	}
	Ok(())
}
