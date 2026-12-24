use super::{Connection, HANDSHAKE, Protocol, Relay, udp};
use crate::BoxIo;
use anyhow::{Context, Result, ensure};
use std::{
	net::SocketAddr,
	sync::atomic::{AtomicU64, Ordering::Relaxed},
	time::Duration,
};
use tokio::{
	io::{copy_bidirectional, join},
	net::TcpStream,
	sync::Mutex,
	task::JoinSet,
	time::{sleep, timeout},
};

#[derive(Default)]
pub(super) struct Pool {
	generation: AtomicU64,
	current: Mutex<Option<Session>>,
}

struct Session {
	generation: u64,
	pinned: Option<SocketAddr>,
	conn: Connection,
}

// Различаем плановую ротацию доступа и завершение встречи. Обновление
// профиля может создать новый сеанс до закрытия каналов предыдущего.
pub(crate) struct Lease {
	connection: Connection,
	ended: tokio_util::sync::CancellationToken,
}

impl Lease {
	pub(crate) fn expired(&self) -> bool {
		!self.ended.is_cancelled()
			&& matches!(
				self.connection.close_reason(),
				Some(quinn::ConnectionError::LocallyClosed)
			)
	}
}

impl Relay {
	pub(crate) fn recover(&self) {
		if let Some(access) = self.access.get() {
			access.recover();
		}
		if let Some(pool) = self.pool.get() {
			pool.generation.fetch_add(1, Relaxed);
			if let Ok(mut session) = pool.current.try_lock() {
				session.take();
			}
		}
	}

	async fn session(&self, pinned: Option<SocketAddr>) -> Result<Connection> {
		ensure!(
			!self
				.access
				.get()
				.is_some_and(|access| access.ended.is_cancelled()),
			super::meeting::Error::Ended
		);
		let pool = self.pool.get_or_init(Default::default);
		let mut current = pool.current.lock().await;
		let generation = pool.generation.load(Relaxed);
		if let Some(session) = current.as_ref()
			&& session.generation == generation
			&& session.pinned == pinned
			&& session.conn.close_reason().is_none()
		{
			return Ok(session.conn.clone());
		}
		current.take();
		let conn = self.connect(pinned, Protocol::Tcp).await?;
		ensure!(
			pool.generation.load(Relaxed) == generation,
			"network changed during TURN handshake"
		);
		*current = Some(Session {
			generation,
			pinned,
			conn: conn.clone(),
		});
		Ok(conn)
	}

	pub(crate) async fn stream(&self, pinned: Option<SocketAddr>) -> Result<BoxIo> {
		Ok(self.tracked_stream(pinned).await?.0)
	}

	pub(crate) async fn tracked_stream(
		&self,
		pinned: Option<SocketAddr>,
	) -> Result<(BoxIo, Option<Lease>)> {
		let conn = self.session(pinned).await?;
		timeout(HANDSHAKE, async {
			let (mut send, mut recv) = conn.open_bi().await.context("opening TURN stream")?;
			send.write_all(b"T").await?;
			let mut status = [0];
			recv.read_exact(&mut status)
				.await
				.context("TURN receiver stream")?;
			ensure!(
				status == [0],
				"TURN receiver could not connect to its target"
			);
			Ok((
				Box::new(join(recv, send)) as BoxIo,
				self.access.get().map(|access| Lease {
					connection: conn,
					ended: access.ended.clone(),
				}),
			))
		})
		.await
		.context("TURN target connection timed out")?
	}
}

async fn forward(
	mut send: quinn::SendStream,
	recv: quinn::RecvStream,
	target: SocketAddr,
) -> Result<()> {
	let Ok(Ok(mut socket)) = timeout(HANDSHAKE, TcpStream::connect(target)).await else {
		send.write_all(&[1]).await?;
		send.finish()?;
		return Ok(());
	};
	socket.set_nodelay(true)?;
	send.write_all(&[0]).await?;
	// FIN от клиента ещё допускает ответ. STOP_SENDING отменяет ожидание
	// ответа, даже если локальная служба молчит после получения FIN.
	let stopped = send.stopped();
	let mut stream = join(recv, send);
	let transfer = copy_bidirectional(&mut stream, &mut socket);
	tokio::pin!(transfer, stopped);
	tokio::select! {
		result = &mut transfer => {
			result?;
			stopped.await?;
		}
		status = &mut stopped => {
			if status?.is_none() {
				transfer.await?;
			}
		}
	}
	Ok(())
}

pub(super) async fn serve(
	conn: Connection,
	target: SocketAddr,
	protocol: Protocol,
	stop: tokio_util::sync::CancellationToken,
) -> Result<()> {
	let mut hello = conn.open_uni().await?;
	hello
		.write_all(if protocol == Protocol::Socks5 {
			b"S"
		} else {
			b"T"
		})
		.await?;
	hello.finish()?;
	let mut streams = JoinSet::new();
	loop {
		tokio::select! {
			biased;
			_ = stop.cancelled() => {
				while let Some(job) = streams.join_next().await {job?;}
				return Ok(());
			}
			_ = sleep(Duration::from_secs(60)), if streams.is_empty() => return Ok(()),
			Some(result) = streams.join_next() => result?,
			next = conn.accept_bi(), if streams.len() < 128 => {
				let (send, mut recv) = next?;
				// Ассоциация UDP владеет всеми датаграммами соединения. Только
				// первый поток может выбрать этот режим на SOCKS5-приёмнике.
				let first = recv.id().index() == 0;
				if first {
					let mut kind = [0];
					timeout(HANDSHAKE, recv.read_exact(&mut kind)).await??;
					if kind == *b"U" && protocol == Protocol::Socks5 {
						return tokio::select! {
							_ = stop.cancelled() => Ok(()),
							result = udp::serve_socks(conn, target, send, recv) => result,
						};
					}
					ensure!(kind == *b"T", "invalid TURN stream type");
				}
				streams.spawn(async move {
					if !first {
						let mut kind = [0];
						if !matches!(timeout(HANDSHAKE,recv.read_exact(&mut kind)).await, Ok(Ok(()))) || kind != *b"T" {
							return;
						}
					}
					if let Err(error) = forward(send, recv, target).await {
						tracing::debug!("TURN stream ended: {error:#}");
					}
				});
			}
		}
	}
}
