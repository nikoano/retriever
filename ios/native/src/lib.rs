use anyhow::{Context, Result, bail, ensure};
use retriever_apple::{DNS4, DNS6, MTU, V4, V6};
use retriever_core::{
	engine::{self, Engine, Snapshot},
	profile,
	tun::{Options, Vpn},
};
use serde::Deserialize;
use serde_json::json;
use std::{
	ffi::{CStr, CString, c_char, c_void},
	ptr,
	sync::{Arc, LazyLock, Mutex},
};
use tokio::{runtime::Runtime, task::JoinHandle};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
	link: String,
	#[serde(default)]
	hub: String,
	#[serde(default)]
	token: String,
}

static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| {
	retriever_core::init();
	tokio::runtime::Builder::new_multi_thread()
		.worker_threads(2)
		.enable_all()
		.build()
		.unwrap()
});

enum Session {
	Proxy(Engine),
	Ready(Arc<Vpn>),
	#[cfg_attr(
		not(any(test, target_os = "ios")),
		expect(dead_code, reason = "NEPacketTunnelFlow создаётся только на iOS")
	)]
	Active {
		vpn: Arc<Vpn>,
		cancel: CancellationToken,
		task: JoinHandle<Result<()>>,
	},
}

// Приложение и расширение запускаются в разных процессах. У каждого собственный сеанс.
static SESSION: Mutex<Option<Session>> = Mutex::new(None);

impl Session {
	fn stats(&self) -> Option<Snapshot> {
		match self {
			Self::Proxy(engine) if !engine.is_finished() => engine.stats(),
			Self::Active { vpn, task, .. } if !task.is_finished() => Some(vpn.stats()),
			_ => None,
		}
	}

	async fn stop(self) -> Result<()> {
		match self {
			Self::Proxy(engine) => engine.stop().await,
			Self::Ready(vpn) => {
				vpn.close().await;
				Ok(())
			}
			Self::Active { vpn, cancel, task } => {
				cancel.cancel();
				let result = task.await;
				vpn.close().await;
				result?
			}
		}
	}
}

#[cfg(any(test, target_os = "ios"))]
fn run<D: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin + 'static>(
	session: &mut Option<Session>,
	device: D,
) -> Result<()> {
	let Some(Session::Ready(vpn)) = session.as_ref() else {
		bail!("no prepared VPN")
	};
	let worker = vpn.clone();
	let cancel = CancellationToken::new();
	let signal = cancel.clone();
	let task = RUNTIME.spawn(async move { worker.run(device, signal).await });
	*session = Some(Session::Active {
		vpn: vpn.clone(),
		cancel,
		task,
	});
	Ok(())
}

fn execute(action: &str, data: &str, flow: *mut c_void) -> Result<String> {
	let ok = || Ok("{}".to_owned());
	match action {
		"updates" => {
			let client = retriever_core::updates::Client::mobile(data, Default::default())?;
			return Ok(RUNTIME
				.block_on(client.available())?
				.map(|v| v.to_string())
				.unwrap_or_default());
		}
		"import" => return profile::mobile_connections(data),
		"connectionAvailable" => return Ok(profile::connection_available(data)?.to_string()),
		"meetingLink" => return profile::meeting_link(data)?.context("no meeting settings"),
		"withMeetingLink" => {
			let [link, replacement]: [String; 2] = serde_json::from_str(data)?;
			let c = profile::with_meeting_link(&link, &replacement)?;
			return Ok(json!({"label":c.label, "link":c.link}).to_string());
		}
		"doctor" => {
			ensure!(
				profile::connection_available(data)?,
				"connection unavailable"
			);
			let connection = profile::import(data)?;
			RUNTIME.block_on(profile::check_replacement(&connection.yaml))?;
			return ok();
		}
		"check" | "proxy" | "prepare" => {
			let p: Settings = serde_json::from_str(data)?;
			let doc = profile::mobile_document(&p.link, &p.hub, &p.token)?;
			if action == "check" {
				engine::validate(&doc)?;
				return ok();
			}
			ensure!(
				profile::connection_available(&p.link)?,
				"connection unavailable"
			);
			let mut session = SESSION.lock().unwrap();
			ensure!(session.is_none(), "already started");
			if action == "proxy" {
				*session = Some(Session::Proxy(RUNTIME.block_on(Engine::start(doc))?));
				return ok();
			}
			let options = Options {
				listener: "apps".into(),
				routes: vec![],
				sources: vec![format!("{V4}/32").parse()?, format!("{V6}/128").parse()?],
				exclude: vec![],
				mtu: MTU,
			};
			let vpn = RUNTIME.block_on(Vpn::prepare_mobile_with_dns(
				retriever_core::parse(&doc)?,
				options,
				[DNS4.parse()?, DNS6.parse()?],
			))?;
			let plan = json!({
				"remote":vpn.endpoints().first().context("missing endpoint")?.addr.ip(),
				"ipv4":V4, "ipv6":V6, "dns":[DNS4,DNS6], "mtu":MTU
			});
			*session = Some(Session::Ready(Arc::new(vpn)));
			return Ok(plan.to_string());
		}
		"run" => {
			ensure!(!flow.is_null(), "missing flow");
			#[cfg(target_os = "ios")]
			{
				use objc2::rc::Retained;
				use objc2_network_extension::NEPacketTunnelFlow;
				// Расширение удерживает packetFlow до возврата из вызова.
				let flow = unsafe { Retained::retain(flow.cast::<NEPacketTunnelFlow>()) }
					.context("missing flow")?;
				run(
					&mut SESSION.lock().unwrap(),
					retriever_apple::Device::new(flow),
				)?;
			}
			#[cfg(not(target_os = "ios"))]
			bail!("requires iOS");
		}
		"stop" => {
			let mut session = SESSION.lock().unwrap();
			if let Some(session) = session.take() {
				RUNTIME.block_on(session.stop())?;
			}
		}
		"recover" => match SESSION.lock().unwrap().as_ref() {
			Some(Session::Active { vpn, .. }) => vpn.recover(),
			Some(Session::Proxy(engine)) => engine.recover(),
			_ => bail!("stopped"),
		},
		"stats" => {
			let stats = SESSION
				.lock()
				.unwrap()
				.as_ref()
				.and_then(Session::stats)
				.context("stopped")?;
			let exit = stats.upstreams.first().context("missing exit")?;
			return Ok(serde_json::to_string(&exit.traffic)?);
		}
		_ => bail!("unknown request"),
	}
	ok()
}

/// # Safety
/// `action` — C-строка. Буфер `data` доступен для чтения на все `length` байт.
/// Для run нужен живой NEPacketTunnelFlow. Результат освобождается retriever_ios_free.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn retriever_ios_call(
	action: *const c_char,
	data: *const u8,
	length: usize,
	flow: *mut c_void,
) -> *mut c_char {
	// Текст ошибок парсера и данные серверов не выводим ни в Swift, ни в журнал.
	std::panic::catch_unwind(|| -> Result<_> {
		ensure!(
			!action.is_null() && length <= 4 * 1024 * 1024,
			"invalid request"
		);
		let action = unsafe { CStr::from_ptr(action) }.to_str()?;
		let payload = if length == 0 {
			""
		} else {
			ensure!(!data.is_null(), "missing data");
			std::str::from_utf8(unsafe { std::slice::from_raw_parts(data, length) })?
		};
		Ok(CString::new(execute(action, payload, flow)?)?.into_raw())
	})
	.ok()
	.and_then(Result::ok)
	.unwrap_or(ptr::null_mut())
}

/// # Safety
/// Передаётся только исходный указатель, полученный от retriever_ios_call, ровно один раз.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn retriever_ios_free(response: *mut c_char) {
	if !response.is_null() {
		unsafe { CString::from_raw(response) }
			.into_bytes_with_nul()
			.zeroize();
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn call(action: &str, data: &[u8]) -> Option<String> {
		let action = CString::new(action).unwrap();
		let raw = unsafe {
			retriever_ios_call(action.as_ptr(), data.as_ptr(), data.len(), ptr::null_mut())
		};
		if raw.is_null() {
			return None;
		}
		let result = unsafe { CStr::from_ptr(raw) }.to_str().unwrap().to_string();
		unsafe { retriever_ios_free(raw) };
		Some(result)
	}

	#[test]
	fn imported_yaml_cannot_activate_management_or_resolve_environment() {
		let yaml = "\u{feff}upstreams:\n - {type: socks5, address: '192.0.2.3:1080'}\n - {type: ssh, privateKey: /data/key}\n - {type: http, address: '${HOST}:8080'}\nmanagement: {agent: {token: private}}";
		let result = call("import", yaml.as_bytes()).unwrap();
		let list: serde_json::Value = serde_json::from_str(&result).unwrap();
		assert_eq!(list.as_array().unwrap().len(), 1);
		let link = &list[0]["link"];
		let settings = json!({"link":link});
		assert_eq!(
			call("check", settings.to_string().as_bytes()).as_deref(),
			Some("{}")
		);
		assert!(!result.contains("private"));
		assert!(
			call(
				"check",
				json!({"link":link,"role":"admin"}).to_string().as_bytes()
			)
			.is_none()
		);
		assert!(
			call(
				"check",
				json!({"link":link,"hub":"http://hub.example.org","token":"0123456789abcdef"})
					.to_string()
					.as_bytes()
			)
			.is_none()
		);
		assert!(
			call(
				"check",
				json!({"link":link,"hub":"https://hub.example.org","token":"0123456789abcdef"})
					.to_string()
					.as_bytes()
			)
			.is_some()
		);
		assert!(call("import", &[0xff]).is_none());
		assert!(call("import", b"socks5://127.0.0.1:7890").is_none());
		assert!(call("import", b"socks5://192.0.2.3:1080\0hidden").is_none());
	}

	#[test]
	fn meeting_roundtrip_through_c_bridge() -> Result<()> {
		assert!(call("meetingLink", b"socks5://proxy.test:1080").is_none());
		assert_eq!(
			call("connectionAvailable", b"socks5://proxy.test:1080").as_deref(),
			Some("true")
		);
		assert!(call("connectionAvailable", b"invalid").is_none());
		let client = retriever_core::credentials::turn_keypair()?;
		let server = retriever_core::credentials::turn_keypair()?;
		let meeting = "https://vk.com/call/join/test-invite";
		let telemost = "https://telemost.yandex.ru/j/12345678901234";
		let yaml = json!({"upstreams":[{"type":"https","address":"proxy.test:443",
			"turnRelay":{"provider":"vk","meetingLink":meeting,"peer":"192.0.2.10:56000",
				"privateKeyContent":client.lines().next().unwrap().split_once('=').unwrap().1,
				"publicKey":server.lines().last().unwrap().split_once('=').unwrap().1}}]})
		.to_string();
		let imported: serde_json::Value =
			serde_json::from_str(&call("import", yaml.as_bytes()).unwrap())?;
		let link = imported[0]["link"].as_str().unwrap();
		let label = imported[0]["label"].as_str().unwrap();
		assert!(label.contains("VK") && !label.contains("test-invite"));
		assert_eq!(
			call("meetingLink", link.as_bytes()).as_deref(),
			Some(meeting)
		);
		for invalid in ["", "  ", "invalid"] {
			assert!(call("withMeetingLink", &serde_json::to_vec(&[link, invalid])?).is_none());
		}
		let updated: serde_json::Value = serde_json::from_str(
			&call("withMeetingLink", &serde_json::to_vec(&[link, telemost])?).unwrap(),
		)?;
		let label = updated["label"].as_str().unwrap();
		assert!(label.contains("Yandex Telemost") && label.contains("192.0.2.10:56000"));
		assert!(label.contains("proxy.test:443") && !label.contains("12345678901234"));
		let changed = updated["link"].as_str().unwrap();
		assert_eq!(
			call("meetingLink", changed.as_bytes()).as_deref(),
			Some(telemost)
		);
		for profile in [link, changed] {
			let settings = serde_json::to_vec(&json!({"link":profile}))?;
			assert_eq!(
				call("connectionAvailable", profile.as_bytes()).as_deref(),
				Some("false")
			);
			assert!(call("check", &settings).is_some());
			assert!(call("prepare", &settings).is_none());
			assert!(call("proxy", &settings).is_none());
			assert!(call("doctor", profile.as_bytes()).is_none());
		}
		let restored = call("withMeetingLink", &serde_json::to_vec(&[changed, meeting])?).unwrap();
		assert_eq!(
			serde_json::from_str::<serde_json::Value>(&restored)?,
			imported[0]
		);
		Ok(())
	}

	#[test]
	fn tunnel_lifecycle_and_cleanup() -> Result<()> {
		let config = br#"{"link":"socks5://192.0.2.1:1080"}"#;
		assert!(call("prepare", br#"{"link":"socks5://127.0.0.1:1080"}"#).is_none());
		let plan: serde_json::Value = serde_json::from_str(&call("prepare", config).unwrap())?;
		assert_eq!(plan["remote"], "192.0.2.1");
		assert_eq!(plan["dns"], json!([DNS4, DNS6]));
		assert!(call("proxy", config).is_none());
		assert!(call("run", b"").is_none());
		let (device, peer) = tokio::io::duplex(8192);
		run(&mut SESSION.lock().unwrap(), device)?;
		assert!(call("recover", b"").is_some());
		let stats: serde_json::Value = serde_json::from_str(&call("stats", b"").unwrap())?;
		assert_eq!(stats["rx"], 0);
		assert!(!stats.to_string().contains("192.0.2"));
		drop(peer);
		let limit = std::time::Instant::now() + std::time::Duration::from_secs(3);
		while call("stats", b"").is_some() {
			ensure!(std::time::Instant::now() < limit, "flow did not stop");
			std::thread::sleep(std::time::Duration::from_millis(5));
		}
		assert!(call("stop", b"").is_none());
		assert!(call("prepare", config).is_some());
		let (device, _peer) = tokio::io::duplex(8192);
		run(&mut SESSION.lock().unwrap(), device)?;
		assert!(call("stop", b"").is_some());
		assert!(call("prepare", config).is_some());
		assert!(call("stop", b"").is_some());
		assert!(call("stop", b"").is_some());
		Ok(())
	}
}
