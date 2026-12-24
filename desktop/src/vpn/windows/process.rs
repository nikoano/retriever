use super::*;
use retriever_core::tun::{AppMatch, Flow};
use std::{
	mem::offset_of,
	os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
	path::Path,
};
use windows_sys::Win32::{
	Foundation::{ERROR_INSUFFICIENT_BUFFER, WAIT_TIMEOUT},
	Globalization::{CSTR_EQUAL, CompareStringOrdinal},
	System::Threading::{
		OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
		QueryFullProcessImageNameW, WaitForSingleObject,
	},
};

pub(crate) fn app_match(flow: Flow, apps: &[PathBuf]) -> AppMatch {
	match image_matches(flow, apps) {
		Some(true) => AppMatch::Yes,
		Some(false) => AppMatch::No,
		None => AppMatch::Unknown,
	}
}

fn image_matches(flow: Flow, apps: &[PathBuf]) -> Option<bool> {
	let pid = process_id(flow)?;
	if pid == 0 || pid == 4 || pid == std::process::id() {
		return None;
	}
	let handle = unsafe {
		OpenProcess(
			PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
			0,
			pid,
		)
	};
	if handle.is_null() {
		return None;
	}
	let process = unsafe { OwnedHandle::from_raw_handle(handle) };
	let mut buffer = vec![0u16; 32768];
	let mut size = buffer.len() as u32;
	if unsafe { QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut size) } == 0 {
		return None;
	}
	let name = PathBuf::from(OsString::from_wide(buffer.get(..size as usize)?));
	// Не открываем UNC-путь по имени чужого процесса.
	path_units(&name)?;
	let path = name.canonicalize().ok()?;
	// PID мог освободиться между снимком таблицы и OpenProcess. Держим
	// дескриптор процесса, перепроверяем поток и не кешируем совпадение.
	if process_id(flow)? != pid
		|| unsafe { WaitForSingleObject(process.as_raw_handle(), 0) } != WAIT_TIMEOUT
	{
		return None;
	}
	let image = path_units(&path)?;
	for app in apps {
		let pattern = path_units(app)?;
		let cmp = unsafe {
			CompareStringOrdinal(
				image.as_ptr(),
				image.len() as i32,
				pattern.as_ptr(),
				pattern.len() as i32,
				1,
			)
		};
		if cmp == 0 {
			return None;
		}
		if cmp == CSTR_EQUAL {
			return Some(true);
		}
	}
	Some(false)
}

fn path_units(p: &Path) -> Option<Vec<u16>> {
	if !p.is_absolute() {
		return None;
	}
	let text = p.to_str()?;
	let text = text.strip_prefix(r"\\?\").unwrap_or(text);
	if !text.as_bytes().get(1..3).is_some_and(|s| s == b":\\")
		|| !text
			.get(text.len().checked_sub(4)?..)?
			.eq_ignore_ascii_case(".exe")
	{
		return None;
	}
	Some(text.encode_utf16().collect())
}

fn table(udp: bool, family: ADDRESS_FAMILY) -> Option<Vec<u32>> {
	// Все поля OWNER_PID выровнены по DWORD. Таблица между вызовами может вырасти.
	let mut buf = vec![0u32; 1024];
	for _ in 0..4 {
		let mut bytes = size_of_val(buf.as_slice()) as u32;
		let rc = unsafe {
			let ptr = buf.as_mut_ptr().cast();
			if udp {
				GetExtendedUdpTable(ptr, &mut bytes, 0, family.into(), UDP_TABLE_OWNER_PID, 0)
			} else {
				GetExtendedTcpTable(
					ptr,
					&mut bytes,
					0,
					family.into(),
					TCP_TABLE_OWNER_PID_ALL,
					0,
				)
			}
		};
		match rc {
			0 if bytes as usize <= size_of_val(buf.as_slice()) => {
				buf.truncate(bytes as usize / 4);
				return Some(buf);
			}
			ERROR_INSUFFICIENT_BUFFER if (4..=16 * 1024 * 1024).contains(&bytes) => {
				buf.resize(bytes.div_ceil(4) as usize, 0)
			}
			_ => return None,
		}
	}
	None
}

// T — структура OWNER_PID соответствующего семейства с полями DWORD и BYTE.
unsafe fn rows<T>(buf: &[u32], offset: usize) -> Option<&[T]> {
	let count = *buf.first()? as usize;
	let bytes = size_of_val(buf).checked_sub(offset)?;
	if count > bytes / size_of::<T>() {
		return None;
	}
	let ptr = unsafe { buf.as_ptr().byte_add(offset).cast::<T>() };
	if !ptr.is_aligned() {
		return None;
	}
	Some(unsafe { std::slice::from_raw_parts(ptr, count) })
}

fn port_number(port: u32) -> u16 {
	u16::from_be(port as u16)
}

fn process_id(flow: Flow) -> Option<u32> {
	find_owner(flow, |family| table(flow.udp, family))
}

fn find_owner(flow: Flow, fetch: impl Fn(ADDRESS_FAMILY) -> Option<Vec<u32>>) -> Option<u32> {
	let mut owner = None;
	if flow.src.is_ipv4() {
		let buf = fetch(AF_INET)?;
		if flow.udp {
			let entries = unsafe {
				rows::<MIB_UDPROW_OWNER_PID>(&buf, offset_of!(MIB_UDPTABLE_OWNER_PID, table))?
			};
			for row in entries {
				let ip = IpAddr::from(row.dwLocalAddr.to_ne_bytes());
				if udp_matches(flow, ip, row.dwLocalPort) {
					observe(&mut owner, row.dwOwningPid)?;
				}
			}
		} else {
			let entries = unsafe {
				rows::<MIB_TCPROW_OWNER_PID>(&buf, offset_of!(MIB_TCPTABLE_OWNER_PID, table))?
			};
			for row in entries {
				if tcp_matches(
					flow,
					IpAddr::from(row.dwLocalAddr.to_ne_bytes()),
					row.dwLocalPort,
					IpAddr::from(row.dwRemoteAddr.to_ne_bytes()),
					row.dwRemotePort,
					row.dwState,
				) {
					observe(&mut owner, row.dwOwningPid)?;
				}
			}
		}
	}
	// Сокеты dual-stack могут обслуживать и IPv4. У UDP таблицы нет
	// удалённой пары, поэтому при конфликте точной и wildcard-привязок
	// выбираем Unknown, даже если одна из них выглядит предпочтительнее.
	let buf = fetch(AF_INET6)?;
	if flow.udp {
		let entries = unsafe {
			rows::<MIB_UDP6ROW_OWNER_PID>(&buf, offset_of!(MIB_UDP6TABLE_OWNER_PID, table))?
		};
		for row in entries {
			if udp_matches(flow, IpAddr::from(row.ucLocalAddr), row.dwLocalPort) {
				observe(&mut owner, row.dwOwningPid)?;
			}
		}
	} else {
		let entries = unsafe {
			rows::<MIB_TCP6ROW_OWNER_PID>(&buf, offset_of!(MIB_TCP6TABLE_OWNER_PID, table))?
		};
		for row in entries {
			if tcp_matches(
				flow,
				IpAddr::from(row.ucLocalAddr),
				row.dwLocalPort,
				IpAddr::from(row.ucRemoteAddr),
				row.dwRemotePort,
				row.dwState,
			) {
				observe(&mut owner, row.dwOwningPid)?;
			}
		}
	}
	owner
}

fn observe(owner: &mut Option<u32>, pid: u32) -> Option<()> {
	if pid == 0 || owner.is_some_and(|value| value != pid) {
		return None;
	}
	*owner = Some(pid);
	Some(())
}

fn udp_matches(flow: Flow, local: IpAddr, port: u32) -> bool {
	port_number(port) == flow.src.port()
		&& (local.is_unspecified() || local.to_canonical() == flow.src.ip())
}

fn tcp_matches(flow: Flow, local: IpAddr, lp: u32, remote: IpAddr, rp: u32, state: u32) -> bool {
	matches!(state as i32, MIB_TCP_STATE_SYN_SENT | MIB_TCP_STATE_ESTAB)
		&& port_number(lp) == flow.src.port()
		&& port_number(rp) == flow.dst.port()
		&& local.to_canonical() == flow.src.ip()
		&& remote.to_canonical() == flow.dst.ip()
}

#[cfg(test)]
mod tests {
	use super::*;

	fn flow(udp: bool) -> Flow {
		Flow {
			src: "10.218.0.1:51111".parse().unwrap(),
			dst: "192.0.2.4:443".parse().unwrap(),
			udp,
		}
	}

	#[test]
	fn tcp_lookup_requires_both_addresses_and_ports_in_a_live_row() {
		let flow = flow(false);
		let src = u32::from_ne_bytes([10, 218, 0, 1]);
		let dst = u32::from_ne_bytes([192, 0, 2, 4]);
		let lp = u32::from(51111u16.to_be());
		let rp = u32::from(443u16.to_be());
		let entries = vec![
			5,
			2,
			src,
			lp,
			dst,
			rp,
			1,
			3,
			src,
			lp,
			dst,
			rp + 1,
			2,
			3,
			src,
			lp,
			dst + 1,
			rp,
			3,
			5,
			src + 1,
			lp,
			dst,
			rp,
			4,
			3,
			src,
			lp,
			dst,
			rp,
			42,
		];
		let result = find_owner(flow, |family| {
			Some(if family == AF_INET {
				entries.clone()
			} else {
				vec![0]
			})
		});
		assert_eq!(result, Some(42));
		let v6 = Flow {
			src: "[2001:db8::1]:51111".parse().unwrap(),
			dst: "[2001:db8::a]:443".parse().unwrap(),
			udp: false,
		};
		assert!(tcp_matches(v6, v6.src.ip(), lp, v6.dst.ip(), rp, 5));
		assert!(!tcp_matches(v6, v6.src.ip(), lp, v6.dst.ip(), rp, 11));
		assert!(!tcp_matches(v6, v6.src.ip(), rp, v6.dst.ip(), lp, 5));
	}

	#[test]
	fn udp_wildcard_requires_one_known_process_across_both_tables() {
		let flow = flow(true);
		let lp = u32::from(51111u16.to_be());
		let local = u32::from_ne_bytes([10, 218, 0, 1]);
		let lookup = |v4: Vec<u32>, v6: Vec<u32>| {
			find_owner(flow, |family| {
				Some(if family == AF_INET {
					v4.clone()
				} else {
					v6.clone()
				})
			})
		};
		assert_eq!(lookup(vec![1, 0, lp, 33], vec![0]), Some(33));
		assert_eq!(
			lookup(vec![1, local, lp, 33], vec![1, 0, 0, 0, 0, 0, lp, 34]),
			None
		);
		assert_eq!(lookup(vec![2, local, lp, 33, 0, lp, 34], vec![0]), None);
		assert_eq!(lookup(vec![1, local, lp, 0], vec![0]), None);
		assert_eq!(lookup(vec![2, 0, lp, 42], vec![0]), None);
		assert_eq!(lookup(vec![0], vec![u32::MAX]), None);
		assert_eq!(find_owner(flow, |_| None), None);
	}

	#[test]
	fn executable_paths_must_be_full_local_paths() {
		let a = path_units(Path::new(r"\\?\C:\Путь\Application.EXE")).unwrap();
		let b = path_units(Path::new(r"c:\путь\application.exe")).unwrap();
		assert_eq!(
			unsafe {
				CompareStringOrdinal(a.as_ptr(), a.len() as i32, b.as_ptr(), b.len() as i32, 1)
			},
			CSTR_EQUAL
		);
		for bad in [r"relative.exe", r"\\server\app.exe", r"C:\file.dll"] {
			assert!(path_units(Path::new(bad)).is_none());
		}
	}
}
