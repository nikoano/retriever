#![cfg(any(target_os = "android", target_os = "linux"))]

use anyhow::{Context, Result, bail, ensure};
use jni::{
	JNIEnv, JavaVM,
	objects::{GlobalRef, JObject, JString, JValue},
	sys::{jint, jstring},
};
use retriever_core::{
	engine::{self, Engine, Snapshot},
	profile,
	tun::{AppMatch, Device, Direct, Flow, Options, SplitMode, SplitPlatform, SplitRules, Vpn},
};
use serde::Deserialize;
use std::{
	net::SocketAddr,
	os::fd::{BorrowedFd, IntoRawFd},
	sync::{Arc, LazyLock, Mutex},
};
use tokio::{
	net::{TcpSocket, UdpSocket},
	runtime::Runtime,
	task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| {
	retriever_core::init();
	tokio::runtime::Builder::new_multi_thread()
		.worker_threads(2)
		.enable_all()
		.build()
		.unwrap()
});
static SESSION: Mutex<Option<Session>> = Mutex::new(None);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings {
	link: String,
	mode: SplitMode,
	apps: Vec<String>,
	targets: String,
	hub: String,
	token: String,
}

impl Settings {
	fn document(&self) -> Result<noyalib::Value> {
		profile::mobile_document(&self.link, &self.hub, &self.token)
	}

	fn rules(&self) -> Result<SplitRules> {
		SplitRules::parse(self.mode, !self.apps.is_empty(), &self.targets)
	}
}

struct Android {
	vm: JavaVM,
	service: GlobalRef,
}

impl Android {
	fn owner(&self, flow: Flow) -> Result<i32> {
		let mut env = self.vm.attach_current_thread()?;
		let result = env.with_local_frame(4, |env| {
			let local = env.new_string(flow.src.ip().to_string())?;
			let remote = env.new_string(flow.dst.ip().to_string())?;
			env.call_method(
				&self.service,
				"owner",
				"(ILjava/lang/String;ILjava/lang/String;I)I",
				&[
					JValue::Int(if flow.udp { 17 } else { 6 }),
					JValue::Object(&local),
					JValue::Int(flow.src.port().into()),
					JValue::Object(&remote),
					JValue::Int(flow.dst.port().into()),
				],
			)?
			.i()
		});
		if result.is_err() {
			env.exception_clear()?;
		}
		Ok(result?)
	}
}

#[async_trait::async_trait]
impl SplitPlatform for Android {
	async fn app_match(&self, flow: Flow) -> AppMatch {
		if flow.dst.port() == 53
			&& matches!(
				flow.dst.ip().to_string().as_str(),
				"10.218.0.2" | "fd52:6574:7200::2"
			) {
			return AppMatch::Unknown;
		}
		match self.owner(flow) {
			Ok(1) => AppMatch::Yes,
			Ok(0) => AppMatch::No,
			_ => AppMatch::Unknown,
		}
	}

	// Android исключает UID самого Retriever при создании VPN.
	async fn tcp(&self, dst: SocketAddr) -> Result<Direct<TcpSocket>> {
		let socket = if dst.is_ipv4() {
			TcpSocket::new_v4()?
		} else {
			TcpSocket::new_v6()?
		};
		Ok(Direct {
			socket,
			guard: Box::new(()),
		})
	}

	async fn udp(&self, dst: SocketAddr) -> Result<Direct<UdpSocket>> {
		let socket = UdpSocket::bind(if dst.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }).await?;
		Ok(Direct {
			socket,
			guard: Box::new(()),
		})
	}
}

enum Session {
	Proxy(Engine),
	Tunnel {
		vpn: Arc<Vpn>,
		stop: CancellationToken,
		task: JoinHandle<Result<()>>,
	},
}

fn require_connection(link: &str) -> Result<()> {
	ensure!(
		profile::connection_available(link)?,
		"connection unavailable"
	);
	Ok(())
}

impl Session {
	async fn start(settings: Settings, fd: i32, platform: Android) -> Result<Self> {
		require_connection(&settings.link)?;
		let doc = settings.document()?;
		if fd == -1 {
			return Ok(Self::Proxy(Engine::start(doc).await?));
		}
		ensure!(fd >= 0, "missing TUN");
		let options = Options {
			listener: "apps".into(),
			routes: vec![],
			sources: vec!["10.218.0.1/32".parse()?, "fd52:6574:7200::1/128".parse()?],
			exclude: vec![],
			mtu: 1400,
		};
		let cfg = retriever_core::parse(&doc)?;
		let rules = settings.rules()?;
		// Служба держит исходный ParcelFileDescriptor открытым на всё время вызова.
		let owned = unsafe { BorrowedFd::borrow_raw(fd) }.try_clone_to_owned()?;
		// Владелец дубликата теперь tun-rs. При смене сети исходный TUN остаётся у службы.
		let device = Device(unsafe { tun_rs::AsyncDevice::from_fd(owned.into_raw_fd())? });
		let vpn = Arc::new(Vpn::prepare_mobile(cfg, options, rules, Arc::new(platform)).await?);
		let stop = CancellationToken::new();
		let worker = vpn.clone();
		let signal = stop.clone();
		let task = tokio::spawn(async move { worker.run(device, signal).await });
		Ok(Self::Tunnel { vpn, stop, task })
	}

	fn stats(&self) -> Option<Snapshot> {
		match self {
			Self::Proxy(engine) if !engine.is_finished() => engine.stats(),
			Self::Tunnel { vpn, task, .. } if !task.is_finished() => Some(vpn.stats()),
			_ => None,
		}
	}

	async fn stop(self) -> Result<()> {
		match self {
			Self::Proxy(engine) => engine.stop().await,
			Self::Tunnel { vpn, stop, task } => {
				stop.cancel();
				let result = task.await;
				vpn.close().await;
				result?
			}
		}
	}
}

fn with_meeting_link(data: &str) -> Result<String> {
	let [link, replacement]: [String; 2] = serde_json::from_str(data)?;
	let connection = profile::with_meeting_link(&link, &replacement)?;
	Ok(serde_json::json!({"label":connection.label, "link":connection.link}).to_string())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
	link: String,
	options: retriever_core::updates::Config,
	version: Option<String>,
	path: Option<std::path::PathBuf>,
}

async fn update(request: Update) -> Result<String> {
	let client = retriever_core::updates::Client::mobile(&request.link, request.options)?;
	if let Some(version) = request.version {
		client
			.download(
				&version,
				"retriever-android.apk",
				&request.path.context("missing destination")?,
			)
			.await?;
		return Ok(version);
	}
	Ok(client
		.available()
		.await?
		.map(|v| v.to_string())
		.unwrap_or_default())
}

fn command(env: &mut JNIEnv, name: &str, data: &str, fd: i32, service: JObject) -> Result<String> {
	match name {
		"updates" => return RUNTIME.block_on(update(serde_json::from_str(data)?)),
		"import" => return profile::mobile_connections(data),
		"connectionAvailable" => return Ok(profile::connection_available(data)?.to_string()),
		"meetingLink" => return profile::meeting_link(data)?.context("no meeting settings"),
		"withMeetingLink" => return with_meeting_link(data),
		"check" => {
			let settings: Settings = serde_json::from_str(data)?;
			settings.rules()?;
			engine::validate(&settings.document()?)?;
		}
		"doctor" => {
			require_connection(data)?;
			let connection = profile::import(data)?;
			RUNTIME.block_on(profile::check_replacement(&connection.yaml))?;
		}
		"start" => {
			let platform = Android {
				vm: env.get_java_vm()?,
				service: env.new_global_ref(service)?,
			};
			let mut session = SESSION.lock().unwrap();
			ensure!(session.is_none(), "already started");
			*session = Some(RUNTIME.block_on(Session::start(
				serde_json::from_str(data)?,
				fd,
				platform,
			))?);
		}
		"stats" => {
			let snapshot = SESSION
				.lock()
				.unwrap()
				.as_ref()
				.and_then(Session::stats)
				.context("stopped")?;
			let exit = snapshot.upstreams.first().context("missing exit")?;
			return Ok(serde_json::to_string(&exit.traffic)?);
		}
		"stop" => {
			let session = SESSION.lock().unwrap().take();
			if let Some(session) = session {
				RUNTIME.block_on(session.stop())?;
			}
		}
		_ => bail!("invalid command"),
	}
	Ok("ok".into())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nikoano_retriever_Native_call(
	mut env: JNIEnv,
	_: JObject,
	action: JString,
	payload: JString,
	fd: jint,
	service: JObject,
) -> jstring {
	// Сообщения парсера могут содержать ключи и пароли. В JVM возвращаем только результат.
	std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<_> {
		let action: String = env.get_string(&action)?.into();
		let data: String = env.get_string(&payload)?.into();
		let result = command(&mut env, &action, &data, fd, service)?;
		Ok(env.new_string(result)?.into_raw())
	}))
	.ok()
	.and_then(Result::ok)
	.unwrap_or(std::ptr::null_mut())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn import_isolated_upstream() -> Result<()> {
		let yaml = r#"
management: {agent: {url: 'https://hub.example.org', role: admin}}
upstreams:
 - {type: direct}
 - {type: socks5, address: '127.0.0.1:19090'}
 - {type: ssh, privateKey: /data/key}
 - {type: http, address: '${HOST}:8080'}
"#;
		let items: serde_json::Value = serde_json::from_str(&profile::mobile_connections(yaml)?)?;
		assert_eq!(items.as_array().unwrap().len(), 1);
		let profile = profile::import(items[0]["link"].as_str().unwrap())?;
		assert!(!profile.yaml.contains("management"));
		assert!(profile.yaml.contains("127.0.0.1:7890"));
		assert!(profile::mobile_connections("socks5://127.0.0.1:7890").is_err());
		Ok(())
	}

	#[test]
	fn meeting_changes_only_the_selected_turn_profile() -> Result<()> {
		let client = retriever_core::credentials::turn_keypair()?;
		let server = retriever_core::credentials::turn_keypair()?;
		let vk = "https://vk.com/call/join/test-invite";
		let telemost = "https://telemost.yandex.ru/j/12345678901234";
		let mut yaml = serde_json::json!({"upstreams":[{"type":"socks5","address":"proxy.test:1080",
			"turnRelay":{"provider":"vk","meetingLink":vk,"peer":"192.0.2.10:56000",
				"privateKeyContent":client.lines().next().unwrap().split_once('=').unwrap().1,
				"publicKey":server.lines().last().unwrap().split_once('=').unwrap().1}}]});
		let imported: serde_json::Value =
			serde_json::from_str(&profile::mobile_connections(&yaml.to_string())?)?;
		let original = imported[0]["link"].as_str().unwrap();
		let label = imported[0]["label"].as_str().unwrap();
		assert!(label.contains("VK") && !label.contains("test-invite"));
		assert_eq!(profile::meeting_link(original)?.as_deref(), Some(vk));
		assert!(require_connection(original).is_err());
		let request = serde_json::to_string(&[original, telemost])?;
		let updated: serde_json::Value = serde_json::from_str(&with_meeting_link(&request)?)?;
		let label = updated["label"].as_str().unwrap();
		assert!(label.contains("Yandex Telemost") && label.contains("192.0.2.10:56000"));
		assert!(label.contains("proxy.test:1080") && !label.contains("12345678901234"));
		let link = updated["link"].as_str().unwrap();
		assert_eq!(profile::meeting_link(link)?.as_deref(), Some(telemost));
		engine::validate(&profile::mobile_document(link, "", "")?)?;
		assert!(require_connection(link).is_err());
		for invalid in ["", "  ", "https://example.org/invalid"] {
			assert!(with_meeting_link(&serde_json::to_string(&[link, invalid])?).is_err());
		}
		let request = serde_json::to_string(&[link, vk])?;
		assert_eq!(
			serde_json::from_str::<serde_json::Value>(&with_meeting_link(&request)?)?,
			imported[0]
		);
		assert!(with_meeting_link(r#"["socks5://proxy.test:1080",""]"#).is_err());
		let turn = yaml["upstreams"][0]["turnRelay"].as_object_mut().unwrap();
		turn.remove("provider");
		turn.remove("meetingLink");
		turn.insert("address".into(), serde_json::json!("turn.test:3478"));
		turn.insert(
			"auth".into(),
			serde_json::json!({"username":"user","password":"test"}),
		);
		let ordinary = profile::exports(&yaml.to_string())?
			.pop()
			.context("missing TURN profile")?;
		require_connection(&ordinary.link)?;
		assert!(profile::meeting_link(&ordinary.link)?.is_none());
		Ok(())
	}

	#[test]
	fn monitor_and_split_must_be_explicit() -> Result<()> {
		let mut settings = Settings {
			link: "socks5://192.0.2.1:1080".into(),
			mode: SplitMode::Include,
			apps: vec![],
			targets: String::new(),
			hub: String::new(),
			token: String::new(),
		};
		assert!(settings.rules().is_err());
		settings.apps.push("org.example.app".into());
		settings.rules()?;
		assert!(settings.document()?.get("management").is_none());
		settings.token = "0123456789abcdef".into();
		assert!(engine::validate(&settings.document()?).is_err());
		settings.hub = "https://hub.example.org".into();
		let doc = settings.document()?;
		engine::validate(&doc)?;
		assert_eq!(doc["management"]["agent"]["role"].as_str(), Some("monitor"));
		Ok(())
	}
}
