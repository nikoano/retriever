use std::{
	collections::VecDeque,
	pin::Pin,
	sync::{Arc, OnceLock},
	task::{Context as TaskContext, Poll},
	time::Duration,
};

use anyhow::{Context, Result};
use russh::{ChannelStream, client};
use tokio::{
	io::{AsyncRead, AsyncWrite, ReadBuf},
	sync::{Notify, OwnedSemaphorePermit, Semaphore, mpsc, oneshot},
	task::JoinSet,
	time::{Instant, timeout},
};

use super::{Client, Identity, Limits, Ssh};

#[derive(Clone)]
pub struct Pool {
	identity: Arc<Identity>,
	queue: Arc<Semaphore>,
	sender: Arc<OnceLock<mpsc::UnboundedSender<Request>>>,
}

struct Request {
	send: oneshot::Sender<Result<Lease>>,
	_queue_slot: OwnedSemaphorePermit,
}

struct Connection {
	handle: Arc<client::Handle<Client>>,
	slots: Arc<Semaphore>,
	idle_since: Option<Instant>,
	reverse: bool,
}

struct Lease {
	handle: Arc<client::Handle<Client>>,
	permit: Option<OwnedSemaphorePermit>,
	wake: Arc<Notify>,
}

impl Drop for Lease {
	fn drop(&mut self) {
		self.permit.take();
		self.wake.notify_one();
	}
}

struct Stream {
	stream: ChannelStream<client::Msg>,
	_lease: Lease,
}

impl AsyncRead for Stream {
	fn poll_read(
		mut self: Pin<&mut Self>,
		cx: &mut TaskContext<'_>,
		buf: &mut ReadBuf<'_>,
	) -> Poll<std::io::Result<()>> {
		Pin::new(&mut self.stream).poll_read(cx, buf)
	}
}

impl AsyncWrite for Stream {
	fn poll_write(
		mut self: Pin<&mut Self>,
		cx: &mut TaskContext<'_>,
		buf: &[u8],
	) -> Poll<std::io::Result<usize>> {
		Pin::new(&mut self.stream).poll_write(cx, buf)
	}
	fn poll_flush(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<std::io::Result<()>> {
		Pin::new(&mut self.stream).poll_flush(cx)
	}
	fn poll_shutdown(
		mut self: Pin<&mut Self>,
		cx: &mut TaskContext<'_>,
	) -> Poll<std::io::Result<()>> {
		Pin::new(&mut self.stream).poll_shutdown(cx)
	}
}

impl Pool {
	pub fn new(cfg: Ssh, shutdown: crate::net::Shutdown) -> Result<Self> {
		let identity = Arc::new(Identity::load(cfg, shutdown)?);
		Ok(Self {
			queue: Arc::new(Semaphore::new(identity.cfg.pool.max_queue)),
			identity,
			sender: Arc::default(),
		})
	}

	pub fn start(&self) {
		self.sender.get_or_init(|| {
			let (tx, rx) = mpsc::unbounded_channel();
			tokio::spawn(manage(self.identity.clone(), rx));
			tx
		});
	}

	pub async fn connect(&self, host: &str, port: u16) -> Result<crate::BoxIo> {
		self.start();
		// Разрешение берём до отправки, чтобы ограничить и очередь в канале, и ожидание внутри пула.
		let permit = self
			.queue
			.clone()
			.try_acquire_owned()
			.context("SSH queue full")?;
		let (send, recv) = oneshot::channel();
		let request = Request {
			send,
			_queue_slot: permit,
		};
		self.sender
			.get()
			.unwrap()
			.send(request)
			.map_err(|_| anyhow::anyhow!("SSH pool stopped"))?;
		let stream = timeout(self.identity.cfg.pool.timeout, async {
			let lease = recv.await??;
			let channel = lease
				.handle
				.channel_open_direct_tcpip(host, port.into(), "127.0.0.1", 0)
				.await?;
			Ok::<_, anyhow::Error>(Stream {
				stream: channel.into_stream(),
				_lease: lease,
			})
		})
		.await
		.context("SSH channel timeout")??;
		Ok(Box::new(stream))
	}
}

impl Limits {
	fn target(&self, demand: usize) -> usize {
		demand
			.div_ceil(self.target_channels_per_connection)
			.clamp(self.min_connections, self.max_connections)
	}
}

async fn open(identity: Arc<Identity>, reverse: bool) -> Result<Connection> {
	let cfg = &identity.cfg.pool;
	let deadline = cfg.timeout;
	let slots = Arc::new(Semaphore::new(cfg.max_channels_per_connection));
	let handle = timeout(deadline, identity.login(reverse, slots.clone()))
		.await
		.context("SSH handshake timeout")??;
	Ok(Connection {
		handle: Arc::new(handle),
		slots,
		idle_since: Some(Instant::now()),
		reverse,
	})
}

async fn manage(identity: Arc<Identity>, mut rx: mpsc::UnboundedReceiver<Request>) {
	let limits = &identity.cfg.pool;

	let wake = Arc::new(Notify::new());
	let mut pending: VecDeque<Request> = VecDeque::new();
	let mut ready: Vec<Connection> = Vec::new();
	let mut opening = JoinSet::new();
	let mut retry_at = Instant::now();
	let mut check = tokio::time::interval(Duration::from_secs(1));
	let mut failures = 0u32;
	loop {
		let stopping = identity.shutdown.stop.is_cancelled();
		let needs_reverse = !stopping && !identity.cfg.reverse.is_empty();
		let minimum = if stopping {
			0
		} else {
			limits.min_connections.max(usize::from(needs_reverse))
		};
		let now = Instant::now();
		pending.retain(|p| !p.send.is_closed());
		ready.retain(|s| !s.handle.is_closed());
		let mut spare = ready.len().saturating_sub(minimum);
		let mut active = 0;
		ready.retain_mut(|s| {
			let load = limits.max_channels_per_connection - s.slots.available_permits();
			active += load;
			if load > 0 || s.reverse {
				s.idle_since = None;
				return true;
			}
			let idle = now.duration_since(*s.idle_since.get_or_insert(now));
			if spare > 0 && idle >= limits.idle_timeout && pending.is_empty() {
				spare -= 1;
				return false;
			}
			true
		});

		let mut want = if pending.is_empty() {
			minimum
		} else {
			limits.target(active + pending.len()).max(minimum)
		};
		// Только одно соединение регистрирует удалённые порты. Дождёмся его до открытия остальных.
		let reverse = needs_reverse && !ready.iter().any(|s| s.reverse);
		if reverse {
			want = want.max(ready.len() + 1).min(limits.max_connections);
		}
		while now >= retry_at
			&& ready.len() + opening.len() < want
			&& opening.len() < limits.max_concurrent_handshakes
		{
			if reverse && !opening.is_empty() {
				break;
			}
			opening.spawn(open(identity.clone(), reverse));
		}

		while !pending.is_empty() {
			let Some(connection) = ready.iter_mut().max_by_key(|s| s.slots.available_permits())
			else {
				break;
			};
			let load = limits.max_channels_per_connection - connection.slots.available_permits();
			if load >= limits.target_channels_per_connection && !opening.is_empty() {
				break;
			}
			let Ok(permit) = connection.slots.clone().try_acquire_owned() else {
				break;
			};
			connection.idle_since = None;
			let lease = Lease {
				handle: connection.handle.clone(),
				permit: Some(permit),
				wake: wake.clone(),
			};
			let _ = pending.pop_front().unwrap().send.send(Ok(lease));
		}

		if ready.is_empty() && opening.is_empty() && now < retry_at {
			for request in pending.drain(..) {
				let _ = request
					.send
					.send(Err(anyhow::anyhow!("SSH upstream temporarily unavailable")));
			}
		}

		tokio::select! {
			request = rx.recv() => match request {
				Some(r) => pending.push_back(r),
				None => break,
			},
			_ = wake.notified() => {},
			_ = check.tick() => {},
			Some(result) = opening.join_next(), if !opening.is_empty() => {
				match result.map_err(anyhow::Error::from).and_then(|r| r) {
					Ok(connection) => {
						ready.push(connection);
						failures = 0;
						retry_at = Instant::now();
					},
					Err(err) => {
						tracing::warn!("SSH connection failed: {err:#}");
						retry_at = Instant::now() + Duration::from_secs(1 << failures.min(5));
						failures = failures.saturating_add(1);
						if ready.is_empty() && opening.is_empty() {
							for request in pending.drain(..) {
								let _ = request.send.send(Err(anyhow::anyhow!("SSH connect: {err:#}")));
							}
						}
					}
				}
			}
		}
	}
}
