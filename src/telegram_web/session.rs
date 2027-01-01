use super::{
	Carrier, Limits, missing, read, response, retry,
	streams::{Busy, MAX_BATCH, Streams, TOMBSTONES},
};
use crate::{net::Network, proxy::Reply};
use anyhow::{Result, ensure};
use axum::body::Body;
use bytes::Bytes;
use hyper::{StatusCode, body::Body as _, header};
use sha2::{Digest, Sha256};
use std::{
	collections::{HashMap, VecDeque},
	sync::{Arc, Mutex},
	time::Duration,
};
use tokio::{
	sync::{Mutex as AsyncMutex, Semaphore},
	time::timeout,
};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct Batch {
	number: u64,
	bytes: Bytes,
}

#[derive(Default)]
struct Ack {
	number: u64,
	digest: [u8; 32],
}

#[derive(Default)]
struct Lane {
	up: AsyncMutex<Ack>,
	down: AsyncMutex<Batch>,
	poll: Mutex<CancellationToken>,
}

#[derive(Default)]
struct Lanes {
	entries: HashMap<u32, Arc<Lane>>,
	order: VecDeque<u32>,
}

pub(super) struct Session {
	pub(super) mode: Carrier,
	streams: Streams,
	control: Arc<Lane>,
	lanes: Mutex<Lanes>,
	uploads: Semaphore,
	pub(super) closed: CancellationToken,
}

impl Session {
	pub(super) fn new(
		net: Arc<Network>,
		secret: [u8; 16],
		mode: Carrier,
		limits: Limits,
		traffic: Arc<super::access::Traffic>,
	) -> Self {
		Self {
			mode,
			streams: Streams::new(
				net,
				secret,
				limits.max_streams.into(),
				limits.max_opens_per_second.into(),
				traffic,
			),
			control: Arc::default(),
			lanes: Mutex::default(),
			uploads: Semaphore::new(4 * MAX_BATCH),
			closed: CancellationToken::new(),
		}
	}

	pub(super) fn close(&self) {
		self.closed.cancel();
		self.streams.close();
	}

	fn lane(&self, id: u32) -> Option<Arc<Lane>> {
		if id == 0 {
			return Some(self.control.clone());
		}
		self.lanes.lock().unwrap().entries.get(&id).cloned()
	}

	// Новая линия появляется только после приёма OPEN. Незавершённое чтение
	// HTTP-запроса не резервирует id и не вытесняет записи для повторов.
	fn first(&self, id: u32, seq: u64, bytes: &[u8]) -> Result<Reply> {
		let mut lanes = self.lanes.lock().unwrap();
		if lanes.entries.contains_key(&id) {
			return Ok(retry());
		}
		let late = self.streams.used_lane(id);
		if !late && (seq != 1 || bytes.first() != Some(&1)) {
			return Ok(missing());
		}
		if !late && lanes.order.len() >= TOMBSTONES {
			// Старый CLOSE мог остаться без подтверждения. Сохраняем активные
			// и занятые запросом линии, освобождаем память неактивных.
			let len = lanes.order.len();
			for _ in 0..len {
				let old = lanes.order.pop_front().unwrap();
				if Arc::strong_count(&lanes.entries[&old]) == 1 && self.streams.closed_lane(old) {
					lanes.entries.remove(&old);
					self.streams.ack(old);
					break;
				}
				lanes.order.push_back(old);
			}
			if lanes.order.len() >= TOMBSTONES + super::MAX_STREAMS {
				return Ok(retry());
			}
		}
		let mut lane = Lane::default();
		let reply = self.commit(Some(id), seq, bytes, lane.up.get_mut())?;
		if !late && reply.status() == StatusCode::NO_CONTENT {
			lanes.order.push_back(id);
			lanes.entries.insert(id, Arc::new(lane));
		}
		Ok(reply)
	}

	fn commit(&self, lane: Option<u32>, seq: u64, bytes: &[u8], last: &mut Ack) -> Result<Reply> {
		let digest = Sha256::digest(bytes).into();
		if last.number == seq {
			ensure!(last.digest == digest, "conflicting retry");
		} else {
			if let Err(err) = self.streams.up(lane, bytes) {
				if err.is::<Busy>() {
					return Ok(retry());
				}
				return Err(err);
			}
			*last = Ack {
				number: seq,
				digest,
			};
		}
		Ok(response(StatusCode::NO_CONTENT)
			.header("x-up-ack", seq)
			.body(Body::empty())?)
	}

	pub(super) async fn up(&self, lane: Option<u32>, seq: u64, body: Body) -> Result<Reply> {
		if seq == 0 {
			return Ok(missing());
		}
		let id = lane.unwrap_or_default();
		let entry = self.lane(id);
		let mut ack = if let Some(entry) = &entry {
			let Ok(last) = entry.up.try_lock() else {
				return Ok(retry());
			};
			if seq != last.number && last.number.checked_add(1) != Some(seq) {
				return Ok(missing());
			}
			Some(last)
		} else {
			None
		};
		// В HTTP/2 тела запросов разных потоков могут читаться одновременно.
		let size = body.size_hint().upper().unwrap_or(MAX_BATCH as u64);
		if size > MAX_BATCH as u64 {
			return Ok(missing());
		}
		let Ok(_budget) = self.uploads.try_acquire_many(size as u32) else {
			return Ok(retry());
		};
		let Some(bytes) = read(body, MAX_BATCH, &self.closed).await else {
			return Ok(missing());
		};
		if self.closed.is_cancelled() || bytes.is_empty() {
			return Ok(missing());
		}
		match ack.as_deref_mut() {
			Some(last) => self.commit(lane, seq, &bytes, last),
			None => self.first(id, seq, &bytes),
		}
	}

	pub(super) async fn down(&self, id: Option<u32>, cursor: u64) -> Result<Reply> {
		let Some(lane) = self.lane(id.unwrap_or_default()) else {
			return if id.is_some_and(|id| self.streams.used_lane(id)) {
				empty(cursor, true)
			} else {
				Ok(missing())
			};
		};
		// Новый запрос заменяет зависший poll только на своей линии.
		let poll = self.closed.child_token();
		{
			let mut active = lane.poll.lock().unwrap();
			active.cancel();
			*active = poll.clone();
		}
		tokio::select! {
			biased;
			_ = poll.cancelled() => empty(cursor,false),
			reply = self.next(&lane,id,cursor) => reply,
		}
	}

	async fn next(&self, lane: &Lane, id: Option<u32>, cursor: u64) -> Result<Reply> {
		let mut batch = lane.down.lock().await;
		if cursor == batch.number {
			if !batch.bytes.is_empty() {
				batch.bytes = Bytes::new();
				if let Some(id) = id {
					self.streams.ack(id)
				}
			}
			let Ok(frames) = timeout(Duration::from_secs(20), self.streams.down(id)).await else {
				return empty(cursor, false);
			};
			let frames = frames?;
			if frames.is_empty() {
				return empty(cursor, true);
			}
			*batch = Batch {
				number: cursor + 1,
				bytes: frames.into(),
			};
		} else if cursor.checked_add(1) != Some(batch.number) || batch.bytes.is_empty() {
			return Ok(missing());
		}
		Ok(response(StatusCode::OK)
			.header("x-down-cursor", batch.number)
			.header(header::CONTENT_TYPE, "application/octet-stream")
			.body(Body::from(batch.bytes.clone()))?)
	}
}

fn empty(cursor: u64, closed: bool) -> Result<Reply> {
	let mut res = response(StatusCode::NO_CONTENT).header("x-down-cursor", cursor);
	if closed {
		res = res.header("x-lane-closed", "1")
	}
	Ok(res.body(Body::empty())?)
}

#[cfg(test)]
mod tests {
	use super::*;
	use futures_util::FutureExt;
	use tokio::time::advance;

	fn session() -> Result<Session> {
		Ok(Session::new(
			Network::new(vec![], false, false, false, &Default::default())?,
			[1; 16],
			Carrier::Https,
			Limits::default(),
			Default::default(),
		))
	}

	#[tokio::test(start_paused = true)]
	async fn newest_poll_replaces_waiter_and_close_wakes_it() -> Result<()> {
		let s = session()?;
		assert_eq!(s.down(None, 1).await?.status(), 404);
		let mut first = Box::pin(s.down(None, 0));
		assert!(first.as_mut().now_or_never().is_none());
		let mut second = Box::pin(s.down(None, 0));
		assert!(second.as_mut().now_or_never().is_none());
		assert_eq!(first.await?.status(), 204);
		assert!(second.as_mut().now_or_never().is_none());
		advance(Duration::from_secs(21)).await;
		assert_eq!(second.await?.headers()["x-down-cursor"], "0");
		let mut third = Box::pin(s.down(None, 0));
		assert!(third.as_mut().now_or_never().is_none());
		s.close();
		assert_eq!(third.now_or_never().unwrap()?.status(), 204);
		Ok(())
	}

	#[tokio::test]
	async fn concurrent_and_conflicting_retries() -> Result<()> {
		let s = session()?;
		let open = || Body::from(vec![1, 0, 0, 1, 0, 0, 0, 0]);
		{
			let _busy = s.control.up.lock().await;
			let retry = s.up(None, 1, open()).await?;
			assert_eq!(retry.status(), 503);
			assert_eq!(retry.headers()["retry-after"], "1");
		}
		assert_eq!(s.up(None, 0, open()).await?.status(), 404);
		assert_eq!(
			s.up(None, 1, Body::from(vec![0; MAX_BATCH + 1]))
				.await?
				.status(),
			404
		);
		assert_eq!(s.up(None, 1, open()).await?.status(), 204);
		assert_eq!(s.up(None, 1, open()).await?.status(), 204);
		assert!(
			s.up(None, 1, Body::from(vec![1, 0, 0, 2, 0, 0, 0, 0]))
				.await
				.is_err()
		);
		Ok(())
	}

	#[tokio::test(start_paused = true)]
	async fn independent_sequences_polls_and_final_ack() -> Result<()> {
		let s = Session::new(
			Network::new(vec![], false, false, false, &Default::default())?,
			[1; 16],
			Carrier::Lanes,
			Limits {
				max_streams: 1,
				..Default::default()
			},
			Default::default(),
		);
		let open = |id| Body::from(vec![1, 0, 0, id, 0, 0, 0, 0]);
		assert_eq!(s.down(Some(3), 0).await?.status(), 404);
		assert_eq!(
			s.up(Some(3), 1, Body::from(vec![3, 0, 0, 3, 0, 0, 0, 0]))
				.await?
				.status(),
			404
		);
		assert_eq!(s.up(Some(1), 2, open(1)).await?.status(), 404);
		assert_eq!(s.up(Some(1), 1, open(1)).await?.status(), 204);
		let mut first = Box::pin(s.down(Some(1), 0));
		assert!(first.as_mut().now_or_never().is_none());
		let mut control = Box::pin(s.down(Some(0), 0));
		assert!(control.as_mut().now_or_never().is_none());
		assert_eq!(s.up(Some(2), 1, open(2)).await?.status(), 204);
		assert_eq!(s.up(Some(2), 1, open(2)).await?.status(), 204);
		for _ in 0..2 {
			let close = s.down(Some(2), 0).await?;
			assert_eq!(close.headers()["x-down-cursor"], "1");
			assert_eq!(
				read(close.into_body(), 8, &s.closed)
					.await
					.unwrap()
					.as_ref(),
				&[3, 0, 0, 2, 0, 0, 0, 0]
			);
		}
		let done = s.down(Some(2), 1).await?;
		assert_eq!(done.headers()["x-lane-closed"], "1");
		assert_eq!(done.headers()["x-down-cursor"], "1");
		assert_eq!(s.up(Some(2), 1, open(2)).await?.status(), 204);
		assert_eq!(s.down(Some(2), 0).await?.status(), 404);
		assert!(first.as_mut().now_or_never().is_none());
		assert!(control.as_mut().now_or_never().is_none());
		assert_eq!(
			s.up(Some(1), 2, Body::from(vec![3, 0, 0, 1, 0, 0, 0, 0]))
				.await?
				.status(),
			204
		);
		assert_eq!(first.await?.headers()["x-lane-closed"], "1");
		assert!(control.as_mut().now_or_never().is_none());
		s.close();
		assert_eq!(control.await?.status(), 204);
		Ok(())
	}

	#[tokio::test]
	async fn evicted_lane_ignores_late_close_but_never_reopens() -> Result<()> {
		let s = Session::new(
			Network::new(vec![], false, false, false, &Default::default())?,
			[1; 16],
			Carrier::Lanes,
			Limits::default(),
			Default::default(),
		);
		let packet = |kind: u8, id: u32| {
			Body::from(
				(u64::from(kind) << 56 | u64::from(id) << 32)
					.to_be_bytes()
					.to_vec(),
			)
		};
		for id in 1..=TOMBSTONES as u32 + 2 {
			assert_eq!(s.up(Some(id), 1, packet(1, id)).await?.status(), 204);
			assert_eq!(s.up(Some(id), 2, packet(3, id)).await?.status(), 204);
		}
		assert!(s.lane(1).is_none());
		assert_eq!(s.up(Some(1), 2, packet(3, 1)).await?.status(), 204);
		assert_eq!(s.down(Some(1), 0).await?.headers()["x-lane-closed"], "1");
		assert!(s.up(Some(1), 1, packet(1, 1)).await.is_err());
		Ok(())
	}
}
