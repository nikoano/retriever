use super::{Connection, HANDSHAKE, Local, Protocol, Relay, Shutdown};
use crate::{config::Login, proxy::udp as socks};
use anyhow::{Context, Result, ensure};
use bytes::{BufMut, Bytes, BytesMut};
use std::{collections::HashMap, io, net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
	io::AsyncReadExt,
	net::{TcpStream, UdpSocket},
	sync::{Mutex, mpsc},
	task::JoinSet,
	time::{Instant, sleep, timeout},
};
use zeroize::Zeroizing;

const MAX_SIZE: usize = 65_507;
const PART: usize = 1100;
const IDLE: Duration = Duration::from_secs(60);

struct Pending {
	created: Instant,
	parts: Vec<Option<Bytes>>,
}

#[derive(Default)]
struct Packets {
	next: u32,
	pending: HashMap<u32, Pending>,
}

impl Packets {
	async fn send(&mut self, conn: &Connection, data: &[u8]) -> Result<()> {
		if data.len() > MAX_SIZE {
			return Ok(());
		}
		self.next = self.next.wrapping_add(1);
		let total = data.len().div_ceil(PART).max(1);
		for n in 0..total {
			// При переходе UDP → TCP у coturn короткая очередь. Одна большая
			// датаграмма не должна заполнить её раньше первой записи в TCP.
			if n != 0 && n.is_multiple_of(16) {
				sleep(Duration::from_millis(1)).await;
			}
			let mut frame = BytesMut::with_capacity(PART + 6);
			frame.put_u32(self.next);
			frame.put_u8(n as u8);
			frame.put_u8(total as u8);
			frame.extend_from_slice(&data[n * PART..data.len().min((n + 1) * PART)]);
			conn.send_datagram(frame.freeze())?;
		}
		Ok(())
	}

	// Потеря фрагмента не задерживает другие датаграммы, включая ответы DNS.
	fn push(&mut self, frame: Bytes) -> Option<Bytes> {
		let (header, _) = frame.split_at_checked(6)?;
		let id = u32::from_be_bytes(header[..4].try_into().ok()?);
		let (n, total) = (header[4] as usize, header[5] as usize);
		let data = frame.slice(6..);
		if n >= total
			|| total > MAX_SIZE.div_ceil(PART)
			|| data.len() > PART
			|| (n + 1 < total && data.len() != PART)
			|| n * PART + data.len() > MAX_SIZE
		{
			return None;
		}
		if !self.pending.is_empty() {
			self.pending
				.retain(|_, p| p.created.elapsed() < Duration::from_secs(2));
		}
		if total == 1 {
			return Some(data);
		}
		if self.pending.len() >= 16 && !self.pending.contains_key(&id) {
			return None;
		}
		let pending = self.pending.entry(id).or_insert_with(|| Pending {
			created: Instant::now(),
			parts: vec![None; total],
		});
		if pending.parts.len() != total {
			return None;
		}
		pending.parts[n] = Some(data);
		if pending.parts.iter().any(Option::is_none) {
			return None;
		}
		let complete = self.pending.remove(&id)?;
		let mut data = BytesMut::with_capacity(PART * total);
		for part in complete.parts.into_iter().flatten() {
			data.extend_from_slice(&part);
		}
		Some(data.freeze())
	}
}

pub(super) async fn serve(conn: Connection, target: SocketAddr) -> Result<()> {
	let socket = UdpSocket::bind(if target.is_ipv4() {
		"0.0.0.0:0"
	} else {
		"[::]:0"
	})
	.await?;
	socket.connect(target).await?;
	let mut ready = conn.open_uni().await?;
	ready.write_all(b"U").await?;
	ready.finish()?;
	forward(conn, socket, IDLE).await
}

async fn forward(conn: Connection, socket: UdpSocket, idle: Duration) -> Result<()> {
	let mut buf = vec![0; 65536];
	let mut packets = Packets::default();
	loop {
		tokio::select! {
			_ = sleep(idle) => return Ok(()),
			data = conn.read_datagram() => {
				if let Some(data) = packets.push(data?) {
					socket.send(&data).await?;
				}
			}
			n = socket.recv(&mut buf) => packets.send(&conn, &buf[..n?]).await?,
		}
	}
}

pub(crate) type Association = (Socket, quinn::RecvStream);

pub(crate) struct Socket {
	conn: Connection,
	sender: Mutex<Packets>,
	receiver: std::sync::Mutex<Packets>,
}

impl Socket {
	pub(crate) async fn send(&self, data: &[u8]) -> Result<()> {
		self.sender.lock().await.send(&self.conn, data).await
	}

	pub(crate) async fn recv(&self, buf: &mut [u8]) -> io::Result<usize> {
		loop {
			let frame = self
				.conn
				.read_datagram()
				.await
				.map_err(|e| io::Error::new(io::ErrorKind::BrokenPipe, e))?;
			if let Some(data) = self.receiver.lock().unwrap().push(frame)
				&& data.len() <= buf.len()
			{
				buf[..data.len()].copy_from_slice(&data);
				return Ok(data.len());
			}
		}
	}
}

impl Drop for Socket {
	fn drop(&mut self) {
		self.conn.close(0u32.into(), b"association closed");
	}
}

impl Relay {
	pub(crate) async fn socks_connection(&self, pinned: Option<SocketAddr>) -> Result<Connection> {
		// В QUIC датаграммы принадлежат соединению, а не потоку. Пул TCP здесь не используется.
		self.connect(pinned, Protocol::Socks5).await
	}
}

pub(crate) async fn associate(conn: Connection, auth: Option<&Login>) -> Result<Association> {
	let (mut send, mut recv) = conn.open_bi().await?;
	send.write_all(b"U").await?;
	send.write_all(&socks::credentials(auth)?).await?;
	send.finish()?;
	let mut status = [0];
	recv.read_exact(&mut status).await?;
	ensure!(status == [0], "TURN receiver rejected UDP ASSOCIATE");
	Ok((
		Socket {
			conn,
			sender: Default::default(),
			receiver: Default::default(),
		},
		recv,
	))
}
// Пустой запрос после U означает отсутствие пароля, иначе ровно один пакет RFC 1929.
fn valid_auth(auth: &[u8]) -> bool {
	match auth {
		[] => true,
		[1, name, rest @ ..] if *name > 0 => rest
			.get(*name as usize)
			.is_some_and(|&pass| pass > 0 && rest.len() == *name as usize + 1 + pass as usize),
		_ => false,
	}
}

pub(super) async fn serve_socks(
	conn: Connection,
	target: SocketAddr,
	mut send: quinn::SendStream,
	mut recv: quinn::RecvStream,
) -> Result<()> {
	let setup = async {
		let auth = Zeroizing::new(recv.read_to_end(513).await?);
		ensure!(valid_auth(&auth), "invalid SOCKS5 authentication frame");
		let tcp = TcpStream::connect(target).await?;
		socks::handshake(&target.to_string(), &auth, tcp).await
	};
	let opened = tokio::select! {
		_ = conn.closed() => return Ok(()),
		result = timeout(HANDSHAKE, setup) => result,
	};
	let Ok(Ok((socket, mut control))) = opened else {
		send.write_all(&[1]).await?;
		send.finish()?;
		return Ok(());
	};
	send.write_all(&[0]).await?;
	tokio::select! {
		_ = control.read_u8() => Ok(()),
		result = forward(conn, socket, socks::IDLE) => result,
	}
}

async fn session(
	relay: Arc<Local>,
	local: Arc<UdpSocket>,
	peer: SocketAddr,
	mut rx: mpsc::Receiver<Bytes>,
) -> Result<()> {
	let conn = relay.open().await?;
	let mut packets = Packets::default();
	loop {
		tokio::select! {
			_ = sleep(IDLE) => return Ok(()),
			data = rx.recv() => {
				let Some(data) = data else {return Ok(())};
				packets.send(&conn, &data).await?;
			}
			data = conn.read_datagram() => {
				if let Some(data) = packets.push(data?) {
					ensure!(local.send_to(&data,peer).await? == data.len(), "short UDP response");
				}
			}
		}
	}
}

pub(super) async fn listen(cfg: Local, shutdown: Shutdown) -> Result<()> {
	let socket = Arc::new(
		UdpSocket::bind(cfg.listen)
			.await
			.context(crate::runtime::Bind("TURN UDP", cfg.listen))?,
	);
	let relay = Arc::new(cfg);
	shutdown.ready().await;
	let mut sessions = JoinSet::new();
	let mut clients = HashMap::new();
	let mut buf = vec![0; 65536];
	loop {
		tokio::select! {
			biased;
			_ = shutdown.stop.cancelled() => return Ok(()),
			Some(result) = sessions.join_next() => {clients.remove(&result?);}
			packet = socket.recv_from(&mut buf) => {
				let (len, peer) = packet?;
				if !peer.ip().is_loopback() || len > MAX_SIZE {
					continue;
				}
				if !clients.contains_key(&peer) && clients.len() >= 32 {
					continue;
				}
				let tx = clients.entry(peer).or_insert_with(|| {
					let (tx, rx) = mpsc::channel(16);
					let relay = relay.clone();
					let socket = socket.clone();
					sessions.spawn(shutdown.active.track_future(async move {
						if let Err(error) = session(relay, socket, peer, rx).await {
							tracing::debug!("TURN UDP session ended: {error:#}");
						}
						peer
					}));
					tx
				});
				if let Ok(slot) = tx.try_reserve() {
					slot.send(Bytes::copy_from_slice(&buf[..len]));
				}
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn socks_requires_one_complete_auth_packet_or_none() -> Result<()> {
		assert!(valid_auth(&[]));
		let mut login = Login {
			username: "u".repeat(255),
			password: "p".repeat(255),
		};
		let mut auth = socks::credentials(Some(&login))?;
		assert_eq!(auth.len(), 513);
		assert!(valid_auth(&auth));
		assert!(!valid_auth(&auth[..512]));
		auth.push(0);
		assert!(!valid_auth(&auth));
		assert!(!valid_auth(&[1, 0, 1, 2]));
		assert!(!valid_auth(&[1, 1, 2, 0]));
		assert!(!valid_auth(&[2, 1, 1, 1, 1]));
		login.password.push('p');
		assert!(socks::credentials(Some(&login)).is_err());
		Ok(())
	}

	#[tokio::test(start_paused = true)]
	async fn incomplete_packets_are_bounded_and_do_not_block_other_datagrams() {
		let mut packets = Packets::default();
		let part = |id: u32, n: u8, total: u8, size: usize| {
			let mut data = BytesMut::new();
			data.put_u32(id);
			data.put_u8(n);
			data.put_u8(total);
			data.resize(size + 6, n);
			data.freeze()
		};
		assert!(packets.push(Bytes::new()).is_none());
		for invalid in [
			part(1, 1, 1, 2),
			part(1, 0, 2, 32),
			part(2, 59, 60, PART),
			part(2, 0, 61, PART),
		] {
			assert!(packets.push(invalid).is_none());
		}
		for id in 0..50 {
			assert!(packets.push(part(id, 0, 2, PART)).is_none());
		}
		assert_eq!(packets.pending.len(), 16);
		assert_eq!(packets.push(part(100, 0, 1, 5)).unwrap().len(), 5);
		assert!(packets.push(part(0, 1, 3, PART)).is_none());
		assert_eq!(packets.push(part(0, 1, 2, 7)).unwrap().len(), PART + 7);
		tokio::time::advance(Duration::from_secs(3)).await;
		assert!(packets.push(part(101, 0, 1, 7)).is_some());
		assert!(packets.pending.is_empty());
		assert!(packets.push(part(3, 1, 2, 42)).is_none());
		assert_eq!(packets.pending.len(), 1);
		let complete = packets.push(part(3, 0, 2, PART)).unwrap();
		assert_eq!(&complete[PART..], &[1; 42]);
	}
}
