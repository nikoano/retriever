use std::{
	collections::VecDeque,
	pin::Pin,
	sync::{
		Arc, Mutex, OnceLock, Weak,
		atomic::{AtomicU64, Ordering::Relaxed},
	},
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
use tokio_util::task::AbortOnDropHandle;

use super::{Client, Identity, Limits, Ssh};

#[derive(Default)]
pub struct Stats {
	reconnect: Notify,
	reverse: Mutex<Weak<client::Handle<Client>>>,
	pub connections: AtomicU64,
	pub opening: AtomicU64,
	pub channels: AtomicU64,
	pub queued: AtomicU64,
	pub disconnects: AtomicU64,
	pub failures: AtomicU64,
	pub rtt_us: AtomicU64,
	pub open_us: AtomicU64,
}

// Текущее значение получает вес 1/4. Ноль означает отсутствие измерений.
fn observe(sample: &AtomicU64, elapsed: Duration) {
	let value = elapsed.as_micros().clamp(1, u64::MAX as u128) as u64;
	sample.update(Relaxed, Relaxed, |old| {
		if old == 0 {
			value
		} else {
			((old as u128 * 3 + value as u128) / 4) as u64
		}
	});
}

pub(super) struct Link {
	pub(super) slots: Arc<Semaphore>,
	bytes: AtomicU64,
	best_rtt_us: AtomicU64,
	open_us: AtomicU64,
	rtt_us: AtomicU64,
}

impl Link {
	pub(super) fn new(capacity: usize) -> Arc<Self> {
		Arc::new(Self {
			slots: Arc::new(Semaphore::new(capacity)),
			bytes: AtomicU64::default(),
			best_rtt_us: AtomicU64::new(u64::MAX),
			open_us: AtomicU64::default(),
			rtt_us: AtomicU64::default(),
		})
	}

	pub(super) fn tracked(self: &Arc<Self>, stream: ChannelStream<client::Msg>) -> Stream {
		Stream {
			stream,
			link: self.clone(),
			_lease: None,
		}
	}

	fn congested(&self) -> bool {
		// Время до конкретной цели само по себе не доказывает перегрузку SSH.
		let normal = self.best_rtt_us.load(Relaxed);
		self.rtt_us.load(Relaxed) > normal.saturating_mul(2).saturating_add(5_000)
	}

	fn latency(&self) -> Duration {
		Duration::from_micros(self.open_us.load(Relaxed).max(self.rtt_us.load(Relaxed)))
	}
}

#[derive(Clone)]
pub struct Pool {
	stats: Arc<Stats>,
	identity: Arc<Identity>,
	queue: Arc<Semaphore>,
	sender: Arc<OnceLock<mpsc::UnboundedSender<Request>>>,
}

struct Request {
	queued: Instant,
	send: oneshot::Sender<Result<Lease>>,
	_queue_slot: OwnedSemaphorePermit,
}

struct Connection {
	handle: Arc<client::Handle<Client>>,
	link: Arc<Link>,
	sampled: Instant,
	rate: u64,
	next_ping: Instant,
	probe: Option<AbortOnDropHandle<()>>,
	idle_since: Option<Instant>,
	reverse: bool,
}

impl Connection {
	fn sample(&mut self, now: Instant, active: bool) {
		let elapsed = now.duration_since(self.sampled);
		if elapsed < Duration::from_secs(1) {
			return;
		}
		let bytes = self.link.bytes.swap(0, Relaxed);
		self.rate = (bytes as f64 / elapsed.as_secs_f64()) as u64;
		self.sampled = now;
		// В russh запрос занимает место в очереди до прихода ответа даже при отмене future.
		if !active
			|| bytes == 0
			|| now < self.next_ping
			|| self.probe.as_ref().is_some_and(|p| !p.is_finished())
		{
			return;
		}
		self.next_ping = now + Duration::from_secs(15);
		let handle = self.handle.clone();
		let link = self.link.clone();
		self.probe = Some(AbortOnDropHandle::new(tokio::spawn(async move {
			let sent = Instant::now();
			if handle.send_ping().await.is_ok() && !handle.is_closed() {
				let elapsed = sent.elapsed();
				link.best_rtt_us
					.fetch_min(elapsed.as_micros().max(1) as u64, Relaxed);
				observe(&link.rtt_us, elapsed);
			}
		})));
	}

	fn priority(&self, capacity: usize) -> (usize, u128, u64, u64) {
		// При одинаковом числе каналов сначала учитываем задержку, затем
		// скорость за предыдущий интервал и объём с последнего замера.
		(
			capacity - self.link.slots.available_permits(),
			self.link.latency().as_millis(),
			self.rate,
			self.link.bytes.load(Relaxed),
		)
	}
}

struct Lease {
	link: Arc<Link>,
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

pub(super) struct Stream {
	stream: ChannelStream<client::Msg>,
	link: Arc<Link>,
	_lease: Option<Lease>,
}

impl AsyncRead for Stream {
	fn poll_read(
		mut self: Pin<&mut Self>,
		cx: &mut TaskContext<'_>,
		buf: &mut ReadBuf<'_>,
	) -> Poll<std::io::Result<()>> {
		let start = buf.filled().len();
		let result = Pin::new(&mut self.stream).poll_read(cx, buf);
		let bytes = buf.filled().len() - start;
		if bytes != 0 {
			self.link.bytes.fetch_add(bytes as u64, Relaxed);
		}
		result
	}
}

impl AsyncWrite for Stream {
	fn poll_write(
		mut self: Pin<&mut Self>,
		cx: &mut TaskContext<'_>,
		buf: &[u8],
	) -> Poll<std::io::Result<usize>> {
		let result = Pin::new(&mut self.stream).poll_write(cx, buf);
		if let Poll::Ready(Ok(bytes)) = result {
			self.link.bytes.fetch_add(bytes as u64, Relaxed);
		}
		result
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
	pub fn reconnect(&self) {
		self.start();
		self.stats.reconnect.notify_one();
	}
	pub fn reverse_ready(&self) -> bool {
		self.identity.cfg.reverse.is_empty()
			|| self
				.stats
				.reverse
				.lock()
				.unwrap()
				.upgrade()
				.is_some_and(|handle| !handle.is_closed())
	}

	pub fn stats(&self) -> &Stats {
		// Разрешения учитывают и запросы, ещё не полученные диспетчером.
		self.stats.queued.store(
			(self.identity.cfg.pool.max_queue - self.queue.available_permits()) as u64,
			Relaxed,
		);
		&self.stats
	}

	pub fn new(cfg: Ssh, shutdown: crate::net::Shutdown) -> Result<Self> {
		let identity = Arc::new(Identity::load(cfg, shutdown)?);
		Ok(Self {
			stats: Arc::default(),
			queue: Arc::new(Semaphore::new(identity.cfg.pool.max_queue)),
			identity,
			sender: Arc::default(),
		})
	}

	pub fn start(&self) {
		self.sender.get_or_init(|| {
			let (tx, rx) = mpsc::unbounded_channel();
			tokio::spawn(manage(self.identity.clone(), rx, self.stats.clone()));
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
			queued: Instant::now(),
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
			let opening = Instant::now();
			let channel = lease
				.handle
				.channel_open_direct_tcpip(host, port.into(), "127.0.0.1", 0)
				.await?;
			observe(&lease.link.open_us, opening.elapsed());
			Ok::<_, anyhow::Error>(Stream {
				stream: channel.into_stream(),
				link: lease.link.clone(),
				_lease: Some(lease),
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
	let link = Link::new(cfg.max_channels_per_connection);
	let handle = timeout(deadline, identity.login(reverse, link.clone()))
		.await
		.context("SSH handshake timeout")??;
	Ok(Connection {
		handle: Arc::new(handle),
		link,
		rate: 0,
		sampled: Instant::now(),
		next_ping: Instant::now(),
		probe: None,
		idle_since: Some(Instant::now()),
		reverse,
	})
}

#[derive(Default)]
struct Disconnects(VecDeque<Instant>);

impl Disconnects {
	fn backoff(&mut self, now: Instant) -> Duration {
		// Обрыв группы соединений за один цикл считаем одним событием.
		while self
			.0
			.front()
			.is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(60))
		{
			self.0.pop_front();
		}
		let delay = match self.0.len() {
			0 => Duration::ZERO,
			n => Duration::from_secs(1 << (n - 1)),
		};
		if self.0.len() == 6 {
			self.0.pop_front();
		}
		self.0.push_back(now);
		delay
	}
}

fn mean(samples: impl Iterator<Item = u64>) -> u64 {
	let (total, count) = samples
		.filter(|s| *s != 0)
		.fold((0u128, 0u128), |(sum, n), s| (sum + u128::from(s), n + 1));
	total.checked_div(count).unwrap_or_default() as u64
}

async fn manage(
	identity: Arc<Identity>,
	mut rx: mpsc::UnboundedReceiver<Request>,
	stats: Arc<Stats>,
) {
	let limits = &identity.cfg.pool;

	let wake = Arc::new(Notify::new());
	let mut pending: VecDeque<Request> = VecDeque::new();
	let mut ready: Vec<Connection> = Vec::new();
	let mut opening = JoinSet::new();
	let mut retry_at = Instant::now();
	let mut check = tokio::time::interval(Duration::from_secs(1));
	let mut failures = 0u32;
	let mut drops = Disconnects::default();
	let mut resume = Instant::now();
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
		let before = ready.len();
		ready.retain(|s| !s.handle.is_closed());
		let lost = before - ready.len();
		if lost > 0 {
			stats.disconnects.fetch_add(lost as u64, Relaxed);
			resume = now + drops.backoff(now);
		}
		let mut spare = ready.len().saturating_sub(minimum);
		let mut active = 0usize;
		ready.retain_mut(|s| {
			let load = limits.max_channels_per_connection - s.link.slots.available_permits();
			s.sample(now, !stopping && load > 0);
			active = active.saturating_add(load);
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
			limits
				.target(active.saturating_add(pending.len()))
				.max(minimum)
		};
		// Только одно соединение регистрирует удалённые порты. Дождёмся его до открытия остальных.
		let reverse = needs_reverse && !ready.iter().any(|s| s.reverse);
		if reverse {
			want = want.max(ready.len() + 1).min(limits.max_connections);
		}
		// Под нагрузкой разрешаем одну дополнительную сессию сверх обычной цели.
		if !pending.is_empty()
			&& active > 0
			&& ready.iter().any(|s| s.rate > 0 && s.link.congested())
		{
			want = want.saturating_add(1).min(limits.max_connections);
		}
		while now >= retry_at.max(resume)
			&& ready.len() + opening.len() < want
			&& opening.len() < limits.max_concurrent_handshakes
		{
			if reverse && !opening.is_empty() {
				break;
			}
			opening.spawn(open(identity.clone(), reverse));
		}

		let mut wait = None;
		while let Some(request) = pending.front() {
			let Some(connection) = ready
				.iter_mut()
				.min_by_key(|s| s.priority(limits.max_channels_per_connection))
			else {
				break;
			};
			let load =
				limits.max_channels_per_connection - connection.link.slots.available_permits();
			if load >= limits.target_channels_per_connection && !opening.is_empty() {
				// Долгое рукопожатие не должно блокировать свободные каналы.
				let budget = connection
					.link
					.latency()
					.saturating_mul(2)
					.clamp(Duration::from_millis(25), Duration::from_millis(100))
					.min(limits.timeout / 4);
				if let Some(left) = budget.checked_sub(request.queued.elapsed()) {
					wait = Some(left);
					break;
				}
			}
			let Ok(permit) = connection.link.slots.clone().try_acquire_owned() else {
				break;
			};
			connection.idle_since = None;
			let lease = Lease {
				link: connection.link.clone(),
				handle: connection.handle.clone(),
				permit: Some(permit),
				wake: wake.clone(),
			};
			let _ = pending.pop_front().unwrap().send.send(Ok(lease));
		}

		if ready.is_empty() && opening.is_empty() && now < retry_at.max(resume) {
			for request in pending.drain(..) {
				let _ = request
					.send
					.send(Err(anyhow::anyhow!("SSH upstream temporarily unavailable")));
			}
		}

		stats.connections.store(ready.len() as u64, Relaxed);
		stats.opening.store(opening.len() as u64, Relaxed);
		stats.channels.store(
			ready
				.iter()
				.map(|s| {
					(limits.max_channels_per_connection - s.link.slots.available_permits()) as u64
				})
				.sum(),
			Relaxed,
		);
		stats.rtt_us.store(
			mean(ready.iter().map(|s| s.link.rtt_us.load(Relaxed))),
			Relaxed,
		);
		stats.open_us.store(
			mean(ready.iter().map(|s| s.link.open_us.load(Relaxed))),
			Relaxed,
		);
		tokio::select! {
			_ = tokio::time::sleep(wait.unwrap_or_default()), if wait.is_some() => {},
			request = rx.recv() => match request {
				Some(r) => pending.push_back(r),
				None => break,
			},
			_ = stats.reconnect.notified(), if !stopping => {
				opening.shutdown().await;
				*stats.reverse.lock().unwrap() = Weak::new();
				for conn in ready.drain(..) {
					let _ = timeout(Duration::from_secs(1),conn.handle.disconnect(russh::Disconnect::ByApplication, "reconnect", "en")).await;
				}
				retry_at = Instant::now();
				resume = retry_at;
				failures = 0;
			},
			_ = wake.notified() => {},
			_ = check.tick() => {},
			Some(result) = opening.join_next(), if !opening.is_empty() => {
				match result.map_err(anyhow::Error::from).and_then(|r| r) {
					Ok(connection) => {
						if connection.reverse {
							// login возвращается лишь после подтверждения всех удалённых портов.
							*stats.reverse.lock().unwrap() = Arc::downgrade(&connection.handle);
						}
						ready.push(connection);
						failures = 0;
						retry_at = Instant::now();
					},
					Err(err) => {
						stats.failures.fetch_add(1, Relaxed);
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

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn latency_measurements_and_reconnect_limit() {
		let link = Link::new(1);
		assert!(!link.congested());
		link.best_rtt_us.store(10_000, Relaxed);
		observe(&link.rtt_us, Duration::from_millis(10));
		observe(&link.rtt_us, Duration::from_millis(90));
		assert_eq!(link.rtt_us.load(Relaxed), 30_000);
		assert!(link.congested());
		assert_eq!(mean([0, 10_000, 30_000].into_iter()), 20_000);
		let mut drops = Disconnects::default();
		let now = Instant::now();
		for secs in [0, 1, 2, 4, 8, 16, 32, 32] {
			assert_eq!(drops.backoff(now), Duration::from_secs(secs));
		}
		assert_eq!(drops.backoff(now + Duration::from_secs(60)), Duration::ZERO);
	}
}
