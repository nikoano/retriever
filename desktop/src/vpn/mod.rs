#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as native;
#[cfg(all(test, target_os = "linux"))]
pub(crate) use linux::isolated;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as native;

use crate::controller::Options;
use anyhow::{Context, Result, bail, ensure};
use retriever_core::tun::{
	self, AppMatch, Direct, Endpoint, Flow, SplitMode, SplitPlatform, SplitRules, Vpn,
};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use std::{
	collections::BTreeSet,
	fs,
	net::{IpAddr, Ipv4Addr, SocketAddr},
	path::{Path, PathBuf},
	sync::Arc,
};
use tokio::{
	net::{TcpSocket, UdpSocket},
	sync::Semaphore,
	task::{JoinHandle, spawn_blocking},
};
use tokio_util::sync::CancellationToken;

const V4: &str = "10.218.0.1";
const V6: &str = "fd52:6574:7200::1";
const DNS4: &str = "10.218.0.2";
const DNS6: &str = "fd52:6574:7200::2";
const MTU: u16 = 1400;
const JOURNAL: &str = "vpn-restore.json";

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ServerPort {
	Tcp(u16),
	Udp(u16),
	SocksUdp,
}

fn server_ports(endpoints: &[Endpoint]) -> BTreeSet<(IpAddr, ServerPort)> {
	// Только обычный SOCKS5 выбирает динамический UDP-порт на том же IP.
	let mut ports: BTreeSet<_> = endpoints
		.iter()
		.filter(|e| e.udp && !e.udp_only)
		.map(|e| (e.addr.ip(), ServerPort::SocksUdp))
		.collect();
	for endpoint in endpoints {
		let addr = endpoint.addr;
		if !endpoint.udp_only {
			ports.insert((addr.ip(), ServerPort::Tcp(addr.port())));
		} else if !ports.contains(&(addr.ip(), ServerPort::SocksUdp)) {
			ports.insert((addr.ip(), ServerPort::Udp(addr.port())));
		}
	}
	ports
}

pub fn pending(dir: &Path) -> bool {
	dir.join(JOURNAL).try_exists().unwrap_or(true)
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
	id: String,
	endpoints: Vec<Endpoint>,
}

impl Record {
	fn session_id() -> Result<String> {
		let mut bytes = [0; 8];
		SystemRandom::new()
			.fill(&mut bytes)
			.map_err(|_| anyhow::anyhow!("Нет источника случайных чисел"))?;
		Ok(format!("{:016x}", u64::from_be_bytes(bytes)))
	}

	fn new(id: String, endpoints: &[Endpoint]) -> Result<Self> {
		let record = Self {
			id,
			endpoints: endpoints.to_vec(),
		};
		record.validate()?;
		Ok(record)
	}

	fn validate(&self) -> Result<()> {
		ensure!(
			self.id.len() == 16
				&& self
					.id
					.bytes()
					.all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)),
			"Повреждён идентификатор VPN"
		);
		ensure!(
			(1..=128).contains(&self.endpoints.len()),
			"Нужно от 1 до 128 адресов VPN"
		);
		let reserved: [IpAddr; 4] = [V4.parse()?, V6.parse()?, DNS4.parse()?, DNS6.parse()?];
		for ep in &self.endpoints {
			let ip = ep.addr.ip();
			ensure!(
				!(ep.udp && ep.udp_only),
				"Несовместимые режимы UDP в журнале VPN"
			);
			ensure!(
				!matches!(ep.addr.port(), 0 | 53)
					&& !ip.is_multicast()
					&& !ip.is_unspecified()
					&& ip != Ipv4Addr::BROADCAST
					&& ip == ip.to_canonical()
					&& !reserved.contains(&ip)
					&& !matches!(ep.addr,std::net::SocketAddr::V6(v) if v.scope_id()!=0),
				"Недопустимый адрес выхода VPN"
			);
		}
		Ok(())
	}

	fn save(&self, dir: &Path) -> Result<()> {
		let mut file = tempfile::NamedTempFile::new_in(dir)?;
		serde_json::to_writer(&mut file, self)?;
		file.as_file().sync_all()?;
		file.persist_noclobber(dir.join(JOURNAL))?;
		#[cfg(unix)]
		fs::File::open(dir)?.sync_all()?;
		Ok(())
	}

	fn read(dir: &Path) -> Result<Self> {
		let path = dir.join(JOURNAL);
		let meta = path.symlink_metadata()?;
		ensure!(
			meta.is_file() && meta.len() <= 16384,
			"Некорректный журнал VPN"
		);
		let record: Self = serde_json::from_slice(&fs::read(path)?)?;
		record.validate()?;
		Ok(record)
	}
}

fn restore_with(dir: &Path, cleanup: impl FnOnce(&Record) -> Result<()>) -> Result<()> {
	let path = dir.join(JOURNAL);
	if !path.try_exists()? {
		return Ok(());
	}
	let record = Record::read(dir)?;
	cleanup(&record)?;
	fs::remove_file(path)?;
	Ok(())
}

pub fn restore(dir: &Path) -> Result<()> {
	restore_with(dir, |r| native::restore(&r.id, &r.endpoints))
}

struct Tunnel {
	stop: CancellationToken,
	task: JoinHandle<Result<()>>,
}

impl Tunnel {
	fn launch(vpn: Arc<Vpn>, device: tun_rs::AsyncDevice) -> Self {
		let stop = CancellationToken::new();
		let token = stop.clone();
		let task = tokio::spawn(async move { vpn.run(tun::Device(device), token).await });
		Self { stop, task }
	}

	async fn stop(mut self) {
		self.stop.cancel();
		let _ = (&mut self.task).await;
	}
}

impl Drop for Tunnel {
	fn drop(&mut self) {
		self.stop.cancel();
	}
}

const PARALLEL: u32 = 8;

struct Platform {
	id: String,
	apps: Arc<Vec<PathBuf>>,
	slots: Arc<Semaphore>,
}

impl Platform {
	async fn execute<T: Send + 'static>(
		&self,
		work: impl FnOnce() -> T + Send + 'static,
	) -> Result<T> {
		let slot = self.slots.clone().acquire_owned().await?;
		Ok(spawn_blocking(move || {
			let _slot = slot;
			work()
		})
		.await?)
	}

	async fn drain(&self) {
		// Отмена потока TUN не прерывает системный вызов в spawn_blocking.
		let _slots = self.slots.acquire_many(PARALLEL).await;
	}
}

#[async_trait::async_trait]
impl SplitPlatform for Platform {
	async fn app_match(&self, flow: Flow) -> AppMatch {
		// На адресах системного DNS виден сокет резолвера, а не инициатор запроса.
		if flow.dst.port() == 53
			&& [DNS4, DNS6]
				.iter()
				.any(|addr| addr.parse::<IpAddr>() == Ok(flow.dst.ip()))
		{
			return AppMatch::Unknown;
		}
		let apps = self.apps.clone();
		self.execute(move || native::app_match(flow, &apps))
			.await
			.unwrap_or(AppMatch::Unknown)
	}

	async fn tcp(&self, dst: SocketAddr) -> Result<Direct<TcpSocket>> {
		let id = self.id.clone();
		self.execute(move || native::tcp(&id, dst)).await?
	}

	async fn udp(&self, dst: SocketAddr) -> Result<Direct<UdpSocket>> {
		let id = self.id.clone();
		self.execute(move || native::udp(&id, dst)).await?
	}
}

#[cfg(windows)]
pub(crate) fn local_exe(path: &Path) -> bool {
	use std::path::{Component, Prefix};
	matches!(path.components().next(),Some(Component::Prefix(prefix))
		if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
		&& path
			.extension()
			.is_some_and(|s| s.eq_ignore_ascii_case("exe"))
}

pub(super) fn split_options(o: &Options) -> Result<Option<(SplitRules, Vec<PathBuf>)>> {
	if o.vpn_mode == SplitMode::All {
		return Ok(None);
	}
	let mut apps = Vec::new();
	for name in o.vpn_apps.lines().map(str::trim).filter(|s| !s.is_empty()) {
		let path = Path::new(name);
		ensure!(path.is_absolute(), "Укажите полный путь к приложению");
		#[cfg(windows)]
		ensure!(local_exe(path), "Укажите локальный файл .exe");
		let path = path
			.canonicalize()
			.with_context(|| format!("Не удалось открыть приложение {name}"))?;
		#[cfg(windows)]
		ensure!(local_exe(&path), "Укажите локальный файл .exe");
		let meta = path.metadata()?;
		ensure!(meta.is_file(), "Укажите файл приложения");
		#[cfg(target_os = "linux")]
		{
			use std::os::unix::fs::PermissionsExt;
			ensure!(
				meta.permissions().mode() & 0o111 != 0,
				"Файл приложения не исполняемый"
			);
		}
		if !apps.contains(&path) {
			apps.push(path);
		}
	}
	Ok(Some((
		SplitRules::parse(o.vpn_mode, !apps.is_empty(), &o.vpn_targets)?,
		apps,
	)))
}

pub struct Session {
	platform: Option<Arc<Platform>>,
	vpn: Arc<Vpn>,
	record: Record,
	tunnel: Option<Tunnel>,
}

fn options(o: &Options) -> Result<tun::Options> {
	ensure!(
		!o.system_proxy && !o.system_dns,
		"Отключите системные прокси и DNS в настройках Desktop"
	);
	Ok(tun::Options {
		listener: o.vpn_listener.trim().to_owned(),
		routes: o
			.vpn_routes
			.lines()
			.map(str::trim)
			.filter(|s| !s.is_empty())
			.map(str::to_owned)
			.collect(),
		sources: vec![format!("{V4}/32").parse()?, format!("{V6}/128").parse()?],
		exclude: vec![],
		mtu: MTU,
	})
}

impl Session {
	pub async fn start(dir: &Path, doc: &noyalib::Value, o: &Options) -> Result<Self> {
		ensure!(!pending(dir), "Сначала восстановите сеть");
		let cfg = retriever_core::parse(doc)?;
		let options = options(o)?;
		let id = Record::session_id()?;
		let (vpn, platform) = match split_options(o)? {
			None => (Vpn::prepare(cfg, options).await?, None),
			Some((rules, apps)) => {
				let platform = Arc::new(Platform {
					id: id.clone(),
					apps: Arc::new(apps),
					slots: Arc::new(Semaphore::new(PARALLEL as usize)),
				});
				(
					Vpn::prepare_split(cfg, options, rules, platform.clone()).await?,
					Some(platform),
				)
			}
		};
		let vpn = Arc::new(vpn);
		let record = Record::new(id, vpn.endpoints())?;
		#[cfg(target_os = "linux")]
		let split = platform.is_some();
		let session = record.clone();
		let dir = dir.to_owned();
		let device = spawn_blocking(move || {
			native::preflight()?;
			// Журнал фиксируется до первой операции, меняющей сетевое состояние.
			session.save(&dir)?;
			match native::start(
				&session.id,
				&session.endpoints,
				#[cfg(target_os = "linux")]
				split,
			) {
				Ok(device) => Ok(device),
				Err(error) => {
					if let Err(cleanup) = restore(&dir) {
						bail!(
							"Не удалось включить VPN: {error:#}. Восстановление сети: {cleanup:#}"
						);
					}
					Err(error)
				}
			}
		})
		.await??;
		let tunnel = Some(Tunnel::launch(vpn.clone(), device));
		Ok(Self {
			platform,
			vpn,
			record,
			tunnel,
		})
	}

	#[cfg(all(test, target_os = "linux"))]
	pub(crate) async fn interrupt(&mut self) {
		self.tunnel.take().unwrap().stop().await;
	}

	pub fn failed(&self) -> bool {
		self.tunnel.as_ref().is_none_or(|t| t.task.is_finished())
	}

	async fn stop_tunnel(&mut self) {
		if let Some(tunnel) = self.tunnel.take() {
			tunnel.stop().await;
		}
		if let Some(platform) = &self.platform {
			platform.drain().await;
		}
	}

	pub async fn resume(&mut self) -> Result<()> {
		self.stop_tunnel().await;
		#[cfg(target_os = "linux")]
		let split = self.platform.is_some();
		let record = self.record.clone();
		let device = spawn_blocking(move || {
			native::resume(
				&record.id,
				&record.endpoints,
				#[cfg(target_os = "linux")]
				split,
			)
		})
		.await??;
		self.vpn.recover();
		self.tunnel = Some(Tunnel::launch(self.vpn.clone(), device));
		Ok(())
	}

	pub async fn stop(mut self, dir: &Path) -> Result<()> {
		self.stop_tunnel().await;
		self.vpn.close().await;
		// В активной сессии идентификатор берётся из памяти, даже если
		// файл оказался повреждён после запуска.
		let path = dir.join(JOURNAL);
		spawn_blocking(move || {
			native::restore(&self.record.id, &self.record.endpoints)?;
			if path.try_exists()? {
				fs::remove_file(path)?;
			}
			Ok::<_, anyhow::Error>(())
		})
		.await?
		.context("Не удалось восстановить сеть после VPN")
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[tokio::test]
	async fn system_resolver_is_not_the_original_application() -> Result<()> {
		let platform = Platform {
			id: Record::session_id()?,
			apps: Arc::new(vec![std::env::current_exe()?]),
			slots: Arc::new(Semaphore::new(0)),
		};
		for (client, dns) in [(V4, DNS4), (V6, DNS6)] {
			for udp in [false, true] {
				let flow = Flow {
					src: SocketAddr::new(client.parse()?, 12345),
					dst: SocketAddr::new(dns.parse()?, 53),
					udp,
				};
				let owner = tokio::time::timeout(
					std::time::Duration::from_secs(1),
					platform.app_match(flow),
				)
				.await?;
				assert_eq!(owner, AppMatch::Unknown);
			}
		}
		Ok(())
	}

	#[test]
	fn old_preferences_stay_full_tunnel_and_split_requires_an_executable() -> Result<()> {
		let mut options: Options = serde_json::from_str(r#"{"vpn":true,"vpnListener":"old"}"#)?;
		assert_eq!(options.vpn_mode, SplitMode::All);
		options.vpn_apps = "relative".into();
		assert!(split_options(&options)?.is_none());
		options.vpn_mode = SplitMode::Include;
		assert!(split_options(&options).is_err());
		let dir = tempfile::tempdir()?;
		options.vpn_apps = dir.path().to_string_lossy().into_owned();
		assert!(split_options(&options).is_err());
		let binary = std::env::current_exe()?.canonicalize()?;
		options.vpn_apps = binary.to_string_lossy().into_owned();
		let back: Options = serde_json::from_slice(&serde_json::to_vec(&options)?)?;
		assert_eq!(back, options);
		assert_eq!(split_options(&back)?.unwrap().1, [binary]);
		options.vpn_targets = "https://bad.example".into();
		assert!(split_options(&options).is_err());
		Ok(())
	}

	#[test]
	fn recovery_journal_is_exclusive_and_retried_on_failure() -> Result<()> {
		let root = tempfile::tempdir()?;
		let dir = root.path();
		let ep = Endpoint {
			addr: "192.0.2.3:22".parse()?,
			udp: false,
			udp_only: false,
		};
		let record = Record::new(Record::session_id()?, &[ep])?;
		record.save(dir)?;
		assert!(
			Record::new(Record::session_id()?, &[ep])?
				.save(dir)
				.is_err()
		);
		assert!(restore_with(dir, |_| bail!("busy")).is_err());
		assert!(pending(dir));
		restore_with(dir, |r| {
			assert_eq!(r.id, record.id);
			assert_eq!(r.endpoints, [ep]);
			Ok(())
		})?;
		restore_with(dir, |_| panic!("repeated restore"))?;
		assert!(!pending(dir));
		Ok(())
	}

	#[test]
	fn recovery_understands_legacy_and_udp_only_endpoints() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let path = dir.path().join(JOURNAL);
		let legacy = serde_json::json!({"id":"0123456789abcdef", "endpoints":[
			{"addr":"192.0.2.1:3478", "udp":false},
			{"addr":"192.0.2.2:1080", "udp":true}
		]});
		fs::write(&path, serde_json::to_vec(&legacy)?)?;
		let mut record = Record::read(dir.path())?;
		assert!(record.endpoints.iter().all(|e| !e.udp_only));
		assert_eq!(serde_json::to_value(&record)?, legacy);
		let turn = Endpoint {
			udp_only: true,
			..record.endpoints[0]
		};
		record.endpoints.push(turn);
		fs::write(&path, serde_json::to_vec(&record)?)?;
		restore_with(dir.path(), |restored| {
			assert_eq!(restored.endpoints, record.endpoints);
			Ok(())
		})?;
		record.endpoints[2].udp = true;
		fs::write(&path, serde_json::to_vec(&record)?)?;
		assert!(restore_with(dir.path(), |_| panic!()).is_err());
		Ok(())
	}

	#[test]
	fn invalid_recovery_state_never_reaches_native_code() -> Result<()> {
		let root = tempfile::tempdir()?;
		let path = root.path().join(JOURNAL);
		let mut record = Record::new(
			Record::session_id()?,
			&[Endpoint {
				addr: "192.0.2.2:443".parse()?,
				udp: false,
				udp_only: false,
			}],
		)?;
		for ip in [
			"0.0.0.0:443",
			"[ff02::1]:80",
			"192.0.2.2:53",
			"10.218.0.1:80",
		] {
			record.endpoints[0].addr = ip.parse()?;
			fs::write(&path, serde_json::to_vec(&record)?)?;
			assert!(restore_with(root.path(), |_| panic!()).is_err());
		}
		record.endpoints[0].addr = "192.0.2.2:80".parse()?;
		record.id = "--invalid".into();
		fs::write(&path, serde_json::to_vec(&record)?)?;
		assert!(restore_with(root.path(), |_| panic!()).is_err());
		Ok(())
	}
}
