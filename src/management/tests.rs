use super::*;
use crate::{
	engine::{Engine, document},
	runtime::{Outcome, Supervisor},
};
use anyhow::Context;
use axum::body::Body;
use hyper::{Request, StatusCode, header};
use std::sync::Arc;
use tokio::{
	net::TcpListener,
	time::{sleep, timeout},
};

const KEY: &str = "a-unique-client-token-0123456789";

fn config_with(fields: &str) -> Result<config::Config> {
	config::parse(&document(&format!(
		"socks: {{listen: '127.0.0.1:9700'}}\nupstreams: [{{name: local, type: direct}}]\nmanagement:\n{fields}"
	))?)
}

#[test]
fn agent_profiles_are_checked_with_the_inherited_hub() -> Result<()> {
	let check = |listener: &str| {
		config_with(&format!(
			r#"
  hub: {{listen: '127.0.0.1:9200', clients: [{{name: branch, token: branch-{KEY}}}]}}
  agent:
    url: 'https://hub.example.org'
    token: '{KEY}'
    role: admin
    profiles:
      backup:
        upstreams: [{{type: direct}}]
        {listener}
"#
		))
	};
	check("dashboard: {listen: '0.0.0.0:9091', auth: {password: fixture}}")?;
	for invalid in [
		"dashboard: {listen: '0.0.0.0:9091'}",
		"socks: {listen: '127.0.0.1:9200'}",
	] {
		assert!(check(invalid).is_err(), "{invalid}");
	}
	Ok(())
}

#[test]
fn management_is_optional_and_credentials_are_scoped() -> Result<()> {
	let basic = config::parse(&document(config::SAMPLE)?)?;
	assert!(basic.management.hub.is_none() && basic.management.agent.is_none());
	let hub =
		format!("  hub: {{listen: '127.0.0.1:9200', clients: [{{name: one, token: {KEY}}}]}}");
	let full = config_with(&format!(
		"{hub}\n  agent: {{url: 'https://other.example.com', token: other-{KEY}, via: [local], wakeSsh: false}}"
	))?;
	let agent = full.management.agent.unwrap();
	assert_eq!(agent.interval, Duration::from_secs(60));
	assert_eq!(agent.idle_interval, Duration::from_secs(600));
	assert!(!agent.wake_ssh);
	let hub_only = document(&format!("management:\n{hub}"))?;
	let parsed = config::parse(&hub_only)?;
	assert_eq!(
		parsed.local_listeners(),
		["127.0.0.1:9200".parse::<SocketAddr>()?]
	);
	assert_eq!(crate::engine::describe(&hub_only)?.entries[0].name, ":hub");
	assert!(crate::engine::active_listeners(hub_only, &[":hub".into()])?.is_none());
	for bad in [
		"listen: '0.0.0.0:9200'",
		"listen: '127.0.0.1:9700'",
		"listen: '127.0.0.1:0'",
	] {
		assert!(
			config_with(&hub.replace("listen: '127.0.0.1:9200'", bad)).is_err(),
			"{bad}"
		);
	}
	for replacement in ["name: local", "name: 'bad space'", "name: '..'"] {
		assert!(config_with(&hub.replace("name: one", replacement)).is_err());
	}
	for other in [
		format!("name: ONE, token: other-{KEY}"),
		format!("name: two, token: {KEY}"),
	] {
		assert!(config_with(&hub.replace("}]}", &format!("}}, {{{other}}}]}}"))).is_err());
	}
	assert!(config_with(&hub.replace(KEY, "invalid")).is_err());
	assert!(config_with(&format!("{hub}\ndashboard: {{listen: '0.0.0.0:9091'}}")).is_err());
	assert!(
		config_with(&format!(
			"{hub}\ndashboard: {{listen: '0.0.0.0:9091', auth: {{password: board}}}}"
		))
		.is_ok()
	);
	for url in [
		"http://hub.example.org",
		"https://user@example.com",
		"https://hub.example.org/a",
		"https://hub.example.org/?query",
		"https://hub.example.org/#secret",
	] {
		assert!(config_with(&format!("  agent: {{url: '{url}', token: {KEY}}}")).is_err());
	}
	for arg in [
		"interval: 0s",
		"idleInterval: 30s",
		"interval: 1500ms",
		"idleInterval: 25h",
		"via: []",
		"via: [missing]",
		"via: [local, local]",
		"allowControl: true",
		"caFile: /missing.pem",
	] {
		assert!(
			config_with(&format!(
				"  agent: {{url: 'https://hub.example.org', token: {KEY}, {arg}}}"
			))
			.is_err(),
			"{arg}"
		);
	}
	Ok(())
}

async fn send(
	hub: &Arc<Hub>,
	method: &str,
	path: &str,
	auth: &[&str],
	bytes: Vec<u8>,
) -> Result<StatusCode> {
	let (client, server) = tokio::io::duplex(8192);
	let state = hub.clone();
	tokio::spawn(async move {
		let handler = hyper::service::service_fn(move |req| {
			let h = state.clone();
			async move { Ok::<_, std::convert::Infallible>(h.serve(req).await) }
		});
		let _ = hyper::server::conn::http1::Builder::new()
			.serve_connection(hyper_util::rt::TokioIo::new(server), handler)
			.await;
	});
	let mut request = Request::builder()
		.method(method)
		.uri(path)
		.header(header::HOST, "local")
		.header(header::CONTENT_TYPE, "application/json");
	for value in auth {
		request = request.header(header::AUTHORIZATION, *value);
	}
	let res = net::exchange(Box::new(client), request.body(Body::from(bytes))?).await?;
	assert_eq!(res.headers()[header::CACHE_CONTROL], "no-store");
	Ok(res.status())
}

#[tokio::test]
async fn hub_binds_reports_to_tokens_and_rejects_stale_frames() -> Result<()> {
	let hub = Hub::fixture(&["one", "two"]);
	let auth = ["Bearer test-only-token-one"];
	let mut report = Report::default();
	report.metrics.totals.tx = 314;
	report.current.at_ms = 7;
	let encode = |r: &Report| serde_json::to_vec(r).unwrap();
	for invalid in [
		vec![],
		vec!["Bearer unknown-fixture-token"],
		vec![auth[0], auth[0]],
		vec!["Basic test-only-token-one"],
	] {
		assert_eq!(
			send(&hub, "POST", REPORT_PATH, &invalid, encode(&report)).await?,
			401
		);
	}
	assert_eq!(
		send(&hub, "POST", "/v1/report?x", &auth, vec![]).await?,
		404
	);
	assert_eq!(send(&hub, "GET", REPORT_PATH, &auth, vec![]).await?, 405);
	let mut injected = serde_json::to_value(&report)?;
	injected["name"] = "two".into();
	assert_eq!(
		send(
			&hub,
			"POST",
			REPORT_PATH,
			&auth,
			serde_json::to_vec(&injected)?
		)
		.await?,
		400
	);
	assert_eq!(
		send(&hub, "POST", REPORT_PATH, &auth, vec![0; MAX_BODY + 1]).await?,
		413
	);
	assert_eq!(hub.instances()[0].state, "never");
	assert_eq!(
		send(&hub, "POST", REPORT_PATH, &auth, encode(&report)).await?,
		204
	);
	let items = hub.instances();
	assert_eq!(items[0].state, "online");
	assert_eq!(items[0].tx, 314);
	assert_eq!(items[1].state, "never");
	assert!(hub.details("two", 3600).is_none());
	let (latest, history) = hub.details("one", 300).unwrap();
	assert_ne!(latest.current.at_ms, 7);
	assert_eq!(history.len(), 1);
	assert_eq!(
		send(&hub, "POST", REPORT_PATH, &auth, encode(&report)).await?,
		409
	);
	report.idle = true;
	report.sequence += 1;
	assert_eq!(
		send(&hub, "POST", REPORT_PATH, &auth, encode(&report)).await?,
		204
	);
	assert_eq!(hub.instances()[0].state, "idle");
	report.stopped = true;
	report.sequence += 1;
	assert_eq!(
		send(&hub, "POST", REPORT_PATH, &auth, encode(&report)).await?,
		204
	);
	assert_eq!(hub.instances()[0].state, "offline");
	let new = Report::default();
	assert_eq!(
		send(&hub, "POST", REPORT_PATH, &auth, encode(&new)).await?,
		204
	);
	assert_eq!(hub.instances()[0].tx, 0);
	report.sequence += 1;
	assert_eq!(
		send(&hub, "POST", REPORT_PATH, &auth, encode(&report)).await?,
		409
	);
	report.version = "unsafe\nmessage".into();
	assert_eq!(
		send(&hub, "POST", REPORT_PATH, &auth, encode(&report)).await?,
		422
	);
	Ok(())
}

#[tokio::test]
async fn explicit_checks_validate_local_files_in_every_agent_profile() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let missing = dir.path().join("missing.pem");
	let missing = missing.display();
	let config = |profile: &str| {
		document(&format!(
			r#"
socks: {{listen: '127.0.0.1:9700'}}
upstreams: [{{type: direct}}]
management:
  agent:
    url: 'https://hub.example.org'
    token: '{KEY}'
    role: admin
    profiles:
      first: {{socks: {{listen: '127.0.0.1:9701'}}, upstreams: [{{type: direct}}]}}
      second: {profile}
"#
		))
	};
	let valid = config("{socks: {listen: '127.0.0.1:9702'}, upstreams: [{type: direct}]}")?;
	crate::check(config::parse(&valid)?, None).await?;
	for profile in [
		format!(
			"{{socks: {{listen: '127.0.0.1:9702'}}, upstreams: [{{type: https, address: 'proxy.example.org:443', caFile: '{missing}'}}]}}"
		),
		format!(
			"{{socks: {{listen: '127.0.0.1:9702'}}, upstreams: [{{type: ssh, host: proxy.example.org, username: user, privateKey: '{missing}', knownHosts: '{missing}'}}]}}"
		),
		format!(
			"{{http: {{listen: '127.0.0.1:9702', tls: {{mode: manual, cert: '{missing}', key: '{missing}'}}}}, upstreams: [{{type: direct}}]}}"
		),
	] {
		let doc = config(&profile)?;
		let error = crate::check(config::parse(&doc)?, None).await.unwrap_err();
		assert!(
			error
				.to_string()
				.contains("management.agent.profiles.second")
		);
		assert!(crate::engine::validate(&doc).is_err());
	}
	Ok(())
}

#[tokio::test]
async fn agent_starts_a_new_session_when_hub_credentials_or_role_change() -> Result<()> {
	let port = TcpListener::bind("127.0.0.1:0").await?.local_addr()?;
	let doc = |token: &str, role: &str| {
		document(&format!(
			"upstreams: [{{type: direct}}]\nmanagement:\n  agent: {{url: 'https://{port}', token: '{token}', role: {role}}}"
		))
	};
	let (control, server) = Supervisor::new(doc(KEY, "control")?, None).await?;
	let (tx, rx) = tokio::sync::oneshot::channel();
	let task = tokio::spawn(server.run(async { rx.await.unwrap_or(false) }));
	let id = || {
		control
			.current()
			.unwrap()
			.agent
			.as_ref()
			.unwrap()
			.boot_id
			.clone()
	};
	let initial = id();
	assert_eq!(
		control.change(Some(doc(KEY, "admin")?)).await?,
		Outcome::Applied
	);
	let new_role = id();
	assert_ne!(initial, new_role);
	assert_eq!(
		control
			.change(Some(doc(&format!("new-{KEY}"), "admin")?))
			.await?,
		Outcome::Applied
	);
	assert_ne!(new_role, id());
	let _ = tx.send(true);
	task.await?
}

#[tokio::test]
async fn hub_state_survives_reload_but_not_credential_rotation() -> Result<()> {
	let addr = TcpListener::bind("127.0.0.1:0").await?.local_addr()?;
	let doc = |token: &str| {
		document(&format!(
			"management: {{hub: {{listen: '{addr}', clients: [{{name: test, token: {token}}}]}}}}"
		))
	};
	let (control, server) = Supervisor::new(doc(KEY)?, None).await?;
	let (tx, rx) = tokio::sync::oneshot::channel();
	let task = tokio::spawn(server.run(async { rx.await.unwrap_or(false) }));
	let hub = || control.current().unwrap().hub.clone().unwrap();
	hub().update("test", Report::default());
	assert_eq!(control.change(Some(doc(KEY)?)).await?, Outcome::Applied);
	assert_eq!(hub().instances()[0].state, "online");
	assert_eq!(
		control.change(Some(doc(&format!("new-{KEY}"))?)).await?,
		Outcome::Applied
	);
	assert_eq!(hub().instances()[0].state, "never");
	let _ = tx.send(true);
	task.await?
}

fn certificate(root: &tempfile::TempDir) -> Result<(String, String)> {
	use base64::{Engine as _, engine::general_purpose::STANDARD};

	let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519)?;
	let cert = rcgen::CertificateParams::new(vec!["127.0.0.1".into()])?.self_signed(&key)?;
	let pem = |name: &str, label: &str, data: &[u8]| -> Result<String> {
		let path = root.path().join(name);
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
	let private = pem("key.pem", "PRIVATE KEY", &key.serialize_der())?;
	Ok((crt, private))
}

#[tokio::test]
async fn embedded_agent_sends_over_tls_and_stops_cleanly() -> Result<()> {
	let root = tempfile::tempdir()?;
	let (crt, private) = certificate(&root)?;
	let hub_socket = TcpListener::bind("127.0.0.1:0").await?;
	let agent_socket = TcpListener::bind("127.0.0.1:0").await?;
	let (server_addr, port) = (hub_socket.local_addr()?, agent_socket.local_addr()?);
	let doc = document(&format!(
		r#"
management:
  hub:
    listen: '{server_addr}'
    tls: {{mode: manual, cert: '{crt}', key: '{private}'}}
    clients: [{{name: desktop, token: '{KEY}'}}]
"#
	))?;
	let agent_doc = document(&format!(
		r#"
upstreams: [{{type: direct, name: out}}]
socks: {{listen: '{port}'}}
management:
  agent: {{url: 'https://{server_addr}', token: '{KEY}', via: [out], caFile: '{crt}', interval: 1s, idleInterval: 3s}}
"#
	))?;
	drop(agent_socket);
	let agent = Engine::start(agent_doc).await?;
	// Первое соединение не может выполнить TLS. Рабочий SOCKS должен остаться доступен.
	sleep(Duration::from_millis(150)).await;
	drop(hub_socket);
	let (control, server) = Supervisor::new(doc, None).await?;
	let (tx, rx) = tokio::sync::oneshot::channel();
	let task = tokio::spawn(server.run(async { rx.await.unwrap_or(false) }));
	let hub = control.current().unwrap().hub.clone().unwrap();
	timeout(Duration::from_secs(9), async {
		while hub.details("desktop", 0).is_none() {
			sleep(Duration::from_millis(30)).await;
		}
	})
	.await
	.context("agent did not recover")?;
	let first = hub.details("desktop", 3600).unwrap().0;
	assert_eq!(first.metrics.listeners[0].listen, port.to_string());
	assert_eq!(first.metrics.totals.total, 0);
	assert!(!serde_json::to_string(&*first)?.contains(KEY));
	drop(tokio::net::TcpStream::connect(port).await?);
	timeout(Duration::from_secs(6), async {
		while hub.instances()[0].errors == 0 {
			sleep(Duration::from_millis(30)).await;
		}
	})
	.await
	.context("new traffic was not reported")?;
	agent.stop().await?;
	assert_eq!(hub.instances()[0].state, "offline");
	let _ = tx.send(true);
	task.await?
}

#[test]
fn overlarge_details_keep_bounded_totals_and_an_explicit_flag() -> Result<()> {
	use crate::metrics::{ExitView, SessionView, SshView};
	let mut report = Report::default();
	assert!(report.encode()?.len() < 1024);
	report = Report::default();
	report.metrics.totals.rx = 500;
	report.metrics.upstreams = vec![
		ExitView {
			kind: "ssh".into(),
			name: "via".into(),
			status: "ok".into(),
			ssh: Some(SshView {
				sessions: vec![SessionView::default(); MAX_ENTRIES + 1],
				..Default::default()
			}),
			..Default::default()
		};
		20
	];
	let bytes = report.encode()?;
	assert!(bytes.len() <= MAX_BODY);
	let report: Report = serde_json::from_slice(&bytes)?;
	assert!(report.partial && report.valid());
	assert_eq!(report.metrics.totals.rx, 500);
	assert!(
		report.metrics.upstreams[0]
			.ssh
			.as_ref()
			.unwrap()
			.sessions
			.is_empty()
	);
	Ok(())
}

#[test]
fn permissions_are_local_and_verified_again_on_the_agent() -> Result<()> {
	use Operation::*;
	let mut caps = Capabilities {
		listeners: vec![Switch {
			name: "web".into(),
			enabled: true,
		}],
		ssh: vec!["relay".into()],
		profiles: vec!["backup".into()],
		revision: 1,
		..Default::default()
	};
	let toggle = Listener {
		name: "web".into(),
		enabled: false,
	};
	let connect = Reconnect {
		upstream: "relay".into(),
	};
	let activate = Apply {
		profile: "backup".into(),
	};
	for (role, allowed) in [
		(Role::Monitor, 0),
		(Role::Diagnostics, 1),
		(Role::Control, 2),
		(Role::Admin, 3),
	] {
		caps.role = role;
		assert_eq!(caps.allows(&Doctor), allowed >= 1);
		assert_eq!(
			caps.allows(&Route {
				domain: "example.org".into()
			}),
			allowed >= 1
		);
		assert_eq!(caps.allows(&toggle), allowed >= 2);
		assert_eq!(caps.allows(&connect), allowed >= 2);
		assert_eq!(caps.allows(&activate), allowed >= 3);
		for denied in [
			Restore,
			Undo { trial: 1 },
			Keep { trial: 1 },
			Route {
				domain: "127.0.0.1".into(),
			},
			Listener {
				name: "web".into(),
				enabled: true,
			},
			Listener {
				name: ":hub".into(),
				enabled: false,
			},
			Reconnect {
				upstream: "missing".into(),
			},
			Apply {
				profile: "/tmp/file".into(),
			},
		] {
			assert!(!caps.allows(&denied));
		}
	}
	caps.trial = Some(RemoteTrial {
		id: 31,
		remaining_secs: 15,
	});
	assert!(caps.allows(&Keep { trial: 31 }) && caps.allows(&Undo { trial: 31 }));
	assert!(!caps.allows(&Keep { trial: 30 }));
	assert!(!caps.allows(&toggle) && !caps.allows(&activate));
	for fields in [
		"role: root",
		"role: monitor, allowControl: true",
		"role: admin, allowControl: false",
		"role: control, profiles: {a: {}}",
		"role: diagnostics, pollInterval: 1s",
		"role: admin, rollbackTimeout: 1s",
		"role: admin, rollbackTimeout: 30s, pollInterval: 11s",
		"role: admin, profiles: {a: {management: {}}}",
		"role: admin, profiles: {a: {telegram: {}}}",
	] {
		let input = format!("  agent: {{url: 'https://hub.example.org', token: {KEY}, {fields}}}");
		assert!(config_with(&input).is_err(), "{fields}");
	}
	assert!(serde_json::from_str::<Operation>(r#"{"type":"shell","command":"noop"}"#).is_err());
	assert!(
		serde_json::from_str::<Operation>(
			r#"{"type":"apply","profile":"backup","yaml":"not allowed"}"#
		)
		.is_err()
	);
	Ok(())
}

async fn wait_for(hub: &Hub, accept: impl Fn(&RemoteState) -> bool) -> Result<RemoteState> {
	Ok(timeout(Duration::from_secs(12), async {
		loop {
			if let Some(state) = hub.remote("desktop")
				&& accept(&state)
			{
				return state;
			}
			sleep(Duration::from_millis(40)).await;
		}
	})
	.await?)
}

async fn operate(hub: &Hub, action: Operation, want: Phase) -> Result<RemoteState> {
	let current = wait_for(hub, |s| s.capabilities.allows(&action))
		.await
		.context("missing operation")?;
	let id = hub.enqueue(
		"desktop",
		&current.boot_id,
		current.capabilities.revision,
		action.clone(),
	)?;
	let result = wait_for(hub, |s| {
		s.latest
			.as_ref()
			.is_some_and(|job| job.id == id && !matches!(job.phase, Phase::Queued | Phase::Sent))
	})
	.await
	.with_context(|| format!("no receipt for {action:?}"))?;
	let latest = result.latest.as_ref().unwrap();
	assert_eq!(latest.phase, want, "{action:?} {:?}", latest.message);
	Ok(result)
}

#[tokio::test]
async fn control_over_tls_preserves_client_authority_and_rolls_back_without_hub() -> Result<()> {
	use tokio::net::TcpStream;
	let root = tempfile::tempdir()?;
	let (ca, key) = certificate(&root)?;
	let server = TcpListener::bind("127.0.0.1:0").await?;
	let one = TcpListener::bind("127.0.0.1:0").await?;
	let two = TcpListener::bind("127.0.0.1:0").await?;
	let busy = TcpListener::bind("127.0.0.1:0").await?;
	let (addr, a, b, occupied) = (
		server.local_addr()?,
		one.local_addr()?,
		two.local_addr()?,
		busy.local_addr()?,
	);
	let doc = document(&format!(
		r#"
management:
  hub:
    listen: '{addr}'
    tls: {{mode: manual, cert: '{ca}', key: '{key}'}}
    clients: [{{name: desktop, token: '{KEY}'}}]
"#
	))?;
	let original = document(&format!(
		r#"
upstreams: [{{type: direct, name: out}}]
socks: {{name: local, listen: '{a}'}}
management:
  agent:
    url: 'https://{addr}'
    token: '{KEY}'
    via: [out]
    caFile: '{ca}'
    role: admin
    pollInterval: 2s
    rollbackTimeout: 30s
    profiles:
      backup:
        upstreams: [{{type: direct, name: out}}]
        http: {{name: spare, listen: '{b}', auth: {{username: alice, password: local-only-password}}}}
      unavailable:
        upstreams: [{{type: direct, name: out}}]
        socks: {{listen: '{occupied}'}}
"#
	))?;
	drop((server, one, two));
	let (control, server) = Supervisor::new(doc, None).await?;
	let (tx, rx) = tokio::sync::oneshot::channel();
	let task = tokio::spawn(server.run(async { rx.await.unwrap_or(false) }));
	let hub = control.current().unwrap().hub.clone().unwrap();
	let agent = Engine::start(original.clone()).await?;
	let initial = wait_for(&hub, |_| true).await?;
	let first = hub.details("desktop", 300).unwrap().0;
	assert_eq!(initial.capabilities.role, Role::Admin);
	assert!(!serde_json::to_string(&initial.capabilities)?.contains("local-only-password"));
	assert!(TcpStream::connect(a).await.is_ok());
	let set = |enabled| Operation::Listener {
		name: "local".into(),
		enabled,
	};
	let disabled = operate(&hub, set(false), Phase::Succeeded).await?;
	let (report, history) = hub.details("desktop", 300).unwrap();
	assert_eq!(disabled.boot_id, initial.boot_id);
	assert!(disabled.capabilities.revision > initial.capabilities.revision);
	assert!(report.sequence > first.sequence && report.uptime_secs > first.uptime_secs);
	assert!(
		history
			.iter()
			.any(|point| point.at_ms == first.current.at_ms)
	);
	assert!(!disabled.capabilities.listeners[0].enabled);
	assert!(TcpStream::connect(a).await.is_err());
	assert!(
		hub.enqueue(
			"desktop",
			&initial.boot_id,
			initial.capabilities.revision,
			set(false)
		)
		.is_err()
	);
	operate(&hub, set(true), Phase::Succeeded).await?;
	assert!(TcpStream::connect(a).await.is_ok());
	assert!(!agent.temporary());
	operate(
		&hub,
		Operation::Apply {
			profile: "unavailable".into(),
		},
		Phase::Failed,
	)
	.await?;
	assert!(TcpStream::connect(a).await.is_ok());
	let apply = Operation::Apply {
		profile: "backup".into(),
	};
	let trial = operate(&hub, apply.clone(), Phase::Succeeded)
		.await?
		.capabilities
		.trial
		.unwrap()
		.id;
	assert!(agent.temporary());
	assert!(TcpStream::connect(a).await.is_err() && TcpStream::connect(b).await.is_ok());
	operate(&hub, Operation::Undo { trial }, Phase::Succeeded).await?;
	assert_eq!(agent.current().as_deref(), Some(&original));
	let trial = operate(&hub, apply.clone(), Phase::Succeeded)
		.await?
		.capabilities
		.trial
		.unwrap()
		.id;
	let kept = operate(&hub, Operation::Keep { trial }, Phase::Succeeded).await?;
	assert!(kept.capabilities.temporary && kept.capabilities.trial.is_none());
	operate(&hub, Operation::Restore, Phase::Succeeded).await?;
	assert_eq!(agent.current().as_deref(), Some(&original));
	operate(&hub, apply, Phase::Succeeded).await?;
	let _ = tx.send(true);
	task.await??;
	tokio::time::pause();
	tokio::time::advance(Duration::from_secs(33)).await;
	tokio::time::resume();
	timeout(Duration::from_secs(6), async {
		while agent.temporary() {
			sleep(Duration::from_millis(30)).await;
		}
	})
	.await
	.context("agent did not roll back")?;
	assert_eq!(agent.current().as_deref(), Some(&original));
	assert!(TcpStream::connect(a).await.is_ok() && TcpStream::connect(b).await.is_err());
	agent.stop().await
}

#[tokio::test]
async fn failed_remote_rollback_stops_unconfirmed_profile_until_previous_port_is_free() -> Result<()>
{
	use crate::runtime::Command;
	use tokio::net::TcpStream;
	let first = TcpListener::bind("127.0.0.1:0").await?;
	let second = TcpListener::bind("127.0.0.1:0").await?;
	let (a, b) = (first.local_addr()?, second.local_addr()?);
	let config = |port| {
		document(&format!(
			"socks: {{listen: '{port}'}}\nupstreams: [{{type: direct}}]"
		))
	};
	drop((first, second));
	let (ctrl, server) = Supervisor::new(config(a)?, None).await?;
	let counters = ctrl.current().unwrap().net.metrics.clone();
	let (tx, rx) = tokio::sync::oneshot::channel();
	let task = tokio::spawn(server.run(async { rx.await.unwrap_or(false) }));
	let rev = Some(ctrl.current().unwrap().generation);
	let result = ctrl
		.submit(
			rev,
			Command::Apply {
				document: config(b)?,
				trial: Some((0, Duration::from_secs(30))),
			},
		)?
		.await?;
	assert_eq!(result, Outcome::Applied);
	let busy = TcpListener::bind(a).await?;
	let rev = Some(ctrl.current().unwrap().generation);
	let r = ctrl
		.submit(rev, Command::Undo(ctrl.trial().unwrap().id))?
		.await?;
	assert!(matches!(r, Outcome::Stopped(..)));
	assert!(r.to_string().contains(&a.to_string()));
	assert!(ctrl.current().is_none() && TcpStream::connect(b).await.is_err());
	drop(busy);
	tokio::time::pause();
	tokio::time::advance(Duration::from_secs(7)).await;
	tokio::time::resume();
	timeout(Duration::from_secs(8), async {
		while ctrl.current().is_none() {
			sleep(Duration::from_millis(20)).await;
		}
	})
	.await
	.context("recovery was not retried")?;
	let recovered = ctrl.current().unwrap();
	assert!(!recovered.temporary);
	let client = TcpStream::connect(a).await?;
	timeout(Duration::from_secs(2), async {
		while recovered.net.metrics.totals().1 == 0 {
			tokio::task::yield_now().await;
		}
	})
	.await?;
	assert_eq!(counters.totals().1, 1);
	drop(client);
	let _ = tx.send(true);
	task.await?
}

#[test]
fn passive_control_keeps_a_listener_that_can_wake_each_ssh_pool() -> Result<()> {
	let build = |inputs: &str, min_connections: usize| {
		config::parse(&document(&format!(
			r#"
upstreams:
  - name: ssh
    type: ssh
    host: relay.example.org
    username: user
    agent: true
    pool: {{minConnections: {min_connections}}}
  - {{name: out, type: direct}}
management:
  agent: {{role: control, token: {KEY}, url: 'https://hub.example.org', wakeSsh: false, via: [ssh]}}
http: {{name: local, listen: '127.0.0.1:19501', via: [out]}}
{inputs}
"#
		))?)
	};
	let one = "socks: {name: wake, listen: '127.0.0.1:19502', via: [ssh]}";
	let two = format!(
		"{one}\ntunnels: [{{listen: '127.0.0.1:19503', target: '127.0.0.1:80', via: [ssh]}}]"
	);
	let cfg = build(one, 0)?;
	let protected = cfg
		.management
		.agent
		.unwrap()
		.protected
		.get()
		.cloned()
		.unwrap();
	assert!(protected.contains("wake") && !protected.contains("local"));
	assert!(build("", 0).is_err());
	assert!(build("", 1).is_ok());
	assert!(
		build(&two, 0)?
			.management
			.agent
			.unwrap()
			.protected
			.get()
			.unwrap()
			.is_empty()
	);
	Ok(())
}

#[test]
fn catalog_access_is_explicit_and_unambiguous() -> Result<()> {
	let hub = format!(
		r#"  hub:
    listen: 127.0.0.1:9200
    services:
      - {{name: repo, type: mirror, url: 'https://mirror.example.com'}}
      - {{name: home, type: proxy, url: 'socks5h://192.168.1.50:1080'}}
    readers:
      - {{name: laptop, token: '{KEY}', services: [repo, home]}}"#
	);
	config_with(&hub)?;
	config_with(&hub.replace("[repo, home]", "[]"))?;
	for invalid in [
		hub.replace("[repo, home]", "[missing]"),
		hub.replace("[repo, home]", "[home, home]"),
		hub.replace("name: home", "name: REPO"),
		hub.replace(KEY, "short"),
		hub.replace("name: repo", "name: invalid/name"),
		hub.replace("type: proxy", "type: mirror"),
		hub.replace("type: mirror", "type: tunnel"),
		hub.replace("name: laptop", "name: laptop, password: secret"),
		hub.replace("name: repo", "name: repo, token: secret"),
		format!("{hub}\n    clients: [{{name: test, token: '{KEY}'}}]"),
		format!("{hub}\n      - {{name: pc, token: '{KEY}', services: []}}"),
		format!("{hub}\n      - {{name: LAPTOP, token: 'new-{KEY}', services: []}}"),
	] {
		assert!(config_with(&invalid).is_err());
	}
	for invalid in [
		"https://user:pass@host",
		"https://host/path",
		"https://host?key=hidden",
		"https://host#fragment",
		"https://host/../",
		"http://0.0.0.0:80",
		"https://host:0",
		"file:///tmp/private",
		"https://host\n",
		"https://@host",
	] {
		assert!(config_with(&hub.replace("https://mirror.example.com", invalid)).is_err());
	}
	for invalid in [
		"http://hub",
		"https://hub?key=x",
		"https://hub/v1/services",
		"https://user@hub",
		"https://hub:0",
	] {
		assert!(catalog::endpoint(invalid, KEY).is_err());
	}
	assert!(catalog::endpoint("https://home:9200", "invalid").is_err());
	assert_eq!(
		catalog::endpoint("https://home:9200/", KEY)?.as_str(),
		"https://home:9200/v1/services"
	);
	Ok(())
}

#[tokio::test]
async fn catalog_grants_are_separate_from_agent_tokens() -> Result<()> {
	let config = config_with(&format!(
		r#"  hub:
    listen: 127.0.0.1:9200
    clients: [{{name: agent, token: 'agent-{KEY}'}}]
    services: [{{name: home, type: proxy, url: 'http://home:3128'}}]
    readers: [{{name: desktop, token: '{KEY}', services: [home]}}]"#
	))?;
	let hub = Hub::new(config.management.hub.as_ref().unwrap(), None);
	assert_eq!(hub.instances().len(), 1);
	let token = format!("Bearer {KEY}");
	let bearer = [token.as_str()];
	let agent = format!("Bearer agent-{KEY}");
	for auth in [
		vec![],
		vec![agent.as_str()],
		vec![bearer[0], bearer[0]],
		vec!["Basic abc"],
	] {
		assert_eq!(send(&hub, "GET", catalog::PATH, &auth, vec![]).await?, 401);
	}
	for (method, path, status) in [
		("POST", catalog::PATH, 405),
		("GET", "/v1/services?name=home", 404),
		("POST", REPORT_PATH, 401),
		("HEAD", CONTROL_PATH, 401),
		("POST", CONTROL_PATH, 401),
		("GET", catalog::PATH, 200),
	] {
		assert_eq!(send(&hub, method, path, &bearer, vec![]).await?, status);
	}
	assert_eq!(
		send(
			&Hub::fixture(&["one"]),
			"GET",
			catalog::PATH,
			&bearer,
			vec![]
		)
		.await?,
		404
	);
	Ok(())
}
