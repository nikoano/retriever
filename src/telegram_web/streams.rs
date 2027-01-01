use crate::net::Network;
use anyhow::{Context, Result, ensure};
use bytes::{Buf, BufMut};
use std::{
	collections::{HashMap, HashSet, VecDeque},
	fmt, io,
	pin::Pin,
	sync::{Arc, Mutex, Weak},
	task::{Context as TaskContext, Poll, Waker},
	time::Duration,
};
use tokio::{
	io::{AsyncRead, AsyncWrite, ReadBuf},
	sync::Notify,
	time::Instant,
};
use tokio_util::task::AbortOnDropHandle;
use zeroize::Zeroizing;

// https://github.com/telegramdesktop/tproxy-server/blob/master/PROTOCOL.md
const OPEN: u8 = 1;
const DATA: u8 = 2;
const CLOSE: u8 = 3;
const WINDOW: u8 = 4;
const PONG: u8 = 6;
const HEADER: usize = 8;
const MAX_PAYLOAD: usize = 1 << 20;
const CHUNK: usize = 64 << 10;
const INITIAL: usize = 4 << 20;
pub(super) const MAX_BATCH: usize = 2 << 20;
const FRAMES: usize = 4096;
pub(super) const TOMBSTONES: usize = 4096;
const MAX_IDS: usize = 65536;
const OVERHEAD: usize = HEADER + 256;
const QUEUE_LIMIT: usize = 4 << 20;
const ITEMS: usize = 8192;

#[derive(Debug)]
pub(super) struct Busy;

impl fmt::Display for Busy {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str("Telegram WEB queue full")
	}
}

impl std::error::Error for Busy {}

#[derive(Default)]
struct Queue {
	blocks: VecDeque<Box<[u8]>>,
	offset: usize,
	cost: usize,
}

impl Queue {
	fn push(&mut self, data: &[u8]) {
		self.cost += data.len() + OVERHEAD;
		self.blocks.push_back(data.into());
	}

	fn pop(&mut self) {
		self.offset = 0;
		self.cost -= self.blocks.pop_front().unwrap().len() + OVERHEAD;
	}
}

struct Stream {
	_task: AbortOnDropHandle<()>,
	ready: Arc<Notify>,
	up: Queue,
	down: Queue,
	receive: usize,
	send: usize,
	consumed: usize,
	reader: Option<Waker>,
	writer: Option<Waker>,
}

#[derive(Default)]
struct State {
	stopped: bool,
	lanes: bool,
	live: HashMap<u32, Stream>,
	used: HashSet<u32>,
	closed: VecDeque<u32>,
	pending_close: HashSet<u32>,
	replay: HashMap<u32, (usize, usize)>,
	replay_bytes: usize,
	replay_items: usize,
	opened: VecDeque<Instant>,
}

#[derive(Default)]
struct Shared {
	traffic: Arc<super::access::Traffic>,
	state: Mutex<State>,
	ready: Arc<Notify>,
}

pub(super) struct Streams {
	shared: Arc<Shared>,
	net: Arc<Network>,
	secret: Zeroizing<[u8; 16]>,
	max_streams: usize,
	max_opens_per_second: usize,
}

// Все очереди и счётчики принадлежат сессии. Задачи не удерживают её
// после удаления, а удаление одного потока отменяет только его соединение.
struct Socket {
	shared: Weak<Shared>,
	id: u32,
}

enum Action<'a> {
	Open,
	Reject,
	Data(&'a [u8]),
	Close,
	Window(usize),
}

fn usage<'a>(queues: impl Iterator<Item = &'a Queue>) -> (usize, usize) {
	queues.fold((0, 0), |(bytes, items), queue| {
		(bytes + queue.cost, items + queue.blocks.len())
	})
}

impl State {
	// До фиксации всего пакета нельзя начинать соединения или менять окна.
	// После 503 клиент повторяет пакет с тем же номером.
	fn plan<'a>(
		&self,
		lane: Option<u32>,
		mut body: &'a [u8],
		max_streams: usize,
		max_opens_per_second: usize,
	) -> Result<Vec<(u32, Action<'a>)>> {
		ensure!((1..=MAX_BATCH).contains(&body.len()), "invalid WEB batch");
		let mut windows: HashMap<_, _> = self
			.live
			.iter()
			.filter(|(id, _)| lane.is_none_or(|n| n == **id))
			.map(|(&id, s)| (id, s.receive))
			.collect();
		let mut new = HashSet::new();
		let mut writes = Vec::new();
		let mut opened = self.opened.len();
		let mut rejected = if lane.is_some() { 0 } else { self.closed.len() };
		let mut plan = Vec::new();
		let mut count = 0;
		while !body.is_empty() {
			count += 1;
			ensure!(count <= FRAMES && body.len() >= HEADER, "invalid WEB frame");
			let kind = body.get_u8();
			let id = body.get_uint(3) as u32;
			ensure!(lane.is_none_or(|n| n == id), "wrong WEB lane");
			let len = body.get_u32() as usize;
			ensure!(
				len <= MAX_PAYLOAD && len <= body.len(),
				"invalid WEB length"
			);
			let (data, rest) = body.split_at(len);
			body = rest;
			if id == 0 {
				ensure!(kind == PONG && len <= 64, "invalid WEB control");
				continue;
			}
			let op = match kind {
				OPEN if len == 0 => {
					ensure!(
						!self.used.contains(&id) && new.insert(id),
						"WEB stream reused"
					);
					ensure!(self.used.len() + new.len() <= MAX_IDS, "WEB id limit");
					let active = if lane.is_some() {
						self.live.len()
					} else {
						windows.len()
					};
					if active >= max_streams || opened >= max_opens_per_second {
						rejected += 1;
						Action::Reject
					} else {
						opened += 1;
						windows.insert(id, INITIAL);
						Action::Open
					}
				}
				DATA if len > 0 => Action::Data(data),
				WINDOW if len == 4 && data != [0; 4] => {
					Action::Window(u32::from_be_bytes(data.try_into()?) as usize)
				}
				CLOSE if len == 0 => Action::Close,
				_ => anyhow::bail!("invalid WEB frame"),
			};
			if kind != OPEN {
				let Some(credit) = windows.get_mut(&id) else {
					ensure!(
						self.used.contains(&id) || new.contains(&id),
						"unknown WEB stream"
					);
					continue;
				};
				if kind == DATA {
					*credit = credit
						.checked_sub(len)
						.context("WEB receive window exceeded")?;
					writes.push((id, data));
					continue;
				} else if kind == CLOSE {
					windows.remove(&id);
				}
			}
			plan.push((id, op));
		}
		// CLOSE освобождает всю очередь, включая DATA из того же пакета.
		// Сначала выполняем открытия и закрытия, затем заполняем оставшиеся очереди.
		let (mut bytes, mut items) = usage(
			windows
				.keys()
				.filter_map(|id| self.live.get(id).map(|s| &s.up)),
		);
		for (id, data) in writes {
			if windows.contains_key(&id) {
				bytes += data.len() + OVERHEAD;
				items += 1;
				plan.push((id, Action::Data(data)));
			}
		}
		ensure!(
			bytes <= QUEUE_LIMIT && items <= ITEMS && rejected <= FRAMES,
			Busy
		);
		// В https-lanes один поток занимает не больше половины общего бюджета.
		// Управляющие кадры проходят даже при полностью заполненной очереди DATA.
		if let Some(id) = lane
			&& bytes > 0
		{
			let (other_bytes, other_items) = usage(
				self.live
					.iter()
					.filter(|(n, _)| **n != id)
					.map(|(_, s)| &s.up),
			);
			ensure!(
				bytes + other_bytes <= 2 * QUEUE_LIMIT && items + other_items <= 2 * ITEMS,
				Busy
			);
		}
		Ok(plan)
	}

	fn finish(&mut self, id: u32, send_close: bool) {
		if let Some(stream) = self.live.remove(&id) {
			stream.ready.notify_one();
			self.wake_writers();
		}
		if self.lanes {
			// Закрытые ID остаются занятыми. Вытеснение убирает невыданный CLOSE,
			// поздние DATA/WINDOW/CLOSE по-прежнему игнорируются при разборе.
			if self.closed.len() == TOMBSTONES {
				self.pending_close.remove(&self.closed.pop_front().unwrap());
			}
			self.closed.push_back(id);
			if send_close {
				self.pending_close.insert(id);
			}
		} else if send_close {
			self.closed.push_back(id);
		}
	}

	fn lane_batch(&mut self, id: u32) -> Result<Vec<u8>> {
		ensure!(self.used.contains(&id), "unknown WEB lane");
		ensure!(
			!self.replay.contains_key(&id),
			"unacknowledged WEB lane batch"
		);
		let mut body = Vec::new();
		let mut count = 0;
		if self.pending_close.remove(&id) {
			frame(&mut body, CLOSE, id, &[]);
			count += 1;
		} else if let Some(s) = self.live.get_mut(&id) {
			if s.window(&mut body, id) {
				count += 1;
			}
			while count < FRAMES && s.data(&mut body, id) {
				count += 1;
			}
		}
		if count > 0 {
			let bytes = body.len() + count * (OVERHEAD - HEADER);
			self.replay_bytes += bytes;
			self.replay_items += count;
			self.replay.insert(id, (bytes, count));
		}
		Ok(body)
	}

	fn wake_writers(&mut self) {
		for stream in self.live.values_mut() {
			if let Some(w) = stream.writer.take() {
				w.wake();
			}
		}
	}

	fn batch(&mut self) -> Vec<u8> {
		let mut body = Vec::new();
		let mut count = 0;
		for id in self.closed.drain(..self.closed.len().min(FRAMES)) {
			frame(&mut body, CLOSE, id, &[]);
			count += 1;
		}
		for (&id, s) in &mut self.live {
			if count < FRAMES && s.window(&mut body, id) {
				count += 1;
			}
		}
		// По одному блоку каждого потока за проход, чтобы медиа не вытесняли сообщения.
		while count < FRAMES {
			let before = count;
			for (&id, s) in &mut self.live {
				if s.data(&mut body, id) {
					count += 1;
					if count == FRAMES {
						break;
					}
				}
			}
			if before == count {
				break;
			}
		}
		if !body.is_empty() {
			self.wake_writers();
		}
		body
	}
}

impl Stream {
	fn window(&mut self, body: &mut Vec<u8>, id: u32) -> bool {
		if self.consumed == 0 {
			return false;
		}
		frame(body, WINDOW, id, &(self.consumed as u32).to_be_bytes());
		self.receive += self.consumed;
		self.consumed = 0;
		true
	}

	fn data(&mut self, body: &mut Vec<u8>, id: u32) -> bool {
		let Some(data) = self.down.blocks.front() else {
			return false;
		};
		if body.len() + HEADER + data.len() > MAX_BATCH {
			return false;
		}
		frame(body, DATA, id, data);
		self.down.pop();
		true
	}
}

fn frame(out: &mut Vec<u8>, kind: u8, id: u32, payload: &[u8]) {
	out.put_u8(kind);
	out.put_uint(id.into(), 3);
	out.put_u32(payload.len() as u32);
	out.extend_from_slice(payload);
}

impl Streams {
	pub(super) fn new(
		net: Arc<Network>,
		secret: [u8; 16],
		max_streams: usize,
		max_opens_per_second: usize,
		traffic: Arc<super::access::Traffic>,
	) -> Self {
		Self {
			shared: Arc::new(Shared {
				traffic,
				..Default::default()
			}),
			net,
			secret: Zeroizing::new(secret),
			max_streams,
			max_opens_per_second,
		}
	}

	fn open(&self, id: u32, lanes: bool) -> Stream {
		let shared = Arc::downgrade(&self.shared);
		let io = Socket {
			shared: shared.clone(),
			id,
		};
		let net = self.net.clone();
		let secret = self.secret.clone();
		let task = tokio::spawn(async move {
			let _ = super::dc::relay(io, net, *secret).await;
			if let Some(shared) = shared.upgrade() {
				let mut state = shared.state.lock().unwrap();
				if state.live.contains_key(&id) {
					state.finish(id, true);
				}
			}
		});
		Stream {
			_task: AbortOnDropHandle::new(task),
			ready: if lanes {
				Arc::default()
			} else {
				self.shared.ready.clone()
			},
			up: Queue::default(),
			down: Queue::default(),
			receive: INITIAL,
			send: INITIAL,
			consumed: 0,
			reader: None,
			writer: None,
		}
	}

	pub(super) fn close(&self) {
		let mut state = self.shared.state.lock().unwrap();
		state.stopped = true;
		for s in state.live.values() {
			s.ready.notify_one();
		}
		state.live.clear();
		self.shared.ready.notify_one();
	}

	pub(super) fn used_lane(&self, id: u32) -> bool {
		self.shared.state.lock().unwrap().used.contains(&id)
	}

	pub(super) fn closed_lane(&self, id: u32) -> bool {
		let state = self.shared.state.lock().unwrap();
		state.used.contains(&id) && !state.live.contains_key(&id)
	}

	pub(super) fn ack(&self, id: u32) {
		let mut state = self.shared.state.lock().unwrap();
		if let Some((bytes, items)) = state.replay.remove(&id) {
			state.replay_bytes -= bytes;
			state.replay_items -= items;
			state.wake_writers();
		}
	}

	pub(super) fn up(&self, lane: Option<u32>, frames: &[u8]) -> Result<()> {
		let mut state = self.shared.state.lock().unwrap();
		ensure!(!state.stopped, "closed WEB session");
		ensure!(
			state.used.is_empty() || state.lanes == lane.is_some(),
			"wrong WEB carrier"
		);
		let now = Instant::now();
		state
			.opened
			.retain(|t| now.duration_since(*t) < Duration::from_secs(1));
		let plan = state.plan(lane, frames, self.max_streams, self.max_opens_per_second)?;
		state.lanes = lane.is_some();
		for (id, action) in plan {
			match action {
				Action::Open => {
					state.used.insert(id);
					state.opened.push_back(now);
					state.live.insert(id, self.open(id, lane.is_some()));
				}
				Action::Reject => {
					state.used.insert(id);
					state.finish(id, true);
					if lane.is_none() {
						self.shared.ready.notify_one();
					}
				}
				Action::Close => {
					state.finish(id, false);
				}
				Action::Data(data) => {
					let stream = state.live.get_mut(&id).unwrap();
					stream.receive -= data.len();
					stream.up.push(data);
					if let Some(w) = stream.reader.take() {
						w.wake();
					}
				}
				Action::Window(delta) => {
					let stream = state.live.get_mut(&id).unwrap();
					stream.send = stream.send.saturating_add(delta).min(INITIAL);
					if let Some(w) = stream.writer.take() {
						w.wake();
					}
				}
			}
		}
		Ok(())
	}

	pub(super) async fn down(&self, lane: Option<u32>) -> Result<Vec<u8>> {
		loop {
			let ready = {
				let mut state = self.shared.state.lock().unwrap();
				ensure!(!state.stopped, "closed WEB session");
				ensure!(
					state.used.is_empty() || state.lanes == lane.is_some(),
					"wrong WEB carrier"
				);
				match lane {
					Some(0) => self.shared.ready.clone(),
					Some(id) => {
						let body = state.lane_batch(id)?;
						if !body.is_empty() || !state.live.contains_key(&id) {
							return Ok(body);
						}
						state.live[&id].ready.clone()
					}
					None => {
						let body = state.batch();
						if !body.is_empty() {
							return Ok(body);
						}
						self.shared.ready.clone()
					}
				}
			};
			ready.notified().await;
		}
	}
}

impl AsyncRead for Socket {
	fn poll_read(
		self: Pin<&mut Self>,
		cx: &mut TaskContext<'_>,
		buf: &mut ReadBuf<'_>,
	) -> Poll<io::Result<()>> {
		let shared = self.shared.upgrade().ok_or(io::ErrorKind::BrokenPipe)?;
		let mut state = shared.state.lock().unwrap();
		let s = state
			.live
			.get_mut(&self.id)
			.ok_or(io::ErrorKind::BrokenPipe)?;
		if buf.remaining() == 0 {
			return Poll::Ready(Ok(()));
		}
		let Some(front) = s.up.blocks.front() else {
			s.reader = Some(cx.waker().clone());
			return Poll::Pending;
		};
		let len = (front.len() - s.up.offset).min(buf.remaining());
		buf.put_slice(&front[s.up.offset..s.up.offset + len]);
		shared.traffic.sent(len);
		s.consumed += len;
		s.up.offset += len;
		if s.up.offset == front.len() {
			s.up.pop();
		}
		s.ready.notify_one();
		Poll::Ready(Ok(()))
	}
}

impl AsyncWrite for Socket {
	fn poll_write(
		self: Pin<&mut Self>,
		cx: &mut TaskContext<'_>,
		data: &[u8],
	) -> Poll<io::Result<usize>> {
		let shared = self.shared.upgrade().ok_or(io::ErrorKind::BrokenPipe)?;
		let mut state = shared.state.lock().unwrap();
		let (cost, items) = usage(state.live.values().map(|s| &s.down));
		let lanes = state.lanes;
		let available = if lanes { 2 * QUEUE_LIMIT } else { QUEUE_LIMIT };
		let available = available.saturating_sub(cost + state.replay_bytes + OVERHEAD);
		let slots = if lanes { 2 * ITEMS } else { ITEMS };
		let full = items + state.replay_items >= slots;
		let (replayed, blocks) = state.replay.get(&self.id).copied().unwrap_or_default();
		let s = state
			.live
			.get_mut(&self.id)
			.ok_or(io::ErrorKind::BrokenPipe)?;
		if data.is_empty() {
			return Poll::Ready(Ok(0));
		}
		let len = data
			.len()
			.min(CHUNK)
			.min(s.send)
			.min(available)
			.min(QUEUE_LIMIT.saturating_sub(s.down.cost + replayed + OVERHEAD));
		if len == 0 || full || s.down.blocks.len() + blocks >= ITEMS {
			s.writer = Some(cx.waker().clone());
			return Poll::Pending;
		}
		s.send -= len;
		s.down.push(&data[..len]);
		shared.traffic.received(len);
		s.ready.notify_one();
		Poll::Ready(Ok(len))
	}

	fn poll_flush(self: Pin<&mut Self>, _: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
		Poll::Ready(Ok(()))
	}

	fn poll_shutdown(self: Pin<&mut Self>, _: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
		Poll::Ready(Ok(()))
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use futures_util::FutureExt;
	use tokio::io::{AsyncReadExt, AsyncWriteExt};

	fn streams() -> Result<Streams> {
		let mut cfg = crate::config::parse(&noyalib::from_str(crate::SAMPLE)?)?;
		Ok(Streams::new(
			crate::prepare(&mut cfg)?,
			[0; 16],
			32,
			32,
			Default::default(),
		))
	}

	fn packet(kind: u8, id: u32, data: &[u8]) -> Vec<u8> {
		let mut out = Vec::new();
		frame(&mut out, kind, id, data);
		out
	}

	// Читаем и пишем вместо релея, чтобы управлять моментом выдачи WINDOW.
	fn socket(s: &Streams, id: u32, lanes: bool) -> Result<Socket> {
		s.up(lanes.then_some(id), &packet(OPEN, id, &[]))?;
		s.shared.state.lock().unwrap().live[&id]._task.abort();
		Ok(Socket {
			shared: Arc::downgrade(&s.shared),
			id,
		})
	}

	#[tokio::test]
	async fn validate_before_opening() -> Result<()> {
		let s = streams()?;
		let open = packet(OPEN, 1, &[]);
		for body in [
			vec![],
			vec![0; 7],
			packet(OPEN, 0, &[]),
			packet(DATA, 2, b"x"),
			packet(OPEN, 1, &[9]),
			packet(5, 0, b"client ping"),
			packet(PONG, 0, &[0; 65]),
			packet(PONG, 0, &[]).repeat(FRAMES + 1),
			packet(CLOSE, 1, &[]),
			packet(DATA, 1, &vec![0; MAX_PAYLOAD + 1]),
			vec![0; MAX_BATCH + 1],
		] {
			assert!(s.up(None, &body).is_err());
		}
		for bad in [
			open.clone(),
			packet(DATA, 1, &[]),
			packet(CLOSE, 1, &[0]),
			packet(WINDOW, 1, &[0; 4]),
			packet(WINDOW, 1, &[1; 5]),
			vec![DATA, 0, 0, 1, 0, 0, 0, 2, 1],
		] {
			assert!(s.up(None, &[open.clone(), bad].concat()).is_err());
		}
		assert!(s.shared.state.lock().unwrap().live.is_empty());
		s.up(None, &open)?;
		s.up(None, &packet(PONG, 0, b"ok"))?;
		assert!(s.up(None, &open).is_err());
		Ok(())
	}

	#[tokio::test]
	async fn lane_ids_checked_before_committing_any_frame() -> Result<()> {
		let s = streams()?;
		s.up(Some(0), &packet(PONG, 0, b"ok"))?;
		assert!(!s.closed_lane(0));
		assert!(!s.closed_lane(1));
		assert!(s.up(Some(1), &packet(PONG, 0, b"bad")).is_err());
		assert!(s.up(Some(0), &packet(OPEN, 1, &[])).is_err());
		assert!(s.down(Some(3)).await.is_err());
		assert!(s.up(Some(3), &packet(DATA, 3, b"without open")).is_err());
		for wrong in [
			packet(OPEN, 2, &[]),
			packet(DATA, 2, b"x"),
			packet(CLOSE, 2, &[]),
			packet(WINDOW, 2, &[1; 4]),
			packet(PONG, 0, &[]),
		] {
			assert!(
				s.up(Some(1), &[packet(OPEN, 1, &[]), wrong].concat())
					.is_err()
			);
			assert!(!s.used_lane(1));
		}
		let mut a = socket(&s, 1, true)?;
		let mut b = socket(&s, 2, true)?;
		assert!(s.up(None, &packet(DATA, 2, b"mixed")).is_err());
		assert!(s.down(None).await.is_err());
		let mut zero = Box::pin(s.down(Some(0)));
		let mut one = Box::pin(s.down(Some(1)));
		let mut two = Box::pin(s.down(Some(2)));
		assert!(zero.as_mut().now_or_never().is_none());
		assert!(one.as_mut().now_or_never().is_none());
		assert!(two.as_mut().now_or_never().is_none());
		s.up(Some(1), &packet(DATA, 1, b"x"))?;
		assert_eq!(a.read_u8().await?, b'x');
		b.write_all(b"reply").await?;
		assert_eq!(two.await?, packet(DATA, 2, b"reply"));
		assert_eq!(one.await?, packet(WINDOW, 1, &1u32.to_be_bytes()));
		assert!(zero.as_mut().now_or_never().is_none());
		s.ack(1);
		let mut closing = Box::pin(s.down(Some(1)));
		assert!(closing.as_mut().now_or_never().is_none());
		s.up(Some(1), &packet(CLOSE, 1, &[]))?;
		assert!(closing.await?.is_empty());
		assert!(s.closed_lane(1));
		assert!(!s.closed_lane(2));
		s.close();
		assert!(zero.await.is_err());
		Ok(())
	}

	#[tokio::test]
	async fn stalled_lane_does_not_stop_a_short_exchange() -> Result<()> {
		let s = streams()?;
		let _slow = socket(&s, 1, true)?;
		let mut fast = socket(&s, 2, true)?;
		let block = packet(DATA, 1, &vec![0; MAX_PAYLOAD]);
		for _ in 0..3 {
			s.up(Some(1), &block)?;
		}
		assert!(s.up(Some(1), &block).unwrap_err().is::<Busy>());
		s.up(Some(2), &packet(DATA, 2, b"ping"))?;
		let mut data = [0; 4];
		fast.read_exact(&mut data).await?;
		assert_eq!(&data, b"ping");
		fast.write_all(b"pong").await?;
		assert_eq!(
			s.down(Some(2)).await?,
			[
				packet(WINDOW, 2, &4u32.to_be_bytes()),
				packet(DATA, 2, b"pong")
			]
			.concat()
		);
		assert!(s.down(Some(1)).now_or_never().is_none());
		// Несколько медленных каналов всё равно ограничены общим бюджетом.
		let _third = socket(&s, 3, true)?;
		for _ in 0..3 {
			s.up(Some(3), &packet(DATA, 3, &vec![3; MAX_PAYLOAD]))?;
		}
		let extra = packet(DATA, 2, &vec![2; MAX_PAYLOAD]);
		s.up(Some(2), &extra)?;
		assert!(s.up(Some(2), &extra).unwrap_err().is::<Busy>());
		s.up(Some(3), &packet(CLOSE, 3, &[]))?;
		s.up(Some(2), &extra)?;
		Ok(())
	}

	#[tokio::test]
	async fn lane_replay_stays_charged_until_ack_or_eviction() -> Result<()> {
		let s = streams()?;
		let mut slow = socket(&s, 1, true)?;
		let mut fast = socket(&s, 2, true)?;
		let mut third = socket(&s, 3, true)?;
		for _ in 0..ITEMS {
			slow.write_all(b"x").await?;
		}
		assert_eq!(s.down(Some(1)).await?, packet(DATA, 1, b"x").repeat(FRAMES));
		assert!(slow.write(b"y").now_or_never().is_none());
		assert!(s.down(Some(1)).await.is_err());
		fast.write_all(b"test").await?;
		assert_eq!(s.down(Some(2)).await?, packet(DATA, 2, b"test"));
		for _ in 1..ITEMS {
			fast.write_all(b"z").await?;
		}
		assert!(third.write(b"pending").now_or_never().is_none());
		let (result, ()) = tokio::join!(third.write_all(b"ok"), async {
			tokio::task::yield_now().await;
			s.ack(1);
		});
		result?;
		assert_eq!(s.down(Some(3)).await?, packet(DATA, 3, b"ok"));
		s.up(Some(2), &packet(CLOSE, 2, &[]))?;
		s.ack(2);
		s.ack(2);
		s.ack(3);
		let state = s.shared.state.lock().unwrap();
		assert_eq!((state.replay_items, state.replay_bytes), (0, 0));
		Ok(())
	}

	#[tokio::test(start_paused = true)]
	async fn rejected_lanes_close_and_tombstones_are_bounded() -> Result<()> {
		let mut s = streams()?;
		s.max_streams = 1;
		s.max_opens_per_second = 2;
		let _active = socket(&s, 1, true)?;
		for id in 2..=TOMBSTONES as u32 + 2 {
			s.up(Some(id), &packet(OPEN, id, &[]))?;
		}
		assert_eq!(
			s.shared.state.lock().unwrap().pending_close.len(),
			TOMBSTONES
		);
		assert!(s.closed_lane(2));
		assert!(s.down(Some(2)).await?.is_empty());
		assert!(s.closed_lane(3));
		assert_eq!(s.down(Some(3)).await?, packet(CLOSE, 3, &[]));
		s.ack(3);
		assert!(s.down(Some(3)).await?.is_empty());
		for id in [2, 3] {
			s.up(
				Some(id),
				&[
					packet(DATA, id, b"late"),
					packet(WINDOW, id, &1u32.to_be_bytes()),
					packet(CLOSE, id, &[]),
				]
				.concat(),
			)?;
			assert!(s.up(Some(id), &packet(OPEN, id, &[])).is_err());
		}
		s.up(Some(1), &packet(CLOSE, 1, &[]))?;
		let _next = socket(&s, 5000, true)?;
		s.up(Some(5000), &packet(CLOSE, 5000, &[]))?;
		s.up(Some(5001), &packet(OPEN, 5001, &[]))?;
		assert_eq!(s.down(Some(5001)).await?, packet(CLOSE, 5001, &[]));
		tokio::time::advance(Duration::from_secs(1)).await;
		s.up(Some(5002), &packet(OPEN, 5002, &[]))?;
		assert_eq!(s.down(Some(5002)).await?, packet(CLOSE, 5002, &[]));
		s.ack(5002);
		assert!(s.down(Some(5002)).await?.is_empty());
		Ok(())
	}

	#[tokio::test]
	async fn close_isolated_and_late_data_ignored() -> Result<()> {
		let s = streams()?;
		let mut a = socket(&s, 2, false)?;
		let mut b = socket(&s, 0xabcdef, false)?;
		let mut buf = [0; 3];
		assert!(a.read(&mut buf).now_or_never().is_none());
		s.up(
			None,
			&[packet(DATA, 2, b"hello"), packet(DATA, 0xabcdef, b"yes")].concat(),
		)?;
		a.read_exact(&mut buf).await?;
		assert_eq!(&buf, b"hel");
		a.write_all(b"unsent").await?;
		s.up(
			None,
			&[
				packet(CLOSE, 2, &[]),
				packet(DATA, 2, b"late"),
				packet(WINDOW, 2, &[1; 4]),
				packet(CLOSE, 2, &[]),
			]
			.concat(),
		)?;
		assert!(s.up(None, &packet(OPEN, 2, &[])).is_err());
		assert!(a.read(&mut buf).await.is_err());
		assert!(a.write(b"more").await.is_err());
		b.read_exact(&mut buf).await?;
		assert_eq!(&buf, b"yes");
		b.write_all(b"x").await?;
		b.flush().await?;
		assert_eq!(
			s.down(None).await?,
			[
				4, 0xab, 0xcd, 0xef, 0, 0, 0, 4, 0, 0, 0, 3, 2, 0xab, 0xcd, 0xef, 0, 0, 0, 1, b'x'
			]
		);
		assert!(s.down(None).now_or_never().is_none());
		drop(s);
		assert!(b.read(&mut buf).await.is_err());
		assert!(b.write(b"more").await.is_err());
		Ok(())
	}

	#[tokio::test]
	async fn upload_limit_retry_and_coalesced_window() -> Result<()> {
		let s = streams()?;
		let mut a = socket(&s, 1, false)?;
		let block = packet(DATA, 1, &vec![1; MAX_PAYLOAD]);
		for _ in 0..3 {
			s.up(None, &block)?;
		}
		let pending = [packet(OPEN, 2, &[]), block.clone()].concat();
		assert!(s.up(None, &pending).unwrap_err().is::<Busy>());
		let mut buf = vec![0; MAX_PAYLOAD];
		a.read_exact(&mut buf).await?;
		s.up(None, &pending)?;
		for _ in 0..3 {
			a.read_exact(&mut buf).await?;
		}
		assert!(s.up(None, &packet(DATA, 1, b"x")).is_err());
		assert_eq!(
			s.down(None).await?,
			packet(WINDOW, 1, &(INITIAL as u32).to_be_bytes())
		);
		s.up(None, &block)?;
		Ok(())
	}

	#[tokio::test]
	async fn close_frees_upload_budget_before_new_data() -> Result<()> {
		let s = streams()?;
		let mut old = socket(&s, 1, false)?;
		let block = packet(DATA, 1, &vec![1; MAX_PAYLOAD]);
		for _ in 0..3 {
			s.up(None, &block)?;
		}
		let mut batch = packet(CLOSE, 1, &[]);
		frame(&mut batch, OPEN, 2, &[]);
		frame(&mut batch, DATA, 2, &vec![2; MAX_PAYLOAD]);
		s.up(None, &batch)?;
		assert!(old.read_u8().await.is_err());
		let state = s.shared.state.lock().unwrap();
		assert_eq!(state.live.len(), 1);
		assert_eq!(state.live[&2].up.cost, MAX_PAYLOAD + OVERHEAD);
		Ok(())
	}

	#[tokio::test]
	async fn session_close_stops_both_directions_even_if_held() -> Result<()> {
		let s = streams()?;
		let mut io = socket(&s, 1, false)?;
		io.write_all(b"pending").await?;
		s.close();
		s.close();
		assert!(io.read_u8().await.is_err());
		assert!(io.write(b"x").await.is_err());
		assert!(s.up(None, &packet(OPEN, 2, &[])).is_err());
		assert!(s.down(None).await.is_err());
		Ok(())
	}

	#[tokio::test]
	async fn tiny_frames_have_a_separate_queue_limit() -> Result<()> {
		let s = streams()?;
		let mut a = socket(&s, 1, false)?;
		let one = packet(DATA, 1, b"x");
		let batch = one.repeat(FRAMES);
		s.up(None, &batch)?;
		s.up(None, &batch)?;
		assert!(s.up(None, &one).unwrap_err().is::<Busy>());
		s.up(
			None,
			&[
				packet(OPEN, 2, &[]),
				packet(DATA, 2, b"x"),
				packet(CLOSE, 2, &[]),
			]
			.concat(),
		)?;
		assert_eq!(a.read_u8().await?, b'x');
		s.up(None, &one)?;
		for _ in 0..ITEMS {
			a.write_all(b"x").await?;
		}
		assert!(a.write(b"y").now_or_never().is_none());
		let mut first = packet(WINDOW, 1, &1u32.to_be_bytes());
		first.extend(one.repeat(FRAMES - 1));
		assert_eq!(s.down(None).await?, first);
		a.write_all(b"y").await?;
		assert_eq!(s.down(None).await?, batch);
		assert_eq!(s.down(None).await?, [one, packet(DATA, 1, b"y")].concat());
		Ok(())
	}

	#[tokio::test]
	async fn download_blocks_until_poll_or_grant() -> Result<()> {
		let s = streams()?;
		let mut a = socket(&s, 1, false)?;
		let input = vec![7; INITIAL];
		let mut sent = 0;
		while let Some(n) = a.write(&input[sent..]).now_or_never() {
			let n = n?;
			assert!((1..=CHUNK).contains(&n));
			sent += n;
		}
		assert!(sent < INITIAL);
		let mut delivered = 0;
		let mut drain = |body: Vec<u8>| {
			assert!(body.len() <= MAX_BATCH);
			let mut bytes = &body[..];
			while !bytes.is_empty() {
				assert_eq!(bytes.get_u32(), 0x02000001);
				let len = bytes.get_u32() as usize;
				assert!((1..=CHUNK).contains(&len));
				assert_eq!(&bytes[..len], &input[delivered..delivered + len]);
				delivered += len;
				bytes.advance(len);
			}
		};
		drain(s.down(None).await?);
		a.write_all(&input[sent..]).await?;
		while let Some(batch) = s.down(None).now_or_never() {
			drain(batch?);
		}
		assert_eq!(delivered, INITIAL);
		assert!(a.write(b"abc").now_or_never().is_none());
		s.up(None, &packet(WINDOW, 1, &2u32.to_be_bytes()))?;
		assert_eq!(a.write(b"abc").await?, 2);
		assert_eq!(s.down(None).await?, packet(DATA, 1, b"ab"));
		Ok(())
	}

	#[tokio::test(start_paused = true)]
	async fn excess_open_and_handshake_timeout_close_only_one_stream() -> Result<()> {
		let s = streams()?;
		let mut batch = Vec::new();
		for id in 1..=s.max_opens_per_second as u32 {
			frame(&mut batch, OPEN, id, &[]);
			frame(&mut batch, CLOSE, id, &[]);
		}
		frame(&mut batch, OPEN, 100, &[]);
		s.up(None, &batch)?;
		assert_eq!(s.down(None).await?, packet(CLOSE, 100, &[]));
		tokio::time::advance(Duration::from_secs(1)).await;
		let mut a = socket(&s, 101, false)?;
		s.up(None, &packet(OPEN, 102, &[]))?;
		assert_eq!(s.down(None).await?, packet(CLOSE, 102, &[]));
		a.write_all(b"ok").await?;
		assert_eq!(s.down(None).await?, packet(DATA, 101, b"ok"));
		Ok(())
	}
}
