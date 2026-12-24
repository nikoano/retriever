mod direct;
mod process;
use super::{DNS4, DNS6, Endpoint, MTU, ServerPort, V4, V6, server_ports};
use anyhow::{Context, Result, bail, ensure};
pub(super) use direct::{tcp, udp};
pub(super) use process::app_match;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
	collections::BTreeSet,
	ffi::OsString,
	io,
	net::{IpAddr, Ipv4Addr, Ipv6Addr},
	os::windows::{
		ffi::{OsStrExt, OsStringExt},
		fs::MetadataExt,
	},
	path::PathBuf,
	ptr::{null, null_mut},
};
use tun_rs::{AsyncDevice, DeviceBuilder};
use windows_sys::{
	Win32::{
		Foundation::{
			ERROR_FILE_NOT_FOUND, ERROR_NOT_FOUND, FWP_E_FILTER_NOT_FOUND,
			FWP_E_PROVIDER_NOT_FOUND, HANDLE,
		},
		NetworkManagement::{IpHelper::*, Ndis::NET_LUID_LH, WindowsFilteringPlatform::*},
		Networking::WinSock::*,
		System::{Rpc::RPC_C_AUTHN_WINNT, SystemInformation::GetSystemDirectoryW},
		UI::Shell::IsUserAnAdmin,
	},
	core::GUID,
};

const PROVIDER: GUID = GUID::from_u128(0x171aafec_3d78_4bde_951e_5bc3d7499cfa);
const SUBLAYER: GUID = GUID::from_u128(0xc512a6b0_c8d1_47db_ab67_ff1553b1b629);
const DISPLAY: *const u16 = windows_sys::core::w!("Retriever Desktop VPN");

fn check(code: u32) -> Result<()> {
	if code != 0 {
		return Err(io::Error::from_raw_os_error(code as i32).into());
	}
	Ok(())
}

fn elevated() -> Result<()> {
	ensure!(
		unsafe { IsUserAnAdmin() } != 0,
		"Для VPN запустите Retriever Desktop от имени администратора"
	);
	Ok(())
}

fn driver() -> Result<String> {
	let mut path = [0; 1024];
	let n = unsafe { GetSystemDirectoryW(path.as_mut_ptr(), path.len() as u32) } as usize;
	ensure!(
		n > 0 && n < path.len(),
		"Не удалось определить каталог System32"
	);
	let path = PathBuf::from(OsString::from_wide(&path[..n])).join("wintun.dll");
	let file = path
		.symlink_metadata()
		.context("Установите официальный wintun.dll для архитектуры приложения в System32")?;
	ensure!(
		path.is_absolute() && file.is_file() && file.file_attributes() & 0x400 == 0,
		"Нужен обычный файл System32\\wintun.dll"
	);
	Ok(path.to_str().context("Некорректный путь к Wintun")?.into())
}

pub(super) fn preflight() -> Result<()> {
	elevated()?;
	driver()?;
	ensure!(
		Engine::open()?.saved()?.is_none(),
		"Уже действует Kill Switch Retriever. Сначала остановите VPN или восстановите сеть"
	);
	Ok(())
}

pub(super) fn start(id: &str, endpoints: &[Endpoint]) -> Result<AsyncDevice> {
	activate(id, endpoints, false)
}

pub(super) fn resume(id: &str, endpoints: &[Endpoint]) -> Result<AsyncDevice> {
	activate(id, endpoints, true)
}

pub(super) fn restore(id: &str, _endpoints: &[Endpoint]) -> Result<()> {
	elevated()?;
	let engine = Engine::open()?;
	engine.transaction(|| {
		if let Some(saved) = engine.saved()? {
			saved.verify(id)?;
			engine.remove(&saved)?;
		}
		Ok(())
	})
}

fn activate(id: &str, endpoints: &[Endpoint], resume: bool) -> Result<AsyncDevice> {
	elevated()?;
	let owner = owner(id)?;
	ensure!(!endpoints.is_empty(), "Нет выходов для VPN");
	// tun-rs может открыть уже существующий адаптер по имени. Имя не берём из журнала.
	let mut random = [0; 8];
	SystemRandom::new()
		.fill(&mut random)
		.map_err(|_| anyhow::anyhow!("Ошибка генерации имени Wintun"))?;
	let name = format!("Retriever-{:016x}", u64::from_ne_bytes(random));
	let dev = DeviceBuilder::new()
		.name(name)
		.wintun_file(driver()?)
		.mtu(MTU)
		.mtu_v6(MTU)
		.metric(1)
		.ipv4(V4, 32, None)
		.ipv6(V6, 128)
		.build_async()
		.context("Не удалось открыть Wintun с IPv4 и IPv6")?;
	let luid = unsafe { dev.if_luid()?.Value };
	let app = App::current()?;
	let engine = Engine::open()?;
	let rules = rules(endpoints);
	let routes = engine.transaction(|| {
		// Вплоть до Commit прежние фильтры продолжают блокировать выход в физическую сеть.
		let previous = engine.saved()?;
		if let Some(saved) = &previous {
			ensure!(resume, "VPN Retriever уже запущен");
			saved.verify(id)?;
			engine.remove(saved)?;
		}
		let mut hosts = Vec::new();
		for ip in endpoints
			.iter()
			.map(|e| e.addr.ip())
			.collect::<BTreeSet<_>>()
		{
			let row = best_route(ip).context("У Windows нет маршрута к серверу VPN")?;
			let physical = unsafe { row.InterfaceLuid.Value };
			ensure!(
				physical != luid && previous.as_ref().is_none_or(|old| physical != old.luid),
				"Маршрут к серверу зациклен через Wintun"
			);
			if row.DestinationPrefix.PrefixLength != bits(ip) {
				let (gateway, scope) = unpack(row.NextHop)?;
				hosts.push(Host {
					destination: ip,
					gateway,
					scope,
					luid: physical,
				});
			}
		}
		let saved = Saved {
			owner,
			luid,
			hosts,
			filters: rules.len().try_into()?,
		};
		engine.install(&saved)?;
		for (i, rule) in rules.iter().enumerate() {
			engine.add(i as u32, luid, &app, rule)?;
		}
		Ok(saved)
	})?;
	// Запись с точными параметрами наших маршрутов уже хранится в WFP.
	// После сбоя start вызывающий код сможет завершить откат через restore.
	for host in &routes.hosts {
		create_route(&host.row(routes.metric()))?;
	}
	for route in tunnel_routes(luid)? {
		create_route(&route)?;
	}
	dev.set_dns_servers(&[DNS4.parse()?])
		.context("Windows не применила DNS IPv4 на Wintun")?;
	dev.set_dns_servers(&[DNS6.parse()?])
		.context("Windows не применила DNS IPv6 на Wintun")?;
	for ip in [DNS4.parse()?, DNS6.parse()?] {
		ensure!(
			unsafe { best_route(ip)?.InterfaceLuid.Value } == luid,
			"Системный маршрут к DNS не проходит через Wintun"
		);
	}
	for endpoint in endpoints {
		ensure!(
			unsafe { best_route(endpoint.addr.ip())?.InterfaceLuid.Value } != luid,
			"Сервер VPN недоступен вне Wintun"
		);
	}
	Ok(dev)
}

fn owner(id: &str) -> Result<[u8; 32]> {
	ensure!(
		id.len() == 16
			&& id
				.bytes()
				.all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
		"Некорректный идентификатор VPN"
	);
	Ok(Sha256::digest(id.as_bytes()).into())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
	owner: [u8; 32],
	luid: u64,
	hosts: Vec<Host>,
	filters: u32,
}

impl Saved {
	fn verify(&self, id: &str) -> Result<()> {
		ensure!(
			owner(id)? == self.owner && self.luid != 0 && (1..=65536).contains(&self.filters),
			"Запись WFP относится к другой сессии VPN"
		);
		Ok(())
	}
	fn metric(&self) -> u32 {
		// У /32 и /128 приоритет перед обеими половинами маршрута по умолчанию.
		// Метка помогает распознать замену маршрута администратором.
		1024 + u32::from(u16::from_be_bytes([self.owner[0], self.owner[1]])) % 4096
	}
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Host {
	destination: IpAddr,
	gateway: IpAddr,
	scope: u32,
	luid: u64,
}

impl Host {
	fn row(&self, metric: u32) -> MIB_IPFORWARD_ROW2 {
		route(
			self.luid,
			self.destination,
			bits(self.destination),
			sockaddr(self.gateway, self.scope),
			metric,
		)
	}
}

fn bits(ip: IpAddr) -> u8 {
	if ip.is_ipv4() { 32 } else { 128 }
}

fn sockaddr(ip: IpAddr, scope: u32) -> SOCKADDR_INET {
	match ip {
		IpAddr::V4(addr) => SOCKADDR_INET {
			Ipv4: SOCKADDR_IN {
				sin_family: AF_INET,
				sin_addr: IN_ADDR {
					S_un: IN_ADDR_0 {
						S_addr: u32::from_ne_bytes(addr.octets()),
					},
				},
				..Default::default()
			},
		},
		IpAddr::V6(addr) => SOCKADDR_INET {
			Ipv6: SOCKADDR_IN6 {
				sin6_family: AF_INET6,
				sin6_addr: IN6_ADDR {
					u: IN6_ADDR_0 {
						Byte: addr.octets(),
					},
				},
				Anonymous: SOCKADDR_IN6_0 {
					sin6_scope_id: scope,
				},
				..Default::default()
			},
		},
	}
}

fn unpack(addr: SOCKADDR_INET) -> Result<(IpAddr, u32)> {
	unsafe {
		match addr.si_family {
			AF_INET => Ok((
				Ipv4Addr::from(addr.Ipv4.sin_addr.S_un.S_addr.to_ne_bytes()).into(),
				0,
			)),
			AF_INET6 => Ok((
				Ipv6Addr::from(addr.Ipv6.sin6_addr.u.Byte).into(),
				addr.Ipv6.Anonymous.sin6_scope_id,
			)),
			_ => bail!("Windows вернула неизвестное семейство IP"),
		}
	}
}

fn best_route(ip: IpAddr) -> Result<MIB_IPFORWARD_ROW2> {
	let destination = sockaddr(ip, 0);
	let mut index = 0;
	let mut row = MIB_IPFORWARD_ROW2::default();
	let mut source = SOCKADDR_INET::default();
	unsafe {
		check(GetBestInterfaceEx(
			(&raw const destination).cast(),
			&mut index,
		))?;
		check(GetBestRoute2(
			null(),
			index,
			null(),
			&destination,
			0,
			&mut row,
			&mut source,
		))?;
	}
	Ok(row)
}

fn route(
	luid: u64,
	dst: IpAddr,
	prefix: u8,
	next: SOCKADDR_INET,
	metric: u32,
) -> MIB_IPFORWARD_ROW2 {
	let mut row = MIB_IPFORWARD_ROW2::default();
	unsafe { InitializeIpForwardEntry(&mut row) };
	row.InterfaceLuid = NET_LUID_LH { Value: luid };
	row.DestinationPrefix = IP_ADDRESS_PREFIX {
		Prefix: sockaddr(dst, 0),
		PrefixLength: prefix,
	};
	row.NextHop = next;
	row.SitePrefixLength = 0;
	// Маршруты VPN действуют только на этой машине до отключения туннеля.
	row.Loopback = 0;
	row.AutoconfigureAddress = 0;
	row.Publish = 0;
	row.Immortal = 0;
	row.Metric = metric;
	row.Protocol = MIB_IPPROTO_NETMGMT;
	row.Origin = NlroManual;
	row
}

fn tunnel_routes(luid: u64) -> Result<[MIB_IPFORWARD_ROW2; 6]> {
	let v4 = IpAddr::V4(Ipv4Addr::UNSPECIFIED);
	let v6 = IpAddr::V6(Ipv6Addr::UNSPECIFIED);
	// Более специфичные сети локального адаптера не должны перехватывать DNS.
	Ok([
		route(luid, DNS4.parse()?, 32, sockaddr(v4, 0), 0),
		route(luid, DNS6.parse()?, 128, sockaddr(v6, 0), 0),
		route(luid, v4, 1, sockaddr(v4, 0), 0),
		route(
			luid,
			Ipv4Addr::new(128, 0, 0, 0).into(),
			1,
			sockaddr(v4, 0),
			0,
		),
		route(luid, v6, 1, sockaddr(v6, 0), 0),
		route(
			luid,
			Ipv6Addr::from(1u128 << 127).into(),
			1,
			sockaddr(v6, 0),
			0,
		),
	])
}

fn create_route(row: &MIB_IPFORWARD_ROW2) -> Result<()> {
	check(unsafe { CreateIpForwardEntry2(row) }).context("Не удалось добавить маршрут VPN")
}

fn matches_route(row: &MIB_IPFORWARD_ROW2, metric: u32) -> bool {
	row.Metric == metric && row.Protocol == MIB_IPPROTO_NETMGMT && row.Origin == NlroManual
}

fn remove_route(mut row: MIB_IPFORWARD_ROW2) -> Result<()> {
	let metric = row.Metric;
	match unsafe { GetIpForwardEntry2(&mut row) } {
		ERROR_NOT_FOUND | ERROR_FILE_NOT_FOUND => return Ok(()),
		rc => check(rc)?,
	}
	if matches_route(&row, metric) {
		match unsafe { DeleteIpForwardEntry2(&row) } {
			ERROR_NOT_FOUND | ERROR_FILE_NOT_FOUND => (),
			rc => check(rc).context("Не удалось снять маршрут VPN")?,
		}
	}
	Ok(())
}

enum Permit {
	Loopback,
	Adapter,
	Dhcp,
	Neighbor(u16),
	Server(IpAddr, ServerPort),
	Direct(retriever_core::tun::Flow),
	Block,
}

struct Rule {
	v6: bool,
	ale: bool,
	permit: Permit,
}

fn rules(endpoints: &[Endpoint]) -> Vec<Rule> {
	let servers = server_ports(endpoints);
	let mut rules = Vec::new();
	// ALE проверяет приложение, а транспортный слой также блокирует пакеты
	// ранее установленных соединений после изменения маршрутов.
	for v6 in [false, true] {
		for ale in [false, true] {
			let mut push = |permit| rules.push(Rule { v6, ale, permit });
			push(Permit::Loopback);
			push(Permit::Adapter);
			push(Permit::Dhcp);
			if v6 {
				for kind in [133, 135, 136] {
					push(Permit::Neighbor(kind));
				}
			}
			for &(ip, service) in &servers {
				if ip.is_ipv6() == v6 {
					push(Permit::Server(ip, service));
				}
			}
			push(Permit::Block);
		}
	}
	rules
}

fn same_guid(a: GUID, b: GUID) -> bool {
	a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

fn filter_key(i: u32) -> GUID {
	GUID::from_u128(0x87508cfc_c14d_44ee_b0c1_34fd00000000 | u128::from(i))
}

fn condition(
	key: GUID,
	kind: FWP_DATA_TYPE,
	value: FWP_CONDITION_VALUE0_0,
) -> FWPM_FILTER_CONDITION0 {
	FWPM_FILTER_CONDITION0 {
		fieldKey: key,
		matchType: FWP_MATCH_EQUAL,
		conditionValue: FWP_CONDITION_VALUE0 {
			r#type: kind,
			Anonymous: value,
		},
	}
}

fn address(field: GUID, ip: IpAddr, storage: &mut FWP_BYTE_ARRAY16) -> FWPM_FILTER_CONDITION0 {
	match ip {
		IpAddr::V4(v4) => condition(
			field,
			FWP_UINT32,
			FWP_CONDITION_VALUE0_0 {
				uint32: u32::from(v4),
			},
		),
		IpAddr::V6(v6) => {
			storage.byteArray16 = v6.octets();
			condition(
				field,
				FWP_BYTE_ARRAY16_TYPE,
				FWP_CONDITION_VALUE0_0 {
					byteArray16: storage,
				},
			)
		}
	}
}

fn protocol(value: u8) -> FWPM_FILTER_CONDITION0 {
	condition(
		FWPM_CONDITION_IP_PROTOCOL,
		FWP_UINT8,
		FWP_CONDITION_VALUE0_0 { uint8: value },
	)
}

fn port(key: GUID, value: u16) -> FWPM_FILTER_CONDITION0 {
	condition(key, FWP_UINT16, FWP_CONDITION_VALUE0_0 { uint16: value })
}

struct App(*mut FWP_BYTE_BLOB);

impl App {
	fn current() -> Result<Self> {
		let mut filename: Vec<u16> = std::env::current_exe()?.as_os_str().encode_wide().collect();
		filename.push(0);
		let mut app = null_mut();
		check(unsafe { FwpmGetAppIdFromFileName0(filename.as_ptr(), &mut app) })?;
		Ok(Self(app))
	}
}
impl Drop for App {
	fn drop(&mut self) {
		unsafe { FwpmFreeMemory0((&raw mut self.0).cast()) }
	}
}

struct Engine(HANDLE);

impl Drop for Engine {
	fn drop(&mut self) {
		unsafe {
			FwpmEngineClose0(self.0);
		}
	}
}

impl Engine {
	fn open() -> Result<Self> {
		// Статические объекты сохраняются при падении Desktop до явной
		// очистки, остановки Base Filtering Engine или перезагрузки Windows.
		Self::session(None)
	}

	fn session(options: Option<&FWPM_SESSION0>) -> Result<Self> {
		let mut handle = null_mut();
		check(unsafe {
			FwpmEngineOpen0(
				null(),
				RPC_C_AUTHN_WINNT,
				null(),
				options.map_or(null(), std::ptr::from_ref),
				&mut handle,
			)
		})
		.context("Не удалось открыть Windows Filtering Platform")?;
		Ok(Self(handle))
	}

	fn transaction<T>(&self, action: impl FnOnce() -> Result<T>) -> Result<T> {
		check(unsafe { FwpmTransactionBegin0(self.0, 0) })?;
		let result = action().and_then(|value| {
			check(unsafe { FwpmTransactionCommit0(self.0) })?;
			Ok(value)
		});
		if result.is_err() {
			unsafe {
				FwpmTransactionAbort0(self.0);
			}
		}
		result.context("Ошибка транзакции Kill Switch Windows")
	}

	fn saved(&self) -> Result<Option<Saved>> {
		let mut provider = null_mut();
		let rc = unsafe { FwpmProviderGetByKey0(self.0, &PROVIDER, &mut provider) };
		if rc == FWP_E_PROVIDER_NOT_FOUND as u32 {
			return Ok(None);
		}
		check(rc)?;
		let data = unsafe { (*provider).providerData };
		let saved = if data.data.is_null() || data.size > 65536 {
			Err(anyhow::anyhow!("Повреждена запись Retriever в WFP"))
		} else {
			let bytes = unsafe { std::slice::from_raw_parts(data.data, data.size as usize) };
			serde_json::from_slice(bytes).context("Не удалось прочитать состояние Retriever в WFP")
		};
		unsafe { FwpmFreeMemory0((&raw mut provider).cast()) };
		saved.map(Some)
	}

	fn install(&self, saved: &Saved) -> Result<()> {
		let mut data = serde_json::to_vec(saved)?;
		ensure!(
			data.len() <= 65536 && saved.filters <= 65536,
			"Слишком много выходов VPN"
		);
		let mut key = PROVIDER;
		let provider = FWPM_PROVIDER0 {
			providerKey: key,
			displayData: display(),
			providerData: FWP_BYTE_BLOB {
				data: data.as_mut_ptr(),
				size: data.len() as u32,
			},
			..Default::default()
		};
		let sublayer = FWPM_SUBLAYER0 {
			subLayerKey: SUBLAYER,
			displayData: display(),
			providerKey: &mut key,
			weight: 0xfffe,
			..Default::default()
		};
		unsafe {
			check(FwpmProviderAdd0(self.0, &provider, null_mut()))?;
			check(FwpmSubLayerAdd0(self.0, &sublayer, null_mut()))
		}
	}

	fn remove(&self, saved: &Saved) -> Result<()> {
		for host in &saved.hosts {
			remove_route(host.row(saved.metric()))?;
		}
		for row in tunnel_routes(saved.luid)? {
			remove_route(row)?;
		}
		unsafe {
			for i in 0..saved.filters {
				let key = filter_key(i);
				let mut ptr = null_mut();
				let rc = FwpmFilterGetByKey0(self.0, &key, &mut ptr);
				if rc == FWP_E_FILTER_NOT_FOUND as u32 {
					continue;
				}
				check(rc)?;
				let ours = same_guid((*ptr).subLayerKey, SUBLAYER)
					&& !(*ptr).providerKey.is_null()
					&& same_guid(*(*ptr).providerKey, PROVIDER);
				FwpmFreeMemory0((&raw mut ptr).cast());
				ensure!(ours, "Фильтр WFP принадлежит другому приложению");
				check(FwpmFilterDeleteByKey0(self.0, &key))?;
			}
			check(FwpmSubLayerDeleteByKey0(self.0, &SUBLAYER))?;
			check(FwpmProviderDeleteByKey0(self.0, &PROVIDER))
		}
	}

	fn add(&self, index: u32, luid: u64, app: &App, rule: &Rule) -> Result<()> {
		rule.with_filter(index, luid, app.0, |filter| {
			check(unsafe { FwpmFilterAdd0(self.0, filter, null_mut(), null_mut()) })
		})
	}
}

impl Rule {
	fn with_filter<T>(
		&self,
		index: u32,
		mut luid: u64,
		app: *mut FWP_BYTE_BLOB,
		apply: impl FnOnce(&FWPM_FILTER0) -> T,
	) -> T {
		let mut conditions = Vec::new();
		let mut addr6 = FWP_BYTE_ARRAY16::default();
		let mut local6 = FWP_BYTE_ARRAY16::default();
		match self.permit {
			Permit::Loopback => {
				let mut flags = condition(
					FWPM_CONDITION_FLAGS,
					FWP_UINT32,
					FWP_CONDITION_VALUE0_0 {
						uint32: FWP_CONDITION_FLAG_IS_LOOPBACK,
					},
				);
				flags.matchType = FWP_MATCH_FLAGS_ALL_SET;
				conditions.push(flags);
			}
			Permit::Adapter => conditions.push(condition(
				FWPM_CONDITION_IP_LOCAL_INTERFACE,
				FWP_UINT64,
				FWP_CONDITION_VALUE0_0 { uint64: &mut luid },
			)),
			Permit::Dhcp => {
				conditions.push(protocol(17));
				conditions.push(port(
					FWPM_CONDITION_IP_LOCAL_PORT,
					if self.v6 { 546 } else { 68 },
				));
				conditions.push(port(
					FWPM_CONDITION_IP_REMOTE_PORT,
					if self.v6 { 547 } else { 67 },
				));
			}
			Permit::Neighbor(kind) => {
				conditions.push(protocol(58));
				conditions.push(port(FWPM_CONDITION_IP_LOCAL_PORT, kind));
			}
			Permit::Server(ip, service) => {
				if self.ale {
					conditions.push(condition(
						FWPM_CONDITION_ALE_APP_ID,
						FWP_BYTE_BLOB_TYPE,
						FWP_CONDITION_VALUE0_0 { byteBlob: app },
					));
				}
				conditions.push(address(FWPM_CONDITION_IP_REMOTE_ADDRESS, ip, &mut addr6));
				let (proto, number) = match service {
					ServerPort::Tcp(n) => (6, Some(n)),
					ServerPort::Udp(n) => (17, Some(n)),
					ServerPort::SocksUdp => (17, None),
				};
				conditions.push(protocol(proto));
				let mut remote = port(FWPM_CONDITION_IP_REMOTE_PORT, number.unwrap_or(53));
				if number.is_none() {
					remote.matchType = FWP_MATCH_NOT_EQUAL;
				}
				conditions.push(remote);
			}
			Permit::Direct(flow) => {
				if self.ale {
					conditions.push(condition(
						FWPM_CONDITION_ALE_APP_ID,
						FWP_BYTE_BLOB_TYPE,
						FWP_CONDITION_VALUE0_0 { byteBlob: app },
					));
				}
				conditions.push(condition(
					FWPM_CONDITION_IP_LOCAL_INTERFACE,
					FWP_UINT64,
					FWP_CONDITION_VALUE0_0 { uint64: &mut luid },
				));
				conditions.push(address(
					FWPM_CONDITION_IP_LOCAL_ADDRESS,
					flow.src.ip(),
					&mut local6,
				));
				conditions.push(address(
					FWPM_CONDITION_IP_REMOTE_ADDRESS,
					flow.dst.ip(),
					&mut addr6,
				));
				conditions.push(protocol(if flow.udp { 17 } else { 6 }));
				conditions.push(port(FWPM_CONDITION_IP_LOCAL_PORT, flow.src.port()));
				conditions.push(port(FWPM_CONDITION_IP_REMOTE_PORT, flow.dst.port()));
			}
			Permit::Block => (),
		}
		let layer = match (self.ale, self.v6) {
			(true, false) => FWPM_LAYER_ALE_AUTH_CONNECT_V4,
			(true, true) => FWPM_LAYER_ALE_AUTH_CONNECT_V6,
			(false, false) => FWPM_LAYER_OUTBOUND_TRANSPORT_V4,
			(false, true) => FWPM_LAYER_OUTBOUND_TRANSPORT_V6,
		};
		let block = matches!(self.permit, Permit::Block);
		let mut provider = PROVIDER;
		let filter = FWPM_FILTER0 {
			// Ключи временных разрешений назначает BFE. При закрытии прямого
			// потока исчезают только фильтры его динамической сессии.
			filterKey: if matches!(self.permit, Permit::Direct(_)) {
				GUID::default()
			} else {
				filter_key(index)
			},
			providerKey: &mut provider,
			displayData: display(),
			layerKey: layer,
			subLayerKey: SUBLAYER,
			weight: FWP_VALUE0 {
				r#type: FWP_UINT8,
				Anonymous: FWP_VALUE0_0 {
					uint8: if block { 0 } else { 15 },
				},
			},
			action: FWPM_ACTION0 {
				r#type: if block {
					FWP_ACTION_BLOCK
				} else {
					FWP_ACTION_PERMIT
				},
				..Default::default()
			},
			numFilterConditions: conditions.len() as u32,
			filterCondition: if conditions.is_empty() {
				null_mut()
			} else {
				conditions.as_mut_ptr()
			},
			..Default::default()
		};
		// WFP копирует все значения синхронно. LUID, адреса IPv6 и AppId
		// остаются живы до возврата FwpmFilterAdd0.
		apply(&filter)
	}
}

fn display() -> FWPM_DISPLAY_DATA0 {
	FWPM_DISPLAY_DATA0 {
		name: DISPLAY.cast_mut(),
		description: null_mut(),
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn check_route_flags(row: &MIB_IPFORWARD_ROW2) {
		assert_eq!(row.Loopback, 0);
		assert_eq!(row.AutoconfigureAddress, 0);
		assert_eq!(row.Publish, 0);
		assert_eq!(row.Immortal, 0);
	}

	#[test]
	fn recovery_checks_session_and_route_identity() -> Result<()> {
		let id = "0123456789abcdef";
		let saved = Saved {
			owner: owner(id)?,
			luid: 23,
			filters: 26,
			hosts: vec![Host {
				luid: 27,
				destination: "2001:db8::1".parse()?,
				gateway: "fe80::1".parse()?,
				scope: 17,
			}],
		};
		let copy: Saved = serde_json::from_slice(&serde_json::to_vec(&saved)?)?;
		copy.verify(id)?;
		assert!(copy.verify("0123456789abcdee").is_err());
		assert!(copy.verify("../../session").is_err());
		let mut host = copy.hosts[0].row(saved.metric());
		check_route_flags(&host);
		assert_eq!(unpack(host.NextHop)?, ("fe80::1".parse()?, 17));
		assert_eq!(host.DestinationPrefix.PrefixLength, 128);
		assert!(matches_route(&host, saved.metric()));
		host.Metric += 1;
		assert!(!matches_route(&host, saved.metric()));
		Ok(())
	}

	#[test]
	fn both_families_capture_dns_and_both_halves_of_the_internet() -> Result<()> {
		let rows = tunnel_routes(51)?;
		for (row, (dst, prefix)) in rows.into_iter().zip([
			(DNS4, 32),
			(DNS6, 128),
			("0.0.0.0", 1),
			("128.0.0.0", 1),
			("::", 1),
			("8000::", 1),
		]) {
			check_route_flags(&row);
			assert_eq!(unsafe { row.InterfaceLuid.Value }, 51);
			assert_eq!(row.DestinationPrefix.PrefixLength, prefix);
			assert_eq!(unpack(row.DestinationPrefix.Prefix)?, (dst.parse()?, 0));
			assert!(unpack(row.NextHop)?.0.is_unspecified());
		}
		Ok(())
	}

	#[test]
	fn kill_switch_denies_by_default_and_only_exempts_proxy_destinations() -> Result<()> {
		let endpoints = [
			Endpoint {
				addr: "192.0.2.3:22".parse()?,
				udp: false,
				udp_only: false,
			},
			Endpoint {
				addr: "192.0.2.3:22".parse()?,
				udp: false,
				udp_only: true,
			},
			Endpoint {
				addr: "192.0.2.4:443".parse()?,
				udp: false,
				udp_only: false,
			},
			Endpoint {
				addr: "[2001:db8::b]:3478".parse()?,
				udp: false,
				udp_only: true,
			},
			Endpoint {
				addr: "[2001:db8::a]:1080".parse()?,
				udp: true,
				udp_only: false,
			},
		];
		let rules = rules(&endpoints);
		for v6 in [false, true] {
			for ale in [false, true] {
				let mut blocks = 0;
				let mut exceptions = BTreeSet::new();
				for rule in rules.iter().filter(|r| r.v6 == v6 && r.ale == ale) {
					rule.with_filter(1, 13, null_mut(), |f| unsafe {
						if f.action.r#type == FWP_ACTION_BLOCK {
							blocks += 1;
							assert_eq!(f.numFilterConditions, 0);
							assert_eq!(f.weight.Anonymous.uint8, 0);
							return;
						}
						assert_eq!(f.flags, 0);
						assert_eq!(f.weight.Anonymous.uint8, 15);
						let Permit::Server(..) = rule.permit else {
							return;
						};
						let conditions = std::slice::from_raw_parts(
							f.filterCondition,
							f.numFilterConditions as usize,
						);
						let field = |key| conditions.iter().find(|c| same_guid(c.fieldKey, key));
						assert_eq!(field(FWPM_CONDITION_ALE_APP_ID).is_some(), ale);
						let ip = field(FWPM_CONDITION_IP_REMOTE_ADDRESS)
							.unwrap()
							.conditionValue;
						let ip = if v6 {
							IpAddr::from((*ip.Anonymous.byteArray16).byteArray16)
						} else {
							IpAddr::V4(Ipv4Addr::from(ip.Anonymous.uint32))
						};
						let proto = field(FWPM_CONDITION_IP_PROTOCOL).unwrap();
						let port = field(FWPM_CONDITION_IP_REMOTE_PORT).unwrap();
						assert_eq!(proto.matchType, FWP_MATCH_EQUAL);
						assert!(exceptions.insert((
							ip,
							proto.conditionValue.Anonymous.uint8,
							port.conditionValue.Anonymous.uint16,
							port.matchType,
						)));
					});
				}
				assert_eq!(blocks, 1);
				let expected = if v6 {
					BTreeSet::from([
						("2001:db8::a".parse()?, 6, 1080, FWP_MATCH_EQUAL),
						("2001:db8::a".parse()?, 17, 53, FWP_MATCH_NOT_EQUAL),
						("2001:db8::b".parse()?, 17, 3478, FWP_MATCH_EQUAL),
					])
				} else {
					BTreeSet::from([
						("192.0.2.3".parse()?, 6, 22, FWP_MATCH_EQUAL),
						("192.0.2.3".parse()?, 17, 22, FWP_MATCH_EQUAL),
						("192.0.2.4".parse()?, 6, 443, FWP_MATCH_EQUAL),
					])
				};
				assert_eq!(exceptions, expected);
			}
		}
		Ok(())
	}
}
