use retriever_core::tun::{AppMatch, Flow};
use std::{
	collections::HashMap,
	fs,
	io::{BufRead, BufReader},
	net::{IpAddr, SocketAddr},
	os::unix::fs::MetadataExt,
	path::{Path, PathBuf},
	sync::Mutex,
	time::{Duration, Instant},
};

const MAX_ROWS: usize = 32768;
const MAX_PIDS: usize = 4096;
const MAX_FDS: usize = 65536;
const DEADLINE: Duration = Duration::from_millis(150);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Socket {
	uid: u32,
	inode: u64,
}

fn address(text: &str) -> Option<SocketAddr> {
	let (ip, port) = text.split_once(':')?;
	let port = u16::from_str_radix(port, 16).ok()?;
	// В procfs шестнадцатеричные адреса записаны 32-битными словами в порядке байтов машины.
	let word = |part: &str| u32::from_str_radix(part, 16).ok().map(u32::to_ne_bytes);
	let ip = match ip.len() {
		8 => IpAddr::from(word(ip)?),
		32 if ip.is_ascii() => {
			let mut bytes = [0; 16];
			for (i, dst) in bytes.as_chunks_mut::<4>().0.iter_mut().enumerate() {
				dst.copy_from_slice(&word(&ip[i * 8..i * 8 + 8])?);
			}
			IpAddr::from(bytes).to_canonical()
		}
		_ => return None,
	};
	Some(SocketAddr::new(ip, port))
}

fn find_socket(
	rows: impl BufRead,
	flow: Flow,
	found: &mut Option<Socket>,
	deadline: Instant,
) -> Option<()> {
	let mut rows = rows.lines();
	rows.next()?.ok()?;
	for (n, row) in rows.enumerate() {
		if n >= MAX_ROWS || (n.is_multiple_of(128) && Instant::now() >= deadline) {
			return None;
		}
		let row = row.ok()?;
		let mut fields = row.split_ascii_whitespace();
		let src = address(fields.nth(1)?)?;
		if src.port() != flow.src.port()
			|| (src.ip() != flow.src.ip() && !(flow.udp && src.ip().is_unspecified()))
		{
			continue;
		}
		let dst = address(fields.next()?)?;
		if dst != flow.dst && !(flow.udp && dst.ip().is_unspecified() && dst.port() == 0) {
			continue;
		}
		// Исключаем неоднозначность SO_REUSEPORT, в том числе у UDP без connect.
		if found.is_some() {
			return None;
		}
		let state = fields.next()?;
		if !(state == "01" || flow.udp && state == "07" || !flow.udp && state == "02") {
			return None;
		}
		let uid = fields.nth(3)?.parse().ok()?;
		let inode = fields.nth(1)?.parse().ok()?;
		if inode == 0 {
			return None;
		}
		*found = Some(Socket { uid, inode });
	}
	Some(())
}

fn socket(flow: Flow, deadline: Instant) -> Option<Socket> {
	let mut found = None;
	let protocol = if flow.udp { "udp" } else { "tcp" };
	// Приложение с dual-stack сокетом может отправлять IPv4 через IPv6-mapped адрес.
	for suffix in ["", "6"] {
		if suffix.is_empty() && flow.src.is_ipv6() {
			continue;
		}
		let file = fs::File::open(format!("/proc/self/net/{protocol}{suffix}")).ok()?;
		find_socket(BufReader::new(file), flow, &mut found, deadline)?;
	}
	found
}

#[derive(Clone, Copy)]
struct Owner {
	pid: u32,
	fd: u32,
}

struct Index {
	uid: u32,
	started: Instant,
	owners: HashMap<u64, Option<Owner>>,
}

impl Index {
	fn scan(uid: u32, deadline: Instant) -> Option<Self> {
		let mut snapshot = Self {
			uid,
			started: Instant::now(),
			owners: HashMap::new(),
		};
		let mut files = 0_usize;
		for (i, p) in fs::read_dir("/proc").ok()?.enumerate() {
			if i >= MAX_PIDS || Instant::now() >= deadline {
				return None;
			}
			let p = p.ok()?;
			let Ok(pid) = p.file_name().to_str()?.parse::<u32>() else {
				continue;
			};
			let Ok(meta) = p.metadata() else { continue };
			if meta.uid() != uid {
				continue;
			}
			let Ok(fds) = fs::read_dir(p.path().join("fd")) else {
				continue;
			};
			for fd in fds {
				files += 1;
				if files > MAX_FDS || (files.is_multiple_of(128) && Instant::now() >= deadline) {
					return None;
				}
				let fd = fd.ok()?;
				let Ok(path) = fs::read_link(fd.path()) else {
					continue;
				};
				let Some(inode) = path
					.to_str()
					.and_then(|s| s.strip_prefix("socket:[")?.strip_suffix(']'))
				else {
					continue;
				};
				let owner = Owner {
					pid,
					fd: fd.file_name().to_str()?.parse().ok()?,
				};
				snapshot
					.owners
					.entry(inode.parse().ok()?)
					.and_modify(|entry| {
						if entry.is_some_and(|existing| existing.pid != pid) {
							*entry = None;
						}
					})
					.or_insert(Some(owner));
			}
		}
		Some(snapshot)
	}
}

fn identify(flow: Flow) -> Option<PathBuf> {
	// Одновременно появившиеся соединения могут использовать один обход /proc,
	// но только если этот обход начался уже после получения конкретного пакета.
	static INDEX: Mutex<Option<Index>> = Mutex::new(None);
	let started = Instant::now();
	let deadline = started + DEADLINE;
	let target = socket(flow, deadline)?;
	let owner = {
		let mut guard = INDEX.lock().ok()?;
		if guard
			.as_ref()
			.is_none_or(|v| v.uid != target.uid || v.started < started)
		{
			*guard = Some(Index::scan(target.uid, deadline)?);
		}
		(*guard.as_ref()?.owners.get(&target.inode)?)?
	};
	let proc = Path::new("/proc").join(owner.pid.to_string());
	let fd = proc.join("fd").join(owner.fd.to_string());
	let exe = proc.join("exe");
	let binary = fs::read_link(&exe).ok()?;
	if !binary.is_absolute() || Instant::now() >= deadline || socket(flow, deadline)? != target {
		return None;
	}
	let resolved = fs::metadata(&binary).ok()?;
	let actual = fs::metadata(&exe).ok()?;
	if (resolved.dev(), resolved.ino()) != (actual.dev(), actual.ino())
		|| fs::read_link(&fd).ok()? != Path::new(&format!("socket:[{}]", target.inode))
		|| fs::read_link(&exe).ok()? != binary
		|| Instant::now() >= deadline
	{
		return None;
	}
	Some(binary)
}

pub(crate) fn app_match(flow: Flow, apps: &[PathBuf]) -> AppMatch {
	match identify(flow) {
		Some(path) if apps.contains(&path) => AppMatch::Yes,
		Some(_) => AppMatch::No,
		None => AppMatch::Unknown,
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use anyhow::Result;
	use socket2::{Domain, Socket as RawSocket, Type};
	use std::net::{TcpListener, TcpStream, UdpSocket};

	#[test]
	fn proc_formats_are_native_words_and_ambiguous_sockets_are_refused() -> Result<()> {
		let hex = |addr: [u8; 4]| format!("{:08X}", u32::from_ne_bytes(addr));
		let v4 = hex([10, 218, 0, 1]);
		let mapped = format!("0000000000000000{}{v4}", hex([0, 0, 255, 255]));
		let src = "10.218.0.1:40000".parse()?;
		assert_eq!(address(&format!("{mapped}:9C40")), Some(src));
		let v6 = format!("000000000000000000000000{}:9C40", hex([0, 0, 0, 1]));
		assert_eq!(address(&v6), Some("[::1]:40000".parse()?));
		let flow = Flow {
			src,
			dst: "192.0.2.55:53".parse()?,
			udp: true,
		};
		let deadline = Instant::now() + DEADLINE;
		let mut found = None;
		let row = format!("header\n1: {v4}:9C40 00000000:0000 07 a b c 1001 0 145\n");
		assert!(find_socket(row.as_bytes(), flow, &mut found, deadline).is_some());
		assert_eq!(
			found,
			Some(Socket {
				uid: 1001,
				inode: 145
			})
		);
		let duplicate = "header\n1: 00000000000000000000000000000000:9C40 00000000000000000000000000000000:0000 07 a b c 1001 0 146\n";
		assert!(find_socket(duplicate.as_bytes(), flow, &mut found, deadline).is_none());
		assert!(find_socket(b"header\n!invalid!".as_slice(), flow, &mut None, deadline).is_none());
		assert!(find_socket(row.as_bytes(), flow, &mut None, Instant::now()).is_none());
		Ok(())
	}

	#[test]
	#[ignore = "requires isolated network namespace and procfs"]
	fn isolated_owned_flows_and_reused_udp_port() -> Result<()> {
		if !super::super::isolated()? {
			return Ok(());
		}
		let executable = [std::env::current_exe()?.canonicalize()?];
		let other = [PathBuf::from("/other-app")];
		for addr in ["127.0.0.1:0", "[::1]:0"] {
			let server = TcpListener::bind(addr)?;
			let client = TcpStream::connect(server.local_addr()?)?;
			let flow = Flow {
				src: client.local_addr()?,
				dst: server.local_addr()?,
				udp: false,
			};
			assert_eq!(app_match(flow, &executable), AppMatch::Yes);
			assert_eq!(app_match(flow, &other), AppMatch::No);
			drop(client);
			assert_eq!(app_match(flow, &executable), AppMatch::Unknown);
			let sender = UdpSocket::bind(addr)?;
			sender.connect(server.local_addr()?)?;
			let flow = Flow {
				src: sender.local_addr()?,
				udp: true,
				..flow
			};
			assert_eq!(app_match(flow, &executable), AppMatch::Yes);
			drop(sender);
			assert_eq!(app_match(flow, &executable), AppMatch::Unknown);
		}
		let bind = |addr: SocketAddr| -> Result<RawSocket> {
			let socket = RawSocket::new(Domain::IPV4, Type::DGRAM, None)?;
			socket.set_reuse_port(true)?;
			socket.bind(&addr.into())?;
			Ok(socket)
		};
		let first = bind("0.0.0.0:0".parse()?)?;
		let local = first.local_addr()?.as_socket().unwrap();
		let flow = Flow {
			src: SocketAddr::new("127.0.0.1".parse()?, local.port()),
			dst: "127.0.0.1:10053".parse()?,
			udp: true,
		};
		assert_eq!(app_match(flow, &executable), AppMatch::Yes);
		let second = bind(local)?;
		assert_eq!(app_match(flow, &executable), AppMatch::Unknown);
		drop(second);
		assert_eq!(app_match(flow, &executable), AppMatch::Yes);
		Ok(())
	}
}
