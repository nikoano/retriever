use std::{
	collections::VecDeque,
	sync::{
		Arc, Mutex, OnceLock, Weak,
		atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
	},
	time::Duration,
};

use anyhow::{Context, Result};
use russh::{ChannelStream, client};
use tokio::{
	sync::{Notify, OwnedSemaphorePermit, Semaphore, mpsc, oneshot},
	task::JoinSet,
	time::{Instant, timeout},
};
use tokio_util::task::AbortOnDropHandle;

use super::{Client, Identity, Limits, Ssh};
use crate::metrics::{ByteCounter, Measured};

#[derive(Default)]
pub struct Stats {
	sessions: Mutex<Vec<Weak<Link>>>,
	reconnect: Notify,
	recover: AtomicBool,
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
	pub(super) turn_lease: OnceLock<crate::turn::Lease>,
	pub(super) slots: Arc<Semaphore>,
	// Служебный канал занимает место до закрытия, но не мешает засыпанию пула.
	passive: Mutex<usize>,
	id: u64,
	since: Instant,
	rx: AtomicU64,
	tx: AtomicU64,
	best_rtt_us: AtomicU64,
	open_us: AtomicU64,
	rtt_us: AtomicU64,
}

impl Link {
	pub(super) fn new(capacity: usize) -> Arc<Self> {
		static NEXT_ID: AtomicU64 = AtomicU64::new(1);
		Arc::new(Self {
			turn_lease: OnceLock::new(),
			slots: Arc::new(Semaphore::new(capacity)),
			passive: Mutex::default(),
			id: NEXT_ID.fetch_add(1, Relaxed),
			since: Instant::now(),
			rx: AtomicU64::default(),
			tx: AtomicU64::default(),
			best_rtt_us: AtomicU64::new(u64::MAX),
			open_us: AtomicU64::default(),
			rtt_us: AtomicU64::default(),
		})
	}

	pub(super) fn tracked(self: &Arc<Self>, stream: ChannelStream<client::Msg>) -> Stream {
		Measured::new(
			stream,
			ChannelUsage {
				link: self.clone(),
				lease: None,
			},
		)
	}

	fn load(&self, capacity: usize) -> usize {
		let passive = self.passive.lock().unwrap();
		capacity - self.slots.available_permits() - *passive
	}

	fn transferred(&self) -> u64 {
		self.rx.load(Relaxed).wrapping_add(self.tx.load(Relaxed))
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
	passive: bool,
	sender: Arc<OnceLock<mpsc::UnboundedSender<Request>>>,
}

struct Request {
	passive: bool,
	queued: Instant,
	send: oneshot::Sender<Result<Lease>>,
	_queue_slot: OwnedSemaphorePermit,
}

struct Waiting<'a> {
	receiver: oneshot::Receiver<Result<Lease>>,
	wake: &'a Notify,
}

impl Drop for Waiting<'_> {
	fn drop(&mut self) {
		if !self.receiver.is_terminated() {
			// Диспетчер должен увидеть отмену до того, как проверит очередь.
			self.receiver.close();
			self.wake.notify_one();
		}
	}
}

struct Connection {
	handle: Arc<client::Handle<Client>>,
	link: Arc<Link>,
	sampled: Instant,
	last_bytes: u64,
	rate: u64,
	next_ping: Instant,
	probe: Option<AbortOnDropHandle<()>>,
	idle_since: Option<Instant>,
	reverse: bool,
}

impl Connection {
	fn try_lease(&self, wake: &Arc<Notify>, passive: bool) -> Option<Lease> {
		let mut count = passive.then(|| self.link.passive.lock().unwrap());
		let permit = self.link.slots.clone().try_acquire_owned().ok()?;
		if let Some(n) = &mut count {
			**n += 1;
		}
		Some(Lease {
			link: self.link.clone(),
			handle: self.handle.clone(),
			permit: Some(permit),
			wake: wake.clone(),
			passive,
		})
	}

	fn sample(&mut self, now: Instant, active: bool) {
		let elapsed = now.duration_since(self.sampled);
		if elapsed < Duration::from_secs(1) {
			return;
		}
		let current = self.link.transferred();
		let bytes = current.wrapping_sub(self.last_bytes);
		self.last_bytes = current;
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
			self.link.transferred().wrapping_sub(self.last_bytes),
		)
	}
}

struct Lease {
	passive: bool,
	link: Arc<Link>,
	handle: Arc<client::Handle<Client>>,
	permit: Option<OwnedSemaphorePermit>,
	wake: Arc<Notify>,
}

impl Drop for Lease {
	fn drop(&mut self) {
		if self.passive {
			let mut passive = self.link.passive.lock().unwrap();
			*passive -= 1;
			self.permit.take();
		} else {
			self.permit.take();
		}
		self.wake.notify_one();
	}
}

type Stream = Measured<ChannelStream<client::Msg>, ChannelUsage>;
pub(super) struct ChannelUsage {
	link: Arc<Link>,
	// Разрешение на канал освобождается только после закрытия потока.
	lease: Option<Lease>,
}
impl ByteCounter for ChannelUsage {
	fn received(&self, n: u64) {
		if self.lease.as_ref().is_none_or(|lease| !lease.passive) {
			self.link.rx.fetch_add(n, Relaxed);
		}
	}
	fn sent(&self, n: u64) {
		if self.lease.as_ref().is_none_or(|lease| !lease.passive) {
			self.link.tx.fetch_add(n, Relaxed);
		}
	}
}

impl Pool {
	pub(crate) fn passive(&self) -> Option<Self> {
		// Только предварительная проверка. За время DNS последнее соединение может закрыться.
		if self.identity.shutdown.stop.is_cancelled()
			|| !self
				.stats
				.sessions
				.lock()
				.unwrap()
				.iter()
				.filter_map(Weak::upgrade)
				.any(|s| s.slots.available_permits() > 0)
		{
			return None;
		}
		Some(Self {
			// Два одновременных запроса A и AAAA не должны занимать пользовательскую очередь.
			queue: Arc::new(Semaphore::new(2)),
			passive: true,
			..self.clone()
		})
	}

	pub(crate) fn recover(&self) {
		if let Some(turn) = &self.identity.cfg.turn_relay {
			turn.recover();
		}
		if self.sender.get().is_some() {
			self.stats.recover.store(true, Relaxed);
			self.identity.wake.notify_one();
		}
	}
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
		if !self.passive {
			self.stats.queued.store(
				(self.identity.cfg.pool.max_queue - self.queue.available_permits()) as u64,
				Relaxed,
			);
		}
		&self.stats
	}

	pub(crate) fn snapshot(&self) -> crate::metrics::SshView {
		let stats = self.stats();
		let limits = &self.identity.cfg.pool;
		let sessions: Vec<_> = stats
			.sessions
			.lock()
			.unwrap()
			.iter()
			.filter_map(Weak::upgrade)
			.map(|link| crate::metrics::SessionView {
				id: link.id,
				channels: link.load(limits.max_channels_per_connection) as u64,
				rx: link.rx.load(Relaxed),
				tx: link.tx.load(Relaxed),
				rtt_us: link.rtt_us.load(Relaxed),
				open_us: link.open_us.load(Relaxed),
				age_secs: link.since.elapsed().as_secs(),
			})
			.collect();
		crate::metrics::SshView {
			connections: sessions.len() as u64,
			max_connections: limits.max_connections as u64,
			handshakes: stats.opening.load(Relaxed),
			channels: sessions.iter().map(|link| link.channels).sum(),
			queued: stats.queued.load(Relaxed),
			disconnects: stats.disconnects.load(Relaxed),
			failures: stats.failures.load(Relaxed),
			rtt_us: stats.rtt_us.load(Relaxed),
			open_us: stats.open_us.load(Relaxed),
			sessions,
		}
	}

	pub fn new(cfg: Ssh, shutdown: crate::net::Shutdown) -> Result<Self> {
		let identity = Arc::new(Identity::load(cfg, shutdown)?);
		Ok(Self {
			stats: Arc::default(),
			queue: Arc::new(Semaphore::new(identity.cfg.pool.max_queue)),
			passive: false,
			identity,
			sender: Arc::default(),
		})
	}

	pub(crate) fn pin(&mut self, addr: std::net::SocketAddr) -> Result<()> {
		let identity = Arc::get_mut(&mut self.identity).context("SSH pool already started")?;
		identity.pinned = Some(addr);
		Ok(())
	}

	pub fn start(&self) {
		self.sender.get_or_init(|| {
			let (tx, rx) = mpsc::unbounded_channel();
			tokio::spawn(manage(self.identity.clone(), rx, self.stats.clone()));
			tx
		});
	}

	pub async fn connect(&self, host: &str, port: u16) -> Result<crate::BoxIo> {
		if !self.passive {
			self.start();
		}
		// Разрешение берём до отправки, чтобы ограничить и очередь в канале, и ожидание внутри пула.
		let permit = self
			.queue
			.clone()
			.try_acquire_owned()
			.context("SSH queue full")?;
		let (send, recv) = oneshot::channel();
		let request = Request {
			passive: self.passive,
			queued: Instant::now(),
			send,
			_queue_slot: permit,
		};
		self.sender
			.get()
			.unwrap()
			.send(request)
			.map_err(|_| anyhow::anyhow!("SSH pool stopped"))?;
		let mut waiting = Waiting {
			receiver: recv,
			wake: &self.identity.wake,
		};
		let stream = timeout(self.identity.cfg.pool.timeout, async {
			let lease = (&mut waiting.receiver).await??;
			let opening = Instant::now();
			let channel = lease
				.handle
				.channel_open_direct_tcpip(host, port.into(), "127.0.0.1", 0)
				.await?;
			if !lease.passive {
				observe(&lease.link.open_us, opening.elapsed());
			}
			Ok::<_, anyhow::Error>(Measured::new(
				channel.into_stream(),
				ChannelUsage {
					link: lease.link.clone(),
					lease: Some(lease),
				},
			))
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
		last_bytes: 0,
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

async fn check_session(conn: Connection, budget: Duration) -> Option<Connection> {
	if matches!(timeout(budget, conn.handle.send_ping()).await, Ok(Ok(())))
		&& !conn.handle.is_closed()
	{
		return Some(conn);
	}
	let _ = timeout(
		Duration::from_secs(1),
		conn.handle
			.disconnect(russh::Disconnect::ByApplication, "network changed", "en"),
	)
	.await;
	None
}

async fn manage(
	identity: Arc<Identity>,
	mut rx: mpsc::UnboundedReceiver<Request>,
	stats: Arc<Stats>,
) {
	let limits = &identity.cfg.pool;

	let wake = identity.wake.clone();
	let mut pending: VecDeque<Request> = VecDeque::new();
	let mut ready: Vec<Connection> = Vec::new();
	let mut changed = false;
	let mut opening = JoinSet::new();
	let mut retry_at = Instant::now();
	let mut check = tokio::time::interval(Duration::from_secs(1));
	check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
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
		let before = ready.len();
		if !stopping && stats.recover.swap(false, Relaxed) {
			opening.shutdown().await;
			// До выдачи следующего канала проверяем старые сессии параллельно.
			let budget = limits.timeout.min(Duration::from_secs(3));
			let probes = ready.drain(..).map(|conn| check_session(conn, budget));
			ready = futures_util::future::join_all(probes)
				.await
				.into_iter()
				.flatten()
				.collect();
			if needs_reverse && !ready.iter().any(|conn| conn.reverse) {
				*stats.reverse.lock().unwrap() = Weak::new();
			}
			retry_at = Instant::now();
			resume = retry_at;
			drops = Disconnects::default();
			failures = 0;
		}
		let now = Instant::now();
		pending.retain(|p| !p.send.is_closed());
		let mut expired = 0;
		ready.retain(|s| {
			if !s.handle.is_closed() {
				return true;
			}
			if s.link
				.turn_lease
				.get()
				.is_some_and(crate::turn::Lease::expired)
			{
				expired += 1;
			}
			false
		});
		let lost = before - ready.len() - expired;
		if lost > 0 {
			stats.disconnects.fetch_add(lost as u64, Relaxed);
			resume = now + drops.backoff(now);
		}
		let mut spare = ready.len().saturating_sub(minimum);
		let mut active = 0usize;
		ready.retain_mut(|s| {
			let load = s.link.load(limits.max_channels_per_connection);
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
		// Пассивный канал не входит в целевую нагрузку, но может занять последнее место.
		let full =
			!pending.is_empty() && ready.iter().all(|s| s.link.slots.available_permits() == 0);
		if reverse || full {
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
			let Some(lease) = connection.try_lease(&wake, false) else {
				break;
			};
			connection.idle_since = None;
			let _ = pending.pop_front().unwrap().send.send(Ok(lease));
		}

		if ready.is_empty() && opening.is_empty() && now < retry_at.max(resume) {
			for request in pending.drain(..) {
				let _ = request
					.send
					.send(Err(anyhow::anyhow!("SSH upstream temporarily unavailable")));
			}
		}

		if changed || ready.len() != before {
			// Публикуем только состав пула. Открытые каналы и трафик читаются при запросе.
			*stats.sessions.lock().unwrap() =
				ready.iter().map(|s| Arc::downgrade(&s.link)).collect();
			changed = false;
		}
		stats.connections.store(ready.len() as u64, Relaxed);
		stats.opening.store(opening.len() as u64, Relaxed);
		stats.channels.store(
			ready
				.iter()
				.map(|s| s.link.load(limits.max_channels_per_connection) as u64)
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
				Some(r) if r.passive => {
					// Обычная очередь влияет на целевой размер пула, поэтому агент в неё не попадает.
					let lease = if !stopping && pending.is_empty() && !r.send.is_closed() {
						ready.iter()
							.filter(|conn| !conn.handle.is_closed())
							.min_by_key(|conn| conn.priority(limits.max_channels_per_connection))
							.and_then(|conn| conn.try_lease(&wake, true))
					} else { None };
					let _ = r.send.send(lease.context("no idle SSH channel"));
				}
				Some(r) => pending.push_back(r),
				None => break,
			},
			_ = stats.reconnect.notified(), if !stopping => {
				opening.shutdown().await;
				*stats.reverse.lock().unwrap() = Weak::new();
				changed=true;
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
						changed=true;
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
