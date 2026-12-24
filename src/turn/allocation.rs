use super::Transport;
use crate::{BoxIo, config::Login, net};
use anyhow::{Context, Result, bail, ensure};
use bytes::{Buf, BytesMut};
use quinn::{
	AsyncUdpSocket, UdpPoller,
	udp::{RecvMeta, Transmit},
};
use std::{
	io::{self, ErrorKind, IoSliceMut},
	net::SocketAddr,
	path::Path,
	pin::Pin,
	sync::{Arc, Mutex},
	task::{Poll, ready},
	time::Duration,
};
use tokio::{
	io::{AsyncReadExt, AsyncWriteExt},
	net::{TcpStream, UdpSocket},
	sync::{mpsc, oneshot},
	time::{Instant, sleep_until, timeout, timeout_at},
};
use tokio_util::sync::PollSender;
use tracing::{Dispatch, instrument::WithSubscriber};
use turn_client_proto::{
	api::{Transmit as Packet, TurnConfig, TurnEvent, TurnPeerData, TurnPollRet, TurnRecvRet},
	client::TurnClient,
	prelude::*,
	tcp::TurnClientTcp,
	types::{
		Instant as Time, TransportType::Udp, TurnCredentials, stun::message::IntegrityAlgorithm,
	},
	udp::TurnClientUdp,
};

const QUEUE: usize = 128;
const MAX_PACKET: usize = 2048;

#[derive(Debug)]
struct Socket {
	local: SocketAddr,
	peer: SocketAddr,
	tx: mpsc::Sender<Vec<u8>>,
	rx: Mutex<mpsc::Receiver<Vec<u8>>>,
}

#[derive(Debug)]
struct Writer(PollSender<Vec<u8>>);

impl UdpPoller for Writer {
	fn poll_writable(
		mut self: Pin<&mut Self>,
		cx: &mut std::task::Context<'_>,
	) -> Poll<io::Result<()>> {
		ready!(self.0.poll_reserve(cx)).map_err(|_| ErrorKind::BrokenPipe)?;
		// Quinn повторит try_send сам, удерживать место в очереди за этим poller нельзя.
		self.0.abort_send();
		Poll::Ready(Ok(()))
	}
}

impl AsyncUdpSocket for Socket {
	fn local_addr(&self) -> io::Result<SocketAddr> {
		Ok(self.local)
	}

	fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
		Box::pin(Writer(PollSender::new(self.tx.clone())))
	}

	fn try_send(&self, packet: &Transmit<'_>) -> io::Result<()> {
		if packet.destination != self.peer {
			return Err(ErrorKind::PermissionDenied.into());
		}
		if packet.contents.len() > MAX_PACKET || packet.segment_size.is_some() {
			return Err(ErrorKind::InvalidInput.into());
		}
		let slot = self.tx.try_reserve().map_err(|error| match error {
			mpsc::error::TrySendError::Full(_) => ErrorKind::WouldBlock,
			mpsc::error::TrySendError::Closed(_) => ErrorKind::BrokenPipe,
		})?;
		slot.send(packet.contents.to_vec());
		Ok(())
	}

	fn poll_recv(
		&self,
		cx: &mut std::task::Context<'_>,
		bufs: &mut [IoSliceMut<'_>],
		meta: &mut [RecvMeta],
	) -> Poll<io::Result<usize>> {
		let mut rx = self.rx.lock().unwrap();
		loop {
			let data = ready!(rx.poll_recv(cx)).ok_or(ErrorKind::BrokenPipe)?;
			if data.len() > bufs[0].len() {
				continue;
			}
			bufs[0][..data.len()].copy_from_slice(&data);
			meta[0] = RecvMeta {
				addr: self.peer,
				len: data.len(),
				stride: data.len(),
				..Default::default()
			};
			return Poll::Ready(Ok(1));
		}
	}
}

// TCP и TLS относятся только к соединению с TURN. До приёмника всегда идёт UDP.
enum Link {
	Udp(UdpSocket),
	Stream(BoxIo),
}

impl Link {
	async fn read(&mut self, buf: &mut BytesMut) -> Result<usize> {
		match self {
			Self::Udp(socket) => Ok(socket.recv_buf(buf).await?),
			// turn-client-proto 0.8.0 сдвигает данные, если выравнивание ChannelData
			// пришло отдельно от тела. Передаём ему кадр целиком, включая выравнивание.
			Self::Stream(io) => loop {
				if buf.len() >= 4 {
					let size = u16::from_be_bytes([buf[2], buf[3]]) as usize;
					let frame = match buf[0] >> 6 {
						0 if size.is_multiple_of(4) => 20 + size,
						1 => 4 + size.next_multiple_of(4),
						_ => bail!("invalid TURN stream frame"),
					};
					if buf.len() >= frame {
						return Ok(frame);
					}
				}
				buf.reserve(8192);
				ensure!(io.read_buf(buf).await? > 0, "TURN stream closed");
			},
		}
	}

	async fn write(&mut self, data: &[u8]) -> Result<()> {
		match self {
			Self::Udp(socket) => {
				ensure!(
					socket.send(data).await? == data.len(),
					"short TURN datagram"
				);
			}
			Self::Stream(io) => {
				io.write_all(data).await?;
				io.flush().await?;
			}
		}
		Ok(())
	}
}

struct Allocation {
	client: TurnClient,
	link: Link,
	peer: SocketAddr,
	start: Instant,
}

impl Allocation {
	fn now(&self) -> Time {
		Time::ZERO + self.start.elapsed()
	}

	async fn drive(&mut self) -> Result<Instant> {
		while let Some(packet) = self.client.poll_transmit(self.now()) {
			self.link.write(packet.data.as_ref()).await?;
		}
		let TurnPollRet::WaitUntil(wake) = self.client.poll(self.now()) else {
			bail!("TURN allocation closed");
		};
		Ok(self.start + (wake - Time::ZERO))
	}

	fn recv(&mut self, buf: &mut BytesMut, n: usize, tx: &mpsc::Sender<Vec<u8>>) {
		let packet = Packet::new(
			&buf[..n],
			self.client.transport(),
			self.client.remote_addr(),
			self.client.local_addr(),
		);
		let now = self.now();
		if let TurnRecvRet::PeerData(packet) = self.client.recv(packet, now) {
			self.deliver(packet, tx);
		}
		if buf.len() == n {
			buf.clear();
		} else {
			buf.advance(n);
		}
	}

	fn deliver<T: AsRef<[u8]> + std::fmt::Debug>(
		&self,
		packet: TurnPeerData<T>,
		tx: &mpsc::Sender<Vec<u8>>,
	) {
		if packet.transport == Udp
			&& packet.peer == self.peer
			&& (1..=MAX_PACKET).contains(&packet.data().len())
			&& let Ok(slot) = tx.try_reserve()
		{
			slot.send(packet.data().to_vec());
		}
	}

	async fn run(
		&mut self,
		rx: &mut mpsc::Receiver<Vec<u8>>,
		tx: &mpsc::Sender<Vec<u8>>,
		ready: &mut Option<oneshot::Sender<Result<SocketAddr>>>,
	) -> Result<()> {
		let mut read = BytesMut::with_capacity(65536);
		let mut write = Vec::new();
		loop {
			while let Some(event) = self.client.poll_event() {
				match event {
					TurnEvent::AllocationCreated(Udp, _) => {
						self.client.bind_channel(Udp, self.peer, self.now())?;
					}
					TurnEvent::PermissionCreated(Udp, _) => {}
					TurnEvent::ChannelCreated(Udp, peer) if peer == self.peer => {
						if let Some(ready) = ready.take() {
							let (_, local) = self
								.client
								.relayed_addresses()
								.next()
								.context("missing TURN address")?;
							let _ = ready.send(Ok(local));
						}
					}
					TurnEvent::AllocationCreateFailed(_) => bail!("TURN allocation failed"),
					_ => bail!("TURN channel failed: {event:?}"),
				}
			}
			let wake = self.drive().await?;
			tokio::select! {
				_ = sleep_until(wake) => {}
				n = self.link.read(&mut read) => self.recv(&mut read, n?, tx),
				data = rx.recv() => {
					let Some(data) = data else { return Ok(()) };
					if let Some(packet) = self.client.send_to(Udp, self.peer, data, self.now())? {
						write.resize(packet.data.len(), 0);
						self.link.write(packet.write_into(&mut write).data).await?;
					}
				}
			}
		}
	}

	async fn release(&mut self, tx: &mpsc::Sender<Vec<u8>>) -> Result<()> {
		self.client.delete(self.now())?;
		let mut buf = BytesMut::with_capacity(65536);
		loop {
			while self.client.poll_event().is_some() {}
			let Ok(wake) = self.drive().await else {
				return Ok(());
			};
			tokio::select! {
				_ = sleep_until(wake) => {}
				n = self.link.read(&mut buf) => self.recv(&mut buf, n?, tx),
			}
		}
	}
}

pub(super) async fn allocate(
	addr: SocketAddr,
	peer: SocketAddr,
	auth: &Login,
	expires: Option<Instant>,
	transport: Transport,
	name: &str,
	ca_file: Option<&Path>,
) -> Result<Arc<dyn AsyncUdpSocket>> {
	let deadline = Instant::now() + net::CONNECT_TIMEOUT;
	let mut config = TurnConfig::new(TurnCredentials::new(&auth.username, &auth.password));
	config.set_address_family((&peer).into());
	config.add_supported_integrity(IntegrityAlgorithm::Sha256);
	let (link, client) = match transport {
		Transport::Udp => {
			let socket = UdpSocket::bind(if addr.is_ipv4() {
				"0.0.0.0:0"
			} else {
				"[::]:0"
			})
			.await?;
			socket.connect(addr).await?;
			let client = TurnClientUdp::allocate(socket.local_addr()?, addr, config);
			(Link::Udp(socket), TurnClient::from(client))
		}
		Transport::Tcp | Transport::Tls => {
			let socket = timeout_at(deadline, TcpStream::connect(addr)).await??;
			socket.set_nodelay(true)?;
			let client = TurnClientTcp::allocate(socket.local_addr()?, addr, config);
			let stream: BoxIo = if matches!(transport, Transport::Tls) {
				let tls = net::client_tls(ca_file)?;
				let io = timeout_at(deadline, tls.connect(name.to_owned().try_into()?, socket))
					.await?
					.context("TURN TLS")?;
				Box::new(io)
			} else {
				Box::new(socket)
			};
			(Link::Stream(stream), TurnClient::from(client))
		}
	};
	let (tx, mut outgoing) = mpsc::channel(QUEUE);
	let (incoming, rx) = mpsc::channel(QUEUE);
	let (ready, bound) = oneshot::channel();
	let mut session = Allocation {
		client,
		link,
		peer,
		start: Instant::now(),
	};
	tokio::spawn(async move {
		let mut ready = Some(ready);
		// В TRACE stun-types выводит ключ аутентификации. Не передаём его журналу приложения.
		tokio::select! {
			biased;
			_ = async { if let Some(deadline) = expires { sleep_until(deadline).await } else { std::future::pending().await } } => {}
			_ = incoming.closed() => {}
			result = session.run(&mut outgoing, &incoming, &mut ready).with_subscriber(Dispatch::none()) => {
				if let Err(error) = result {
					if let Some(ready) = ready {
						let _ = ready.send(Err(error));
					} else {
						tracing::debug!(%error, "TURN session ended");
					}
				}
			}
		}
		drop(outgoing);
		let release = session.release(&incoming).with_subscriber(Dispatch::none());
		let _ = timeout(Duration::from_secs(1), release).await;
	});
	let local = timeout_at(deadline, bound)
		.await
		.context("TURN allocation timed out, check server and credentials")?
		.context("TURN task stopped")??;
	Ok(Arc::new(Socket {
		local,
		peer,
		tx,
		rx: Mutex::new(rx),
	}))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::turn::test_server;
	use std::future::poll_fn;
	use tokio::time::{advance, pause, resume, sleep};

	fn auth() -> Login {
		Login {
			username: "user".into(),
			password: "password".into(),
		}
	}

	fn packet(destination: SocketAddr) -> Transmit<'static> {
		Transmit {
			destination,
			ecn: None,
			contents: b"out",
			segment_size: None,
			src_ip: None,
		}
	}

	async fn round_trip(socket: &dyn AsyncUdpSocket, peer: &UdpSocket) -> Result<()> {
		let addr = peer.local_addr()?;
		let local = socket.local_addr()?;
		socket.try_send(&packet(addr))?;
		let mut buf = [0; 32];
		let (n, from) = timeout(Duration::from_secs(2), peer.recv_from(&mut buf)).await??;
		assert_eq!(from, local);
		assert_eq!(&buf[..n], b"out");
		peer.send_to(b"reply", local).await?;
		let mut meta = [RecvMeta::default()];
		let receive =
			poll_fn(|cx| socket.poll_recv(cx, &mut [IoSliceMut::new(&mut buf)], &mut meta));
		assert_eq!(timeout(Duration::from_secs(2), receive).await??, 1);
		assert_eq!(meta[0].addr, addr);
		assert_eq!(&buf[..meta[0].len], b"reply");
		Ok(())
	}

	#[tokio::test]
	async fn turn_channels_restrict_the_peer_and_release_the_port() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let ca = dir.path().join("turn.pem");
		for (server, transport, root) in [
			(test_server::start().await?, Transport::Udp, None),
			(test_server::start_tcp().await?, Transport::Tcp, None),
			(
				test_server::start_tls(dir.path()).await?,
				Transport::Tls,
				Some(ca.as_path()),
			),
		] {
			for listen in ["127.0.0.1:0", "[::1]:0"] {
				let peer = match UdpSocket::bind(listen).await {
					Err(e)
						if listen.starts_with('[') && e.kind() == ErrorKind::AddrNotAvailable =>
					{
						continue;
					}
					other => other?,
				};
				let other = UdpSocket::bind(listen).await?;
				let socket = allocate(
					server.addr,
					peer.local_addr()?,
					&auth(),
					None,
					transport,
					"turn.invalid",
					root,
				)
				.await?;
				let local = socket.local_addr()?;
				assert_eq!(
					socket
						.try_send(&packet(other.local_addr()?))
						.unwrap_err()
						.kind(),
					ErrorKind::PermissionDenied
				);
				other.send_to(b"wrong port", local).await?;
				round_trip(&*socket, &peer).await?;
				drop(socket);
				timeout(Duration::from_secs(3), async {
					while UdpSocket::bind(local).await.is_err() {
						sleep(Duration::from_millis(10)).await;
					}
				})
				.await?;
			}
		}
		Ok(())
	}

	#[tokio::test]
	async fn turn_refreshes_allocations_permissions_and_channels() -> Result<()> {
		let server = test_server::start().await?;
		let peer = UdpSocket::bind("127.0.0.1:0").await?;
		let socket = allocate(
			server.addr,
			peer.local_addr()?,
			&auth(),
			None,
			Transport::Udp,
			"turn.invalid",
			None,
		)
		.await?;
		// Разрешение, канал и выделенный порт живут 300, 600 и 1800 секунд.
		// Проходим точки продления с учётом минимального интервала между STUN-запросами.
		let mut previous = 0;
		for seconds in [250, 500, 550, 750, 1000, 1100, 1250, 1500, 1650, 1750, 1850] {
			pause();
			advance(Duration::from_secs(seconds - previous)).await;
			resume();
			sleep(Duration::from_millis(120)).await;
			round_trip(&*socket, &peer).await?;
			previous = seconds;
		}
		Ok(())
	}

	#[tokio::test]
	async fn turn_checks_credentials_ca_and_server_name() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let server = test_server::start_tls(dir.path()).await?;
		let peer = "127.0.0.1:12345".parse()?;
		let ca = dir.path().join("turn.pem");
		for (name, root) in [
			("turn.invalid", None),
			("other.invalid", Some(ca.as_path())),
		] {
			let err = allocate(server.addr, peer, &auth(), None, Transport::Tls, name, root)
				.await
				.unwrap_err();
			assert!(err.to_string().contains("TURN TLS"));
		}
		let mut invalid = auth();
		invalid.password = "never-log-this".into();
		// Ответ на неправильный пароль не проходит проверку и клиент может ждать до таймаута.
		let (result, ()) = tokio::join!(
			allocate(
				server.addr,
				peer,
				&invalid,
				None,
				Transport::Tls,
				"turn.invalid",
				Some(&ca)
			),
			async {
				sleep(Duration::from_millis(300)).await;
				pause();
				advance(net::CONNECT_TIMEOUT).await;
				resume();
			}
		);
		let err = result.unwrap_err();
		assert!(!format!("{err:#}").contains(&invalid.password));
		Ok(())
	}

	#[tokio::test]
	async fn turn_tcp_keeps_channel_padding_across_reads_and_cancellation() -> Result<()> {
		let (mut writer, reader) = tokio::io::duplex(128);
		let mut link = Link::Stream(Box::new(reader));
		let mut buf = BytesMut::new();
		let mut first = [7; 40];
		first[..4].copy_from_slice(&[0x40, 0, 0, 33]);
		let mut second = [8; 40];
		second[..4].copy_from_slice(&[0x40, 0, 0, 34]);
		writer.write_all(&first[..37]).await?;
		tokio::select! {
			biased;
			_ = link.read(&mut buf) => bail!("missing ChannelData padding"),
			_ = std::future::ready(()) => {}
		}
		assert_eq!(buf.len(), 37);
		writer.write_all(&first[37..]).await?;
		writer.write_all(&second).await?;
		let n = link.read(&mut buf).await?;
		assert_eq!(buf[..n], first);
		buf.advance(n);
		let n = link.read(&mut buf).await?;
		assert_eq!(buf[..n], second);
		buf.advance(n);
		writer.write_all(&[0xc0, 0, 0, 1]).await?;
		assert!(link.read(&mut buf).await.is_err());
		Ok(())
	}

	#[tokio::test]
	async fn turn_writer_waits_for_space_and_detects_shutdown() -> Result<()> {
		let addr = "127.0.0.1:12345".parse()?;
		let (tx, mut outgoing) = mpsc::channel(1);
		let socket = Arc::new(Socket {
			local: addr,
			peer: addr,
			tx,
			rx: Mutex::new(mpsc::channel(1).1),
		});
		let mut writer = socket.clone().create_io_poller();
		socket.try_send(&packet(addr))?;
		assert_eq!(
			socket.try_send(&packet(addr)).unwrap_err().kind(),
			ErrorKind::WouldBlock
		);
		let ((), sent) =
			tokio::try_join!(poll_fn(|cx| writer.as_mut().poll_writable(cx)), async {
				tokio::task::yield_now().await;
				Ok(outgoing.recv().await.unwrap())
			})?;
		assert_eq!(sent, b"out");
		socket.try_send(&packet(addr))?;
		drop(outgoing);
		let err = poll_fn(|cx| writer.as_mut().poll_writable(cx))
			.await
			.unwrap_err();
		assert_eq!(err.kind(), ErrorKind::BrokenPipe);
		Ok(())
	}
}
