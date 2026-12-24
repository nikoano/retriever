use super::*;
use retriever_core::tun::{Direct, Flow};
use socket2::{Domain, Protocol, Socket, Type};
use std::{cmp::Reverse, net::SocketAddr, os::windows::io::AsRawSocket};
use tokio::net::{TcpSocket, UdpSocket};

struct Route {
	luid: u64,
	index: u32,
	source: IpAddr,
	prefix: u8,
	cost: u64,
}

fn original_route(dst: IpAddr, tunnel: u64) -> Result<Route> {
	let mut table = null_mut();
	let family = if dst.is_ipv4() { AF_INET } else { AF_INET6 };
	check(unsafe { GetIpInterfaceTable(family, &mut table) })?;
	// IP Helper возвращает таблицу за один вызов, с переменным числом строк.
	let entries = unsafe {
		std::slice::from_raw_parts(
			(&raw const (*table).Table).cast::<MIB_IPINTERFACE_ROW>(),
			(*table).NumEntries as usize,
		)
	};
	let selected = entries
		.iter()
		.filter_map(|interface| {
			let luid = unsafe { interface.InterfaceLuid.Value };
			if luid == 0
				|| luid == tunnel
				|| interface.Connected == 0
				|| interface.InterfaceIndex == 0
			{
				return None;
			}
			let mut row = MIB_IPFORWARD_ROW2::default();
			let mut local = SOCKADDR_INET::default();
			// В общей таблице выиграл бы Wintun. Сравниваем лучшие пути каждого
			// оставшегося интерфейса с учётом метрики адаптера и длины префикса.
			let result = unsafe {
				GetBestRoute2(
					&interface.InterfaceLuid,
					0,
					null(),
					&sockaddr(dst, 0),
					0,
					&mut row,
					&mut local,
				)
			};
			if result != 0 || row.Loopback != 0 || unsafe { row.InterfaceLuid.Value } != luid {
				return None;
			}
			let (source, scope) = unpack(local).ok()?;
			if scope != 0 || !unicast(source) || source == dst || dst.is_ipv4() != source.is_ipv4()
			{
				return None;
			}
			Some(Route {
				luid,
				index: interface.InterfaceIndex,
				source,
				prefix: row.DestinationPrefix.PrefixLength,
				cost: u64::from(interface.Metric) + u64::from(row.Metric),
			})
		})
		.min_by_key(|r| (Reverse(r.prefix), r.cost, r.index));
	unsafe { FreeMibTable(table.cast()) };
	selected.context("Нет доступного маршрута вне Wintun")
}

fn unicast(ip: IpAddr) -> bool {
	!ip.is_loopback()
		&& !ip.is_unspecified()
		&& !ip.is_multicast()
		&& ip != Ipv4Addr::BROADCAST
		&& ip.to_canonical() == ip
}

fn unicast_if(index: u32, v6: bool) -> (i32, i32, u32) {
	if v6 {
		(IPPROTO_IPV6, IPV6_UNICAST_IF, index)
	} else {
		(IPPROTO_IP, IP_UNICAST_IF, index.to_be())
	}
}

fn bind(path: &Route, udp: bool) -> Result<Socket> {
	let v6 = path.source.is_ipv6();
	let (kind, proto) = if udp {
		(Type::DGRAM, Protocol::UDP)
	} else {
		(Type::STREAM, Protocol::TCP)
	};
	let socket = Socket::new(
		if v6 { Domain::IPV6 } else { Domain::IPV4 },
		kind,
		Some(proto),
	)?;
	socket.set_nonblocking(true)?;
	socket.set_exclusive_address(true)?;
	if v6 {
		socket.set_only_v6(true)?;
	}
	let (level, option, index) = unicast_if(path.index, v6);
	let rc = unsafe {
		setsockopt(
			socket.as_raw_socket() as SOCKET,
			level,
			option,
			(&raw const index).cast(),
			size_of_val(&index) as i32,
		)
	};
	if rc == SOCKET_ERROR {
		return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }).into());
	}
	socket.bind(&SocketAddr::new(path.source, 0).into())?;
	Ok(socket)
}

// Владелец сессии доступен только на этапе настройки фильтров. После
// передачи в поток через этот тип выполняется только FwpmEngineClose0.
struct Lease {
	_engine: Engine,
}
unsafe impl Send for Lease {}
unsafe impl Sync for Lease {}

fn authorize(id: &str, dst: SocketAddr, udp: bool) -> Result<(Socket, Box<dyn Send + Sync>)> {
	ensure!(
		unicast(dst.ip())
			&& !matches!(dst.port(), 0 | 53)
			&& !matches!(dst,SocketAddr::V6(v6) if v6.scope_id()!=0),
		"Некорректное назначение direct"
	);
	let engine = Engine::session(Some(&FWPM_SESSION0 {
		flags: FWPM_SESSION_FLAG_DYNAMIC,
		..Default::default()
	}))?;
	let saved = engine.saved()?.context("Kill Switch VPN недоступен")?;
	saved.verify(id)?;
	let path = original_route(dst.ip(), saved.luid)?;
	let socket = bind(&path, udp)?;
	let src = socket
		.local_addr()?
		.as_socket()
		.context("Нет адреса direct")?;
	ensure!(
		src.ip() == path.source && src.port() != 0,
		"Адрес direct не закреплён"
	);
	let app = App::current()?;
	engine.transaction(|| {
		let current = engine.saved()?.context("Kill Switch VPN остановлен")?;
		current.verify(id)?;
		ensure!(saved.luid == current.luid, "Wintun уже изменён");
		for ale in [true, false] {
			let rule = Rule {
				v6: dst.is_ipv6(),
				ale,
				permit: Permit::Direct(Flow { src, dst, udp }),
			};
			engine.add(0, path.luid, &app, &rule)?;
		}
		Ok(())
	})?;
	Ok((socket, Box::new(Lease { _engine: engine })))
}

pub(crate) fn tcp(id: &str, dst: SocketAddr) -> Result<Direct<TcpSocket>> {
	let (socket, guard) = authorize(id, dst, false)?;
	Ok(Direct {
		socket: TcpSocket::from_std_stream(socket.into()),
		guard,
	})
}

pub(crate) fn udp(id: &str, dst: SocketAddr) -> Result<Direct<UdpSocket>> {
	let (socket, guard) = authorize(id, dst, true)?;
	Ok(Direct {
		socket: UdpSocket::from_std(socket.into())?,
		guard,
	})
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn outgoing_interface_uses_the_winsock_byte_order() {
		assert_eq!(
			unicast_if(7, false),
			(IPPROTO_IP, IP_UNICAST_IF, 7u32.to_be())
		);
		assert_eq!(unicast_if(7, true), (IPPROTO_IPV6, IPV6_UNICAST_IF, 7));
	}

	#[test]
	fn direct_permissions_are_per_socket_and_never_part_of_the_static_policy() {
		assert!(
			rules(&[])
				.iter()
				.all(|rule| !matches!(rule.permit, Permit::Direct(_)))
		);
		for (src, dst) in [
			("192.0.2.1:61234", "198.51.100.1:443"),
			("[2001:db8::a]:61234", "[2001:db8::b]:443"),
		] {
			let src: SocketAddr = src.parse().unwrap();
			let dst: SocketAddr = dst.parse().unwrap();
			for udp in [false, true] {
				for ale in [false, true] {
					let rule = Rule {
						ale,
						v6: dst.is_ipv6(),
						permit: Permit::Direct(Flow { src, dst, udp }),
					};
					rule.with_filter(0, 42, null_mut(), |f| unsafe {
						assert!(same_guid(f.filterKey, GUID::default()));
						assert!(same_guid(f.subLayerKey, SUBLAYER));
						assert_eq!(f.action.r#type, FWP_ACTION_PERMIT);
						let entries = std::slice::from_raw_parts(
							f.filterCondition,
							f.numFilterConditions as usize,
						);
						let field = |key| entries.iter().find(|c| same_guid(c.fieldKey, key));
						assert!(entries.iter().all(|item| item.matchType == FWP_MATCH_EQUAL));
						assert_eq!(field(FWPM_CONDITION_ALE_APP_ID).is_some(), ale);
						let value = |key| field(key).unwrap().conditionValue.Anonymous;
						assert_eq!(*value(FWPM_CONDITION_IP_LOCAL_INTERFACE).uint64, 42);
						assert_eq!(value(FWPM_CONDITION_IP_LOCAL_PORT).uint16, src.port());
						assert_eq!(value(FWPM_CONDITION_IP_REMOTE_PORT).uint16, dst.port());
						assert_eq!(
							value(FWPM_CONDITION_IP_PROTOCOL).uint8,
							if udp { 17 } else { 6 }
						);
						for (key, ip) in [
							(FWPM_CONDITION_IP_LOCAL_ADDRESS, src.ip()),
							(FWPM_CONDITION_IP_REMOTE_ADDRESS, dst.ip()),
						] {
							match ip {
								IpAddr::V4(addr) => assert_eq!(value(key).uint32, u32::from(addr)),
								IpAddr::V6(addr) => {
									assert_eq!((*value(key).byteArray16).byteArray16, addr.octets())
								}
							}
						}
					});
				}
			}
		}
	}
}
