use std::{io, os::fd::RawFd, time::Duration};

fn positive(value: u64) -> io::Result<libc::c_int> {
	i32::try_from(value)
		.ok()
		.filter(|v| *v > 0)
		.ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))
}

fn set(fd: RawFd, level: i32, option: i32, value: i32) -> io::Result<()> {
	// SAFETY: setsockopt копирует одно целое за время вызова. Владение дескриптором не меняется.
	let rc = unsafe {
		libc::setsockopt(
			fd,
			level,
			option,
			std::ptr::from_ref(&value).cast(),
			std::mem::size_of_val(&value) as libc::socklen_t,
		)
	};
	if rc == 0 {
		Ok(())
	} else {
		Err(io::Error::last_os_error())
	}
}

pub fn set_tcp_keepalive(fd: RawFd, idle: Duration, interval: Duration) -> io::Result<()> {
	let idle = positive(idle.as_secs())?;
	let interval = positive(interval.as_secs())?;
	set(fd, libc::IPPROTO_TCP, libc::TCP_KEEPALIVE, idle)?;
	set(fd, libc::IPPROTO_TCP, libc::TCP_KEEPINTVL, interval)?;
	set(fd, libc::SOL_SOCKET, libc::SO_KEEPALIVE, 1)
}

pub fn set_tcp_keepcnt(fd: RawFd, count: u32) -> io::Result<()> {
	set(
		fd,
		libc::IPPROTO_TCP,
		libc::TCP_KEEPCNT,
		positive(count.into())?,
	)
}
