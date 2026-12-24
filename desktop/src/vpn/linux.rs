mod apps;

use super::{DNS4, DNS6, Endpoint, MTU, ServerPort, V4, V6, server_ports};
use anyhow::{Context, Result, ensure};
pub(super) use apps::app_match;
use retriever_core::tun::Direct;
use serde_json::Value;
use socket2::SockRef;
use std::{
	collections::BTreeSet,
	fmt::Write as _,
	fs,
	io::Write as _,
	net::{IpAddr, SocketAddr},
	os::unix::fs::{FileTypeExt, MetadataExt},
	path::Path,
	process::{Command, Stdio},
};
use tokio::net::{TcpSocket, UdpSocket};
use tun_rs::{AsyncDevice, DeviceBuilder};

const FIREWALL: &str = "retriever_desktop_vpn";
const RESOLVED: &str = "/run/systemd/resolve/io.systemd.Resolve";
const PROTOCOL: &str = "242";
const PRIORITY: u64 = 1;
const SPLIT_PRIORITY: u64 = 2;

fn mark(id: &str) -> Result<u32> {
	ensure!(
		id.len() == 16
			&& id
				.bytes()
				.all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
		"Некорректный идентификатор VPN"
	);
	Ok(0x8000_0000 | u32::from_str_radix(&id[8..], 16)?)
}

fn direct<T: std::os::fd::AsFd>(id: &str, dst: SocketAddr, socket: T) -> Result<Direct<T>> {
	ensure!(
		!matches!(dst.port(), 0 | 53),
		"Недопустимый порт прямого выхода"
	);
	SockRef::from(&socket)
		.set_mark(mark(id)?)
		.context("Не удалось защитить исходящий сокет VPN")?;
	Ok(Direct {
		socket,
		guard: Box::new(()),
	})
}

pub(super) fn tcp(id: &str, dst: SocketAddr) -> Result<Direct<TcpSocket>> {
	let socket = if dst.is_ipv4() {
		TcpSocket::new_v4()?
	} else {
		TcpSocket::new_v6()?
	};
	direct(id, dst, socket)
}

pub(super) fn udp(id: &str, dst: SocketAddr) -> Result<Direct<UdpSocket>> {
	let socket = std::net::UdpSocket::bind(if dst.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" })?;
	socket.set_nonblocking(true)?;
	direct(id, dst, UdpSocket::from_std(socket)?)
}

fn tool(name: &str) -> Result<Command> {
	for dir in ["/usr/sbin", "/usr/bin", "/sbin", "/bin"] {
		let path = Path::new(dir).join(name);
		if let Ok(meta) = path.metadata() {
			ensure!(
				meta.is_file() && meta.uid() == 0 && meta.mode() & 0o022 == 0,
				"Ненадёжные права на {name}"
			);
			let mut cmd = Command::new(path);
			cmd.env_clear()
				.env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
				.env("LC_ALL", "C")
				.stdin(Stdio::null());
			return Ok(cmd);
		}
	}
	anyhow::bail!("Для VPN требуется {name}")
}

fn execute(name: &str, args: &[&str]) -> Result<Vec<u8>> {
	let out = tool(name)?.args(args).output()?;
	ensure!(
		out.status.success(),
		"Ошибка {name} при настройке VPN. Проверьте права на управление сетью"
	);
	Ok(out.stdout)
}

fn ip(args: &[&str]) -> Result<()> {
	execute("ip", args).map(drop)
}

fn inspect(family: &str, args: &[&str]) -> Result<Vec<Value>> {
	let cmd = [&[family, "-N", "-j", "-details"][..], args].concat();
	Ok(serde_json::from_slice(&execute("ip", &cmd)?)?)
}

fn nft(script: &str) -> Result<()> {
	let mut cmd = tool("nft")?
		.args(["-f", "-"])
		.stdin(Stdio::piped())
		.stdout(Stdio::null())
		.stderr(Stdio::null())
		.spawn()?;
	let written = cmd
		.stdin
		.take()
		.context("stdin nft")?
		.write_all(script.as_bytes());
	let result = cmd.wait()?;
	written?;
	ensure!(
		result.success(),
		"Не удалось применить правила Kill Switch в nftables"
	);
	Ok(())
}

fn firewall() -> Result<Option<Value>> {
	let data: Value = serde_json::from_slice(&execute("nft", &["-j", "list", "tables"])?)?;
	let tables = data["nftables"]
		.as_array()
		.context("Не удалось прочитать таблицы nftables")?;
	Ok(tables
		.iter()
		.filter_map(|row| row.get("table"))
		.find(|table| table["family"] == "inet" && table["name"] == FIREWALL)
		.cloned())
}

fn check_addresses() -> Result<()> {
	let interfaces: Vec<Value> =
		serde_json::from_slice(&execute("ip", &["-j", "address", "show"])?)?;
	for addr in interfaces
		.iter()
		.filter_map(|i| i["addr_info"].as_array())
		.flatten()
	{
		ensure!(
			![V4, V6, DNS4, DNS6].iter().any(|ip| addr["local"] == *ip),
			"Адрес VPN уже занят другим интерфейсом"
		);
	}
	Ok(())
}

pub(super) fn preflight() -> Result<()> {
	ensure!(
		fs::metadata("/dev/net/tun")
			.context("Недоступен /dev/net/tun")?
			.file_type()
			.is_char_device(),
		"Нужен драйвер TUN"
	);
	ensure!(firewall()?.is_none(), "Таблица Kill Switch уже существует");
	check_addresses()?;
	if Path::new(RESOLVED).try_exists()? {
		tool("resolvectl")?;
	}
	Ok(())
}

struct Session {
	mark: String,
	device: String,
	table: String,
	owner: String,
	servers: BTreeSet<IpAddr>,
}

fn number(value: &Value, expected: &str) -> bool {
	value.as_str() == Some(expected) || value.as_u64().is_some_and(|n| n.to_string() == expected)
}

impl Session {
	fn new(id: &str, endpoints: &[Endpoint]) -> Result<Self> {
		let mark = format!("0x{:x}", mark(id)?);
		let table = 0x5000_0000 | u32::from_str_radix(&id[..7], 16)?;
		Ok(Self {
			mark,
			device: format!("rtv{}", &id[..12]),
			table: table.to_string(),
			owner: format!("Retriever Desktop {id}"),
			servers: endpoints.iter().map(|ep| ep.addr.ip()).collect(),
		})
	}

	fn handle(&self) -> Result<Option<u64>> {
		let Some(table) = firewall()? else {
			return Ok(None);
		};
		ensure!(
			table["comment"] == self.owner,
			"Таблица Kill Switch принадлежит другому сеансу"
		);
		Ok(Some(
			table["handle"]
				.as_u64()
				.context("Нет номера таблицы Kill Switch")?,
		))
	}

	fn guard(
		&self,
		endpoints: &[Endpoint],
		previous: Option<u64>,
		tun: Option<u32>,
		uid: u32,
		split: bool,
	) -> Result<String> {
		let mut rules = String::new();
		// Вся замена одной транзакцией. Отказ nft оставляет прежнюю защиту.
		if let Some(handle) = previous {
			writeln!(rules, "delete table inet handle {handle}")?;
		}
		writeln!(
			rules,
			"create table inet {FIREWALL} {{ comment \"{}\"; }}",
			self.owner
		)?;
		writeln!(
			rules,
			"add chain inet {FIREWALL} guard {{ type filter hook output priority 210; policy drop; }}"
		)?;
		let allow = format!("add rule inet {FIREWALL} guard");
		writeln!(rules, "{allow} meta oifname \"lo\" accept")?;
		if let Some(index) = tun {
			if split {
				// Сверяем метки пакета и сокета. Чужой MARK из netfilter недостаточен.
				let mark = &self.mark;
				writeln!(
					rules,
					"{allow} meta skuid {uid} meta mark {mark} socket mark {mark} meta oif != {index} meta l4proto {{ tcp, udp }} th dport != 53 accept"
				)?;
				// При отсутствии маршрута в main нельзя вернуть сокет в собственный TUN.
				writeln!(rules, "{allow} meta mark {mark} drop")?;
			}
			// После потери интерфейса ядро может переиспользовать его индекс.
			writeln!(
				rules,
				"{allow} meta oifname \"{}\" meta oif {index} accept",
				self.device
			)?;
		}
		ensure!(
			endpoints.iter().all(|e| !matches!(e.addr.port(), 0 | 53)),
			"Недопустимый порт сервера VPN"
		);
		for (addr, service) in server_ports(endpoints) {
			let family = if addr.is_ipv4() { "ip" } else { "ip6" };
			write!(rules, "{allow} meta skuid {uid} {family} daddr {addr} ")?;
			match service {
				ServerPort::Tcp(port) => writeln!(rules, "tcp dport {port} accept")?,
				ServerPort::Udp(port) => writeln!(rules, "udp dport {port} accept")?,
				ServerPort::SocksUdp => writeln!(rules, "udp dport != 53 accept")?,
			}
		}
		writeln!(
			rules,
			"{allow} meta nfproto ipv4 udp sport 68 udp dport 67 accept"
		)?;
		writeln!(
			rules,
			"{allow} meta nfproto ipv6 udp sport 546 udp dport 547 accept"
		)?;
		writeln!(
			rules,
			"{allow} ip6 hoplimit 255 icmpv6 type {{ 133, 135, 136 }} accept"
		)?;
		Ok(rules)
	}

	fn vacant(&self, priority_limit: u64) -> Result<()> {
		for family in ["-4", "-6"] {
			for rule in inspect(family, &["rule", "show"])? {
				let priority = rule["priority"]
					.as_u64()
					.context("Нет приоритета маршрута")?;
				ensure!(
					(priority > priority_limit || priority == 0 && number(&rule["table"], "255"))
						&& !number(&rule["table"], &self.table),
					"Конфликт правил маршрутизации VPN"
				);
			}
			ensure!(
				!inspect(family, &["route", "show", "table", "all"])?
					.iter()
					.any(|r| number(&r["table"], &self.table)),
				"Таблица маршрутизации VPN уже занята"
			);
		}
		Ok(())
	}

	fn direct_policy(&self, family: &str, action: &str, uid: u32) -> Result<()> {
		ip(&[
			family,
			"rule",
			action,
			"priority",
			&PRIORITY.to_string(),
			"iif",
			"lo",
			"fwmark",
			&self.mark,
			"uidrange",
			&format!("{uid}-{uid}"),
			"lookup",
			"main",
			"protocol",
			PROTOCOL,
		])
	}

	fn policy(&self, family: &str, action: &str, priority: u64) -> Result<()> {
		ip(&[
			family,
			"rule",
			action,
			"priority",
			&priority.to_string(),
			"iif",
			"lo",
			"lookup",
			&self.table,
			"protocol",
			PROTOCOL,
		])
	}

	fn exception(&self, action: &str, addr: IpAddr) -> Result<()> {
		let family = if addr.is_ipv4() { "-4" } else { "-6" };
		ip(&[
			family,
			"route",
			action,
			"throw",
			&addr.to_string(),
			"table",
			&self.table,
			"proto",
			PROTOCOL,
		])
	}

	fn install(
		&self,
		endpoints: &[Endpoint],
		previous: Option<u64>,
		uid: u32,
		split: bool,
	) -> Result<AsyncDevice> {
		let priority = if split { SPLIT_PRIORITY } else { PRIORITY };
		self.vacant(priority)?;
		let name = self.device.as_str();
		let links: Vec<Value> = serde_json::from_slice(&execute("ip", &["-j", "link", "show"])?)?;
		ensure!(
			!links.iter().any(|l| l["ifname"] == name),
			"Интерфейс VPN уже существует"
		);
		let dev = DeviceBuilder::new()
			.name(name)
			.mtu(MTU)
			.inherit_enable_state()
			.build_async()?;
		nft(&self.guard(endpoints, previous, Some(dev.if_index()?), uid, split)?)?;
		ip(&["-4", "addr", "add", &format!("{V4}/32"), "dev", name])?;
		ip(&[
			"-6",
			"addr",
			"add",
			&format!("{V6}/128"),
			"dev",
			name,
			"nodad",
		])?;
		ip(&["link", "set", "dev", name, "up"])?;
		// throw продолжает поиск в обычных таблицах, в том числе после смены шлюза.
		for &addr in &self.servers {
			self.exception("add", addr)?;
		}
		for (family, src) in [("-4", V4), ("-6", V6)] {
			ip(&[
				family,
				"route",
				"add",
				"table",
				&self.table,
				"default",
				"dev",
				name,
				"src",
				src,
				"proto",
				PROTOCOL,
			])?;
			if split {
				self.direct_policy(family, "add", uid)?;
			}
			self.policy(family, "add", priority)?;
		}
		// resolved удаляет параметры этого канала вместе с непостоянным TUN.
		if Path::new(RESOLVED).try_exists()? {
			execute("resolvectl", &["dns", name, DNS4, DNS6])?;
			execute("resolvectl", &["domain", name, "~."])?;
		}
		Ok(dev)
	}

	fn remove_routes(&self) -> Result<()> {
		self.cleanup_routes(false)?;
		self.cleanup_routes(true)
	}

	fn cleanup_routes(&self, verify: bool) -> Result<()> {
		for family in ["-4", "-6"] {
			let rules = inspect(family, &["rule", "show"])?;
			for rule in rules {
				let Some(priority) = rule["priority"].as_u64() else {
					continue;
				};
				if rule["iif"] != "lo"
					|| rule["src"] != "all"
					|| !number(&rule["protocol"], PROTOCOL)
				{
					continue;
				}
				if matches!(priority, PRIORITY | SPLIT_PRIORITY)
					&& number(&rule["table"], &self.table)
				{
					ensure!(!verify, "Не удалено правило маршрутизации VPN");
					self.policy(family, "del", priority)?;
				} else if priority == PRIORITY
					&& number(&rule["table"], "254")
					&& rule["fwmark"] == self.mark
					&& rule["uid_start"] == rule["uid_end"]
					&& let Some(uid) = rule["uid_start"].as_u64()
				{
					ensure!(!verify, "Не удалено правило прямого выхода VPN");
					self.direct_policy(family, "del", uid.try_into()?)?;
				}
			}
			// Основные маршруты исчезают при закрытии FD. Не очищаем таблицу целиком.
			for route in inspect(family, &["route", "show", "table", "all"])? {
				if number(&route["table"], &self.table)
					&& number(&route["protocol"], PROTOCOL)
					&& number(&route["type"], "9")
					&& let Some(addr) = route["dst"].as_str().and_then(|d| d.parse::<IpAddr>().ok())
					&& self.servers.contains(&addr)
				{
					ensure!(!verify, "Не удалён маршрут к серверу VPN");
					self.exception("del", addr)?;
				}
			}
		}
		Ok(())
	}
}

fn uid() -> Result<u32> {
	let status = fs::read_to_string("/proc/self/status")?;
	let value = status
		.lines()
		.find(|line| line.starts_with("Uid:"))
		.and_then(|line| line.split_ascii_whitespace().nth(4))
		.context("Не удалось определить UID сокетов")?;
	Ok(value.parse()?)
}

pub(super) fn start(id: &str, endpoints: &[Endpoint], split: bool) -> Result<AsyncDevice> {
	Session::new(id, endpoints)?.install(endpoints, None, uid()?, split)
}

pub(super) fn resume(id: &str, endpoints: &[Endpoint], split: bool) -> Result<AsyncDevice> {
	let session = Session::new(id, endpoints)?;
	let uid = uid()?;
	let handle = session.handle()?;
	nft(&session.guard(endpoints, handle, None, uid, split)?)?;
	session.remove_routes()?;
	check_addresses()?;
	session.install(endpoints, session.handle()?, uid, split)
}

pub(super) fn restore(id: &str, endpoints: &[Endpoint]) -> Result<()> {
	let session = Session::new(id, endpoints)?;
	// Перезагрузка nftables не удаляет ip rule и маршруты сеанса.
	let handle = session.handle()?;
	session.remove_routes()?;
	if let Some(handle) = handle {
		nft(&format!("delete table inet handle {handle}\n"))?;
	}
	Ok(())
}

#[cfg(test)]
pub(crate) fn isolated() -> Result<bool> {
	const KEY: &str = "RETRIEVER_VPN_ISOLATED_PARENT";
	let Ok(parent) = std::env::var(KEY) else {
		let result = tool("unshare")?
			.args([
				"--net",
				"--mount",
				"--propagation",
				"private",
				"/bin/sh",
				"-ec",
				"mount -t tmpfs tmpfs /run; exec \"$@\"",
				"vpn-test",
			])
			.env(KEY, std::process::id().to_string())
			.env(
				"LD_LIBRARY_PATH",
				std::env::var_os("LD_LIBRARY_PATH").unwrap_or_default(),
			)
			.arg(std::env::current_exe()?)
			.args([
				"--include-ignored",
				"--exact",
				std::thread::current().name().context("test name")?,
			])
			.output()?;
		let out = String::from_utf8_lossy(&result.stdout);
		ensure!(
			result.status.success() && out.contains("1 passed;"),
			"{out}\n{}",
			String::from_utf8_lossy(&result.stderr)
		);
		return Ok(false);
	};
	// Никогда не выполняем проверки сети через интерфейсы или D-Bus хоста.
	for namespace in ["net", "mnt"] {
		let own = fs::read_link(format!("/proc/self/ns/{namespace}"))?;
		for pid in [1, parent.parse::<u32>()?] {
			ensure!(
				own != fs::read_link(format!("/proc/{pid}/ns/{namespace}"))?,
				"unshare failed"
			);
		}
	}
	ensure!(
		fs::read_dir("/run")?.next().is_none(),
		"private /run required"
	);
	let links: Vec<Value> = serde_json::from_slice(&execute("ip", &["-j", "link", "show"])?)?;
	assert!(links.len() == 1 && links[0]["ifname"] == "lo" && links[0]["operstate"] == "DOWN");
	ip(&["link", "set", "lo", "up"])?;

	Ok(true)
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::net::UdpSocket;

	const ID: &str = "0123456789abcdef";

	fn endpoints() -> [Endpoint; 4] {
		[
			Endpoint {
				addr: "198.18.11.33:1080".parse().unwrap(),
				udp: true,
				udp_only: false,
			},
			Endpoint {
				addr: "[2001:db8:32::2]:22".parse().unwrap(),
				udp: false,
				udp_only: false,
			},
			Endpoint {
				addr: "198.18.11.34:3478".parse().unwrap(),
				udp: false,
				udp_only: true,
			},
			Endpoint {
				addr: "[2001:db8:32::3]:3478".parse().unwrap(),
				udp: false,
				udp_only: true,
			},
		]
	}

	#[test]
	fn shared_server_keeps_distinct_tcp_and_udp_ports() -> Result<()> {
		let turn = endpoints()[2];
		let tcp = Endpoint {
			udp_only: false,
			..turn
		};
		let targets = [turn, tcp, turn, tcp];
		let session = Session::new(ID, &targets)?;
		let rules = session.guard(&targets, None, None, 1001, false)?;
		assert_eq!(session.servers.len(), 1);
		assert_eq!(
			rules.matches("198.18.11.34 tcp dport 3478 accept").count(),
			1
		);
		assert_eq!(
			rules.matches("198.18.11.34 udp dport 3478 accept").count(),
			1
		);
		assert!(!rules.contains("udp dport != 53"));
		Ok(())
	}

	#[test]
	fn only_the_current_tun_and_server_endpoints_bypass_the_drop() -> Result<()> {
		let mut targets = endpoints();
		let session = Session::new(ID, &targets)?;
		let rules = session.guard(&targets, Some(12), Some(17), 1001, false)?;
		assert!(
			rules.starts_with(
				"delete table inet handle 12\ncreate table inet retriever_desktop_vpn"
			)
		);
		assert!(
			rules.contains("policy drop;")
				&& rules.contains("meta oifname \"rtv0123456789ab\" meta oif 17 accept")
		);
		assert!(!rules.contains("socket mark"));
		let split = session.guard(&targets, None, Some(91), 1001, true)?;
		assert!(split.contains("meta skuid 1001 meta mark 0x89abcdef socket mark 0x89abcdef meta oif != 91 meta l4proto { tcp, udp } th dport != 53 accept"));
		assert!(
			!session
				.guard(&targets, None, None, 1001, true)?
				.contains("socket mark")
		);
		assert!(rules.contains("meta skuid 1001 ip daddr 198.18.11.33 tcp dport 1080 accept"));
		assert!(rules.contains("meta skuid 1001 ip daddr 198.18.11.33 udp dport != 53 accept"));
		assert!(rules.contains("meta skuid 1001 ip6 daddr 2001:db8:32::2 tcp dport 22 accept"));
		assert!(!rules.contains("2001:db8:32::2 udp") && !rules.contains("established"));
		for ip in ["ip daddr 198.18.11.34", "ip6 daddr 2001:db8:32::3"] {
			assert_eq!(rules.matches(ip).count(), 1);
			assert!(rules.contains(&format!("meta skuid 1001 {ip} udp dport 3478 accept")));
		}
		targets[0].addr.set_port(53);
		assert!(session.guard(&targets, None, None, 1001, false).is_err());
		for invalid in [
			"",
			"0123456789ABcdef",
			"0\nflush ruleset;",
			"123456789abcdef",
			"123456789abcdef12",
		] {
			assert!(Session::new(invalid, &targets).is_err());
		}
		Ok(())
	}

	fn outgoing(addr: &str) -> std::io::Result<usize> {
		UdpSocket::bind(if addr.starts_with('[') {
			"[::]:0"
		} else {
			"0.0.0.0:0"
		})?
		.send_to(b"check", addr)
	}

	fn route(addr: &str) -> Result<Value> {
		let reply: Vec<Value> =
			serde_json::from_slice(&execute("ip", &["-j", "route", "get", addr])?)?;
		reply.into_iter().next().context("missing route")
	}

	fn uplink() -> Result<()> {
		ip(&["link", "add", "testnic", "type", "dummy"])?;
		ip(&["addr", "add", "198.18.11.3/24", "dev", "testnic"])?;
		ip(&[
			"-6",
			"addr",
			"add",
			"2001:db8:32::22/64",
			"dev",
			"testnic",
			"nodad",
		])?;
		ip(&["link", "set", "testnic", "up"])?;
		for family in ["-4", "-6"] {
			ip(&[family, "route", "add", "default", "dev", "testnic"])?;
		}
		Ok(())
	}

	#[tokio::test]
	#[ignore = "requires unshare, /dev/net/tun, nftables, iproute2 and network administration rights"]
	async fn isolated_loss_resume_and_cleanup() -> Result<()> {
		if !isolated()? {
			return Ok(());
		}
		uplink()?;
		let targets = endpoints();
		let session = Session::new(ID, &targets)?;
		preflight()?;
		let tun = start(ID, &targets, false)?;
		assert!(preflight().is_err());
		assert_eq!(route("198.18.11.33")?["dev"], "testnic");
		assert_eq!(route("2001:db8:32::2")?["dev"], "testnic");
		for (address, source) in [
			(DNS4, V4),
			(DNS6, V6),
			("192.0.2.77", V4),
			("2001:db8::33", V6),
		] {
			let path = route(address)?;
			assert_eq!(path["dev"], session.device);
			assert_eq!(path["prefsrc"], source);
		}
		let blocked = || {
			outgoing("198.18.11.34:3478").unwrap();
			outgoing("[2001:db8:32::3]:3478").unwrap();
			for target in [
				"198.18.11.34:3479",
				"[2001:db8:32::3]:3479",
				"192.0.2.77:443",
				"[2001:db8::33]:53",
				"198.18.11.33:53",
				"[2001:db8:32::2]:443",
			] {
				assert_eq!(
					outgoing(target).unwrap_err().kind(),
					std::io::ErrorKind::PermissionDenied
				);
			}
		};
		drop(tun);
		blocked();
		outgoing("198.18.11.33:63000")?;
		outgoing("127.0.0.1:5353")?;
		assert!(restore("bbbbbbbbbbbbbbbb", &targets).is_err());
		blocked();
		let next = resume(ID, &targets, false)?;
		assert_eq!(route(DNS4)?["dev"], session.device);
		drop(next);
		blocked();
		// Конфликт при повторной установке не снимает защиту и не удаляет чужой маршрут.
		ip(&[
			"-4",
			"route",
			"add",
			"table",
			&session.table,
			"192.0.2.77",
			"dev",
			"testnic",
		])?;
		assert!(resume(ID, &targets, false).is_err());
		blocked();
		restore(ID, &targets)?;
		restore(ID, &targets)?;
		assert!(firewall()?.is_none());
		assert!(
			inspect("-4", &["route", "show", "table", &session.table])?
				.iter()
				.any(|r| r["dst"] == "192.0.2.77")
		);
		ip(&[
			"-4",
			"route",
			"del",
			"table",
			&session.table,
			"192.0.2.77",
			"dev",
			"testnic",
		])?;
		session.vacant(PRIORITY)?;
		for addr in ["192.0.2.77:443", "[2001:db8::33]:53"] {
			outgoing(addr)?;
		}
		Ok(())
	}

	#[tokio::test]
	#[ignore = "requires unshare, /dev/net/tun, nftables and network administration rights"]
	async fn isolated_restores_after_firewall_reload() -> Result<()> {
		use crate::vpn;
		if !isolated()? {
			return Ok(());
		}
		uplink()?;
		let dir = tempfile::tempdir()?;
		let record = vpn::Record::new(ID.to_owned(), &endpoints())?;
		let session = Session::new(ID, &endpoints())?;
		for split in [true, false] {
			record.save(dir.path())?;
			let tunnel = start(ID, &endpoints(), split)?;
			drop(tunnel);
			nft(&format!("delete table inet {FIREWALL}\n"))?;
			assert!(session.vacant(SPLIT_PRIORITY).is_err());
			vpn::restore(dir.path())?;
			assert!(!vpn::pending(dir.path()));
			session.vacant(SPLIT_PRIORITY)?;
			vpn::restore(dir.path())?;
		}
		Ok(())
	}

	#[tokio::test]
	#[ignore = "requires unshare, /dev/net/tun, nftables and network administration rights"]
	async fn isolated_mark_is_required_for_direct_routes() -> Result<()> {
		if !isolated()? {
			return Ok(());
		}
		uplink()?;
		let session = Session::new(ID, &endpoints())?;
		let tunnel = start(ID, &endpoints(), true)?;
		let own = uid()?;
		for (address, expected) in [
			("192.0.2.77:443", "198.18.11.3"),
			("[2001:db8::33]:443", "2001:db8:32::22"),
		] {
			let dst: SocketAddr = address.parse()?;
			let server = dst.ip().to_string();
			assert_eq!(route(&server)?["dev"], session.device);
			let tcp = tcp(ID, dst)?.socket;
			assert_eq!(SockRef::from(&tcp).mark()?, mark(ID)?);
			let direct = udp(ID, dst)?.socket;
			direct.connect(dst).await?;
			assert_eq!(direct.local_addr()?.ip(), expected.parse::<IpAddr>()?);
			assert_eq!(direct.send(b"direct").await?, 6);
			for (who, dev) in [(own, "testnic"), (own ^ 1, session.device.as_str())] {
				let routes: Vec<Value> = serde_json::from_slice(&execute(
					"ip",
					&[
						"-j",
						"route",
						"get",
						&server,
						"mark",
						&session.mark,
						"uid",
						&who.to_string(),
					],
				)?)?;
				assert_eq!(routes[0]["dev"], dev);
			}
			let dns = SocketAddr::new(dst.ip(), 53);
			assert!(udp(ID, dns).is_err());
			assert!(super::tcp(ID, dns).is_err());
			// Даже при установке SO_MARK вручную DNS не выпускается в физическую сеть.
			let guarded = udp(ID, dst)?.socket;
			assert_eq!(
				guarded.send_to(b"dns", dns).await.unwrap_err().kind(),
				std::io::ErrorKind::PermissionDenied
			);
		}
		drop(tunnel);
		assert!(outgoing("192.0.2.77:443").is_err());
		let tunnel = resume(ID, &endpoints(), true)?;
		assert_eq!(
			udp(ID, "192.0.2.77:443".parse()?)?
				.socket
				.send_to(b"direct", "192.0.2.77:443")
				.await?,
			6
		);
		drop(tunnel);
		restore(ID, &endpoints())?;
		session.vacant(SPLIT_PRIORITY)?;
		assert!(firewall()?.is_none());
		Ok(())
	}

	fn mock_network() -> Result<(AsyncDevice, noyalib::Value)> {
		// Вторая TUN-карта заменяет физический канал. Внешней сети в этом тесте нет.
		let uplink = DeviceBuilder::new().name("testnic").build_async()?;
		ip(&["addr", "add", "198.18.11.3/32", "dev", "testnic"])?;
		ip(&[
			"route",
			"add",
			"default",
			"dev",
			"testnic",
			"src",
			"198.18.11.3",
		])?;
		let doc = retriever_core::engine::document(
			"
upstreams: [{type: http, address: '127.0.0.1:19777'}]
listeners: [{name: apps, type: mixed, listen: '127.0.0.1:17890'}]",
		)?;
		Ok((uplink, doc))
	}

	#[tokio::test]
	#[ignore = "requires unshare, /dev/net/tun, nftables and network administration rights"]
	async fn isolated_udp_when_the_vpn_server_is_down() -> Result<()> {
		use crate::{controller::Options, vpn};
		use retriever_core::tun::SplitMode;
		use tokio::time::{Duration, timeout};
		if !isolated()? {
			return Ok(());
		}
		let (uplink, doc) = mock_network()?;
		let app = std::env::current_exe()?.to_string_lossy().into_owned();
		let root = tempfile::tempdir()?;
		let dst: SocketAddr = "192.0.2.77:443".parse()?;
		for (mode, listed, expected) in [
			(SplitMode::Exclude, app.as_str(), true),
			(SplitMode::Include, app.as_str(), false),
			(SplitMode::Include, "/usr/bin/true", true),
		] {
			let options = Options {
				vpn: true,
				vpn_apps: listed.to_owned(),
				vpn_mode: mode,
				..Default::default()
			};
			let mut session = vpn::Session::start(root.path(), &doc, &options).await?;
			let client = super::UdpSocket::bind("0.0.0.0:0").await?;
			client.connect(dst).await?;
			assert_eq!(client.local_addr()?.ip(), V4.parse::<IpAddr>()?);
			let count = if mode == SplitMode::Exclude { 64u8 } else { 1 };
			let messages: Vec<Vec<u8>> = (0..count)
				.map(|i| vec![i; 1 + usize::from(i) * 3])
				.collect();
			for data in &messages {
				assert_eq!(client.send(data).await?, data.len());
			}
			let next = async || {
				let mut packet = [0u8; 1600];
				loop {
					let n = uplink.recv(&mut packet).await?;
					if n >= 28
						&& packet[0] == 0x45
						&& packet[9] == 17
						&& packet[16..20] == [192, 0, 2, 77]
					{
						return Ok::<_, std::io::Error>(packet[..n].to_vec());
					}
				}
			};
			if expected {
				let mut replies = Vec::new();
				for data in &messages {
					let mut packet = timeout(Duration::from_secs(3), next()).await??;
					assert_eq!(packet[12..16], [198, 18, 11, 3]);
					assert_eq!(packet[22..24], dst.port().to_be_bytes());
					assert_eq!(&packet[28..], data);
					// Перестановка адресов и портов не меняет контрольных сумм IP и UDP.
					for i in 0..4 {
						packet.swap(12 + i, 16 + i);
					}
					packet.swap(20, 22);
					packet.swap(21, 23);
					replies.push(packet);
				}
				for packet in replies {
					assert_eq!(uplink.send(&packet).await?, packet.len());
				}
				let mut buf = [0; 256];
				for data in &messages {
					let received = timeout(Duration::from_secs(3), client.recv(&mut buf)).await??;
					assert_eq!(&buf[..received], data);
				}
				assert!(
					timeout(Duration::from_millis(50), client.recv(&mut buf))
						.await
						.is_err()
				);
				assert!(timeout(Duration::from_millis(50), next()).await.is_err());
			} else {
				assert!(timeout(Duration::from_millis(300), next()).await.is_err());
			}
			session.interrupt().await;
			assert!(outgoing("192.0.2.77:443").is_err());
			session.stop(root.path()).await?;
			assert!(!vpn::pending(root.path()));
		}
		Ok(())
	}

	#[tokio::test]
	#[ignore = "requires unshare, /dev/net/tun, nftables and network administration rights"]
	async fn isolated_tcp_split_preserves_selection_after_resume() -> Result<()> {
		use crate::{controller::Options, vpn};
		use retriever_core::tun::SplitMode;
		use tokio::{
			net::TcpStream,
			time::{Duration, timeout},
		};
		if !isolated()? {
			return Ok(());
		}
		let (uplink, doc) = mock_network()?;
		let options = Options {
			vpn: true,
			vpn_mode: SplitMode::Include,
			vpn_apps: "/usr/bin/true".into(),
			vpn_targets: "203.0.113.0/24".into(),
			..Default::default()
		};
		let root = tempfile::tempdir()?;
		let mut session = vpn::Session::start(root.path(), &doc, &options).await?;
		for n in [77, 78] {
			let check = async {
				let direct = TcpStream::connect(SocketAddr::from(([192, 0, 2, n], 443))).await?;
				assert_eq!(direct.local_addr()?.ip(), V4.parse::<IpAddr>()?);
				let protected = TcpStream::connect(SocketAddr::from(([203, 0, 113, n], 443))).await;
				let next = async || -> Result<[u8; 4]> {
					let mut packet = [0u8; 1600];
					loop {
						let len = uplink.recv(&mut packet).await?;
						if len >= 40
							&& packet[0] == 0x45
							&& packet[9] == 6
							&& packet[33] & 2 != 0
							&& packet[19] == n
						{
							assert_eq!(packet[12..16], [198, 18, 11, 3]);
							assert_eq!(packet[22..24], 443u16.to_be_bytes());
							return Ok(packet[16..20].try_into()?);
						}
					}
				};
				assert_eq!(next().await?, [192, 0, 2, n]);
				// На внешнем интерфейсе виден только SYN для разрешённого адреса.
				assert!(timeout(Duration::from_millis(300), next()).await.is_err());
				drop((protected, direct));
				Ok::<_, anyhow::Error>(())
			};
			timeout(Duration::from_secs(5), check).await??;
			if n == 77 {
				session.interrupt().await;
				session.resume().await?;
			}
		}
		session.stop(root.path()).await?;
		assert!(!vpn::pending(root.path()));
		Ok(())
	}
}
