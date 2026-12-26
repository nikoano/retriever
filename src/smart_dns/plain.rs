use super::{Endpoints, access::Access, wire};
use anyhow::{Context, Result, ensure};
use nix::{
	libc,
	sys::socket::{
		ControlMessage, ControlMessageOwned, MsgFlags, SockaddrStorage, recvmsg, sendmsg,
		setsockopt, sockopt,
	},
};
use serde::Deserialize;
use std::{
	io::{self, IoSlice, IoSliceMut},
	net::SocketAddr,
	os::fd::AsRawFd,
	sync::Arc,
};
use tokio::{io::Interest, net::UdpSocket, sync::Semaphore};

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Config {
	pub enabled: bool,
	pub listen: SocketAddr,
	pub access: Access,
}

impl Default for Config {
	fn default() -> Self {
		Self {
			enabled: true,
			listen: ([127, 0, 0, 1], 53).into(),
			access: Access::default(),
		}
	}
}

impl Config {
	pub(super) fn validate(&self, shared: &Access) -> Result<()> {
		ensure!(
			self.listen.ip().to_canonical().is_loopback()
				|| self.access.restricted()
				|| shared.restricted(),
			"non-loopback plain DNS requires a restricted smartDns.access.allow or smartDns.plain.access.allow"
		);
		Ok(())
	}
}

// Для wildcard адрес ответа должен совпадать с адресом, на который пришёл запрос.
// recv_from теряет эту информацию, а send_to выбирает основной адрес интерфейса.
enum Source {
	Bound,
	V4(libc::in_pktinfo),
	V6(libc::in6_pktinfo),
}

impl Source {
	async fn send_to(
		&self,
		socket: &UdpSocket,
		reply: &[u8],
		peer: SocketAddr,
	) -> io::Result<usize> {
		let addr = SockaddrStorage::from(peer);
		let control = match self {
			Self::Bound => return socket.send_to(reply, peer).await,
			Self::V4(info) => ControlMessage::Ipv4PacketInfo(info),
			Self::V6(info) => ControlMessage::Ipv6PacketInfo(info),
		};
		socket
			.async_io(Interest::WRITABLE, || {
				Ok(sendmsg(
					socket.as_raw_fd(),
					&[IoSlice::new(reply)],
					&[control],
					MsgFlags::empty(),
					Some(&addr),
				)?)
			})
			.await
	}
}

async fn receive(
	socket: &UdpSocket,
	buf: &mut [u8],
	control: &mut [u8],
	wildcard: bool,
) -> io::Result<Option<(usize, SocketAddr, Source)>> {
	if !wildcard {
		let (n, peer) = socket.recv_from(buf).await?;
		return Ok(Some((n, peer, Source::Bound)));
	}
	socket
		.async_io(Interest::READABLE, || {
			let mut slices = [IoSliceMut::new(buf)];
			let msg = recvmsg::<SockaddrStorage>(
				socket.as_raw_fd(),
				&mut slices,
				Some(control),
				MsgFlags::empty(),
			)?;
			if msg
				.flags
				.intersects(MsgFlags::MSG_TRUNC | MsgFlags::MSG_CTRUNC)
			{
				return Ok(None);
			}
			let Some(addr) = msg.address else {
				return Ok(None);
			};
			let peer = if let Some(v4) = addr.as_sockaddr_in() {
				SocketAddr::from(*v4)
			} else if let Some(v6) = addr.as_sockaddr_in6() {
				SocketAddr::from(*v6)
			} else {
				return Ok(None);
			};
			for control in msg.cmsgs()? {
				let source = match control {
					ControlMessageOwned::Ipv4PacketInfo(mut info) => {
						info.ipi_ifindex = 0;
						Source::V4(info)
					}
					ControlMessageOwned::Ipv6PacketInfo(info) => Source::V6(info),
					_ => continue,
				};
				return Ok(Some((msg.bytes, peer, source)));
			}
			Ok(None)
		})
		.await
}

pub(super) async fn udp(addr: SocketAddr, endpoints: Arc<Endpoints>) -> Result<()> {
	let socket = Arc::new(
		UdpSocket::bind(addr)
			.await
			.with_context(|| format!("bind plain DNS UDP {addr}"))?,
	);
	let wildcard = addr.ip().is_unspecified();
	if wildcard {
		if addr.is_ipv4() {
			setsockopt(&*socket, sockopt::Ipv4PacketInfo, &true)?;
		} else {
			setsockopt(&*socket, sockopt::Ipv6RecvPacketInfo, &true)?;
		}
	}
	let mut control = nix::cmsg_space!(libc::in_pktinfo, libc::in6_pktinfo);
	let shutdown = &endpoints.service.net.shutdown;
	let slots = Arc::new(Semaphore::new(256));
	let mut buf = [0; wire::MAX_QUERY + 1];
	shutdown.ready().await;
	tracing::info!("plain DNS listening on udp://{addr}");
	loop {
		let packet = tokio::select! {
			biased;
			_ = shutdown.stop.cancelled() => return Ok(()),
			result = receive(&socket,&mut buf,&mut control,wildcard) => result?,
		};
		let Some((n, peer, source)) = packet else {
			continue;
		};
		if !(12..=wire::MAX_QUERY).contains(&n)
			|| peer.port() == 0
			|| !endpoints.allow_plain(peer.ip())
		{
			continue;
		}
		let Ok(slot) = slots.clone().try_acquire_owned() else {
			continue;
		};
		let socket = socket.clone();
		let service = endpoints.service.clone();
		let query = buf[..n].to_vec();
		shutdown.active.spawn(async move {
			let _slot = slot;
			if let Ok(reply) = wire::udp_answer(&query, &service).await {
				let _ = source.send_to(&socket, &reply, peer).await;
			}
		});
	}
}
