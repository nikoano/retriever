use crate::MTU;
use block2::RcBlock;
use objc2::rc::{Retained, autoreleasepool};
use objc2_foundation::{NSArray, NSData, NSNumber};
use objc2_network_extension::NEPacketTunnelFlow;
use std::{
	collections::VecDeque,
	io,
	pin::Pin,
	ptr::NonNull,
	task::{Context, Poll, ready},
};
use tokio::{
	io::{AsyncRead, AsyncWrite, ReadBuf},
	sync::mpsc,
};

pub struct Device {
	flow: Retained<NEPacketTunnelFlow>,
	batch: VecDeque<Vec<u8>>,
	pending: Option<mpsc::Receiver<VecDeque<Vec<u8>>>>,
}

impl Device {
	pub fn new(flow: Retained<NEPacketTunnelFlow>) -> Self {
		Self {
			flow,
			batch: VecDeque::new(),
			pending: None,
		}
	}
}

// Потоком пакетов владеет единственный Device. Одновременно ожидаем только
// один readPackets, его callback передаёт в Tokio копии байтов.
unsafe impl Send for Device {}

impl AsyncRead for Device {
	fn poll_read(
		mut self: Pin<&mut Self>,
		cx: &mut Context<'_>,
		buf: &mut ReadBuf<'_>,
	) -> Poll<io::Result<()>> {
		loop {
			if let Some(packet) = self.batch.pop_front() {
				if packet.is_empty() || packet.len() > buf.remaining() {
					continue;
				}
				buf.put_slice(&packet);
				return Poll::Ready(Ok(()));
			}
			if self.pending.is_none() {
				let (tx, rx) = mpsc::channel(1);
				self.pending = Some(rx);
				let handler = RcBlock::new(
					move |packets: NonNull<NSArray<NSData>>, _: NonNull<NSArray<NSNumber>>| {
						let data = unsafe { packets.as_ref() }
							.to_vec()
							.into_iter()
							.filter(|p| p.len() <= MTU as usize)
							.map(|p| p.to_vec())
							.collect();
						let _ = tx.try_send(data);
					},
				);
				unsafe { self.flow.readPacketsWithCompletionHandler(&handler) };
			}
			let next = ready!(self.pending.as_mut().unwrap().poll_recv(cx));
			self.pending = None;
			self.batch = next.ok_or(io::ErrorKind::BrokenPipe)?;
		}
	}
}

impl AsyncWrite for Device {
	fn poll_write(
		self: Pin<&mut Self>,
		_: &mut Context<'_>,
		data: &[u8],
	) -> Poll<io::Result<usize>> {
		let family = match data.first().map(|b| b >> 4) {
			Some(4) => libc::AF_INET,
			Some(6) => libc::AF_INET6,
			_ => return Poll::Ready(Err(io::ErrorKind::InvalidData.into())),
		};
		let sent = autoreleasepool(|_| unsafe {
			self.flow.writePackets_withProtocols(
				&NSArray::from_retained_slice(&[NSData::with_bytes(data)]),
				&NSArray::from_retained_slice(&[NSNumber::numberWithInt(family)]),
			)
		});
		Poll::Ready(if sent {
			Ok(data.len())
		} else {
			Err(io::ErrorKind::BrokenPipe.into())
		})
	}

	fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
		Poll::Ready(Ok(()))
	}
	fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
		Poll::Ready(Ok(()))
	}
}
