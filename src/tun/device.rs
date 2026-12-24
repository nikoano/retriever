use super::*;

pub struct Device(pub tun_rs::AsyncDevice);

impl AsyncRead for Device {
	fn poll_read(
		self: Pin<&mut Self>,
		cx: &mut TaskContext<'_>,
		buf: &mut ReadBuf<'_>,
	) -> Poll<io::Result<()>> {
		let n = ready!(self.0.poll_recv(cx, buf.initialize_unfilled()))?;
		buf.advance(n);
		Poll::Ready(Ok(()))
	}
}
impl AsyncWrite for Device {
	fn poll_write(
		self: Pin<&mut Self>,
		cx: &mut TaskContext<'_>,
		data: &[u8],
	) -> Poll<io::Result<usize>> {
		self.0.poll_send(cx, data)
	}
	fn poll_flush(self: Pin<&mut Self>, _: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
		Poll::Ready(Ok(()))
	}
	fn poll_shutdown(self: Pin<&mut Self>, _: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
		Poll::Ready(Ok(()))
	}
}
