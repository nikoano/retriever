use std::{
	collections::HashMap, future::poll_fn, net::SocketAddr, path::Path, pin::Pin, sync::Arc,
	task::Poll, time::Duration,
};

use anyhow::{Result, ensure};
use tokio::{
	io::{AsyncRead, AsyncWriteExt, ReadBuf},
	net::{TcpListener, UdpSocket},
	sync::watch,
	task::JoinSet,
	time::{Instant, sleep_until},
};
use tokio_rustls::{
	TlsAcceptor,
	rustls::{ServerConfig, pki_types::PrivatePkcs8KeyDer},
};
use turn_server_proto::{
	api::{SocketAllocateError, Transmit, TurnServerApi, TurnServerPollRet},
	server::TurnServer,
	types::{AddressFamily, Instant as Time, TransportType},
};

use crate::BoxIo;

pub(crate) struct Server {
	pub(crate) addr: SocketAddr,
	transport: TransportType,
	tls: Option<TlsAcceptor>,
	faults: watch::Sender<(usize, usize)>,
	tasks: JoinSet<Result<()>>,
}

pub(crate) async fn start() -> Result<Server> {
	Server::bind(TransportType::Udp, None).await
}

pub(crate) async fn start_tcp() -> Result<Server> {
	Server::bind(TransportType::Tcp, None).await
}

pub(crate) async fn start_tls(root: &Path) -> Result<Server> {
	let cert = rcgen::generate_simple_self_signed(vec!["turn.invalid".into(), "127.0.0.1".into()])?;
	std::fs::write(root.join("turn.pem"), cert.cert.pem())?;
	let config = ServerConfig::builder_with_provider(crate::provider())
		.with_safe_default_protocol_versions()?
		.with_no_client_auth()
		.with_single_cert(
			vec![cert.cert.der().clone()],
			PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()).into(),
		)?;
	Server::bind(
		TransportType::Tcp,
		Some(TlsAcceptor::from(Arc::new(config))),
	)
	.await
}

impl Server {
	async fn bind(transport: TransportType, tls: Option<TlsAcceptor>) -> Result<Self> {
		let mut server = Self {
			addr: "127.0.0.1:0".parse()?,
			transport,
			tls,
			faults: watch::channel((0, 0)).0,
			tasks: JoinSet::new(),
		};
		server.restart().await?;
		Ok(server)
	}

	pub(crate) fn impair(&self, drop_every: usize, reorder_every: usize) {
		self.faults.send_replace((drop_every, reorder_every));
	}

	pub(crate) async fn stop(&mut self) {
		self.tasks.shutdown().await;
	}

	pub(crate) async fn restart(&mut self) -> Result<()> {
		self.stop().await;
		let faults = self.faults.subscribe();
		if self.transport == TransportType::Udp {
			let socket = UdpSocket::bind(self.addr).await?;
			self.addr = socket.local_addr()?;
			self.tasks
				.spawn(serve(self.addr, Some(socket), None, faults));
		} else {
			let listener = TcpListener::bind(self.addr).await?;
			self.addr = listener.local_addr()?;
			let addr = self.addr;
			let tls = self.tls.clone();
			self.tasks.spawn(async move {
				let mut clients = JoinSet::new();
				loop {
					tokio::select! {
						Some(result) = clients.join_next() => { result?; }
						accepted = listener.accept() => {
							let (socket, peer) = accepted?;
							socket.set_nodelay(true)?;
							let tls = tls.clone();
							let faults = faults.clone();
							clients.spawn(async move {
								let io: BoxIo = match tls {
									Some(tls) => match tls.accept(socket).await {
										Ok(io) => Box::new(io),
										Err(_) => return,
									},
									None => Box::new(socket),
								};
								let _ = serve(addr, None, Some((peer, io)), faults).await;
							});
						}
					}
				}
			});
		}
		Ok(())
	}
}

struct Sockets {
	udp: HashMap<SocketAddr, UdpSocket>,
	tcp: Option<(SocketAddr, BoxIo)>,
}

impl Sockets {
	async fn recv(&mut self, addr: SocketAddr, buf: &mut [u8]) -> Result<Transmit<Vec<u8>>> {
		poll_fn(|cx| {
			let mut data = ReadBuf::new(buf);
			if let Some((peer, io)) = &mut self.tcp
				&& let Poll::Ready(result) = Pin::new(io).poll_read(cx, &mut data)
			{
				result?;
				return Poll::Ready(Ok(Transmit::new(
					data.filled().to_vec(),
					TransportType::Tcp,
					*peer,
					addr,
				)));
			}
			for (&local, socket) in &self.udp {
				if let Poll::Ready(peer) = socket.poll_recv_from(cx, &mut data) {
					return Poll::Ready(Ok(Transmit::new(
						data.filled().to_vec(),
						TransportType::Udp,
						peer?,
						local,
					)));
				}
			}
			Poll::Pending
		})
		.await
	}

	async fn send(&mut self, packet: Transmit<Vec<u8>>) -> Result<()> {
		ensure!(packet.to.ip().is_loopback());
		if packet.transport == TransportType::Tcp {
			let (peer, io) = self.tcp.as_mut().unwrap();
			ensure!(*peer == packet.to);
			io.write_all(&packet.data).await?;
			io.flush().await?;
		} else if let Some(socket) = self.udp.get(&packet.from) {
			socket.send_to(&packet.data, packet.to).await?;
		}
		Ok(())
	}
}

async fn serve(
	addr: SocketAddr,
	udp: Option<UdpSocket>,
	tcp: Option<(SocketAddr, BoxIo)>,
	mut faults: watch::Receiver<(usize, usize)>,
) -> Result<()> {
	let transport = if tcp.is_some() {
		TransportType::Tcp
	} else {
		TransportType::Udp
	};
	let mut server = TurnServer::new(transport, addr, "turn.invalid".into());
	server.add_user("user".into(), "password".into());
	let mut sockets = Sockets {
		udp: udp.into_iter().map(|s| (addr, s)).collect(),
		tcp,
	};
	let mut buf = vec![0; 65536];
	let origin = Instant::now();
	let now = || Time::ZERO + origin.elapsed();
	let mut sent = 0usize;
	let mut held = None;
	let mut delay = origin;
	let mut reply = None;
	loop {
		while let Some(packet) = reply.take().or_else(|| server.poll_transmit(now())) {
			// Искажаем только участок от выделенного UDP-порта до получателя.
			if packet.from != addr {
				if faults.has_changed()? {
					sent = 0;
				}
				let (loss, reorder) = *faults.borrow_and_update();
				sent += 1;
				if loss > 0 && sent.is_multiple_of(loss) {
					continue;
				}
				if reorder > 0 && sent.is_multiple_of(reorder) && held.is_none() {
					held = Some(packet);
					delay = Instant::now() + Duration::from_millis(10);
					continue;
				}
				sockets.send(packet).await?;
				if let Some(previous) = held.take() {
					sockets.send(previous).await?;
				}
			} else {
				sockets.send(packet).await?;
			}
		}
		match server.poll(now()) {
			TurnServerPollRet::WaitUntil(time) => {
				tokio::select! {
					_ = sleep_until(origin + (time - Time::ZERO) + Duration::from_millis(1)) => (),
					_ = sleep_until(delay), if held.is_some() => sockets.send(held.take().unwrap()).await?,
					data = sockets.recv(addr, &mut buf) => {
						let data = data?;
						if data.transport == TransportType::Tcp && data.data.is_empty() {
							return Ok(());
						}
						reply = server.recv(data, now()).map(|r| r.build());
					}
				}
			}
			TurnServerPollRet::AllocateSocket {
				transport,
				listen_addr,
				client_addr,
				allocation_transport,
				family,
			} => {
				ensure!(allocation_transport == TransportType::Udp);
				let bound = match family {
					AddressFamily::IPV4 => "127.0.0.1:0",
					AddressFamily::IPV6 => "[::1]:0",
				};
				let allocated = if let Ok(socket) = UdpSocket::bind(bound).await {
					let address = socket.local_addr()?;
					sockets.udp.insert(address, socket);
					Ok(address)
				} else {
					Err(SocketAllocateError::AddressFamilyNotSupported)
				};
				server.allocated_socket(
					transport,
					listen_addr,
					client_addr,
					allocation_transport,
					family,
					allocated,
					now(),
				);
			}
			TurnServerPollRet::SocketClose { listen_addr, .. } => {
				sockets.udp.remove(&listen_addr);
			}
			TurnServerPollRet::TcpClose { .. } => return Ok(()),
			TurnServerPollRet::TcpConnect { .. } => unreachable!(),
		}
	}
}
