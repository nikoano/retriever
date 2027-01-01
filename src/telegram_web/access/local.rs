// У retriever setup отдельный процесс. Абстрактный сокет Linux существует
// только пока работает вход. По нему передаются счётчики и команды без секретов.
use super::{Registry, WebKey};
use crate::net::Network;
use anyhow::{Result, ensure};
use nix::{
	sys::socket::{getsockopt, sockopt::PeerCredentials},
	unistd::Uid,
};
use std::{
	io::{Read, Write},
	net::Shutdown,
	os::{
		linux::net::SocketAddrExt,
		unix::net::{SocketAddr, UnixListener, UnixStream},
	},
	sync::{Arc, Mutex},
	time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const TIMEOUT: Duration = Duration::from_secs(2);

fn address(id: [u8; 32]) -> std::io::Result<SocketAddr> {
	SocketAddr::from_abstract_name(format!(
		"retriever.web.{}",
		base16ct::lower::encode_string(&id)
	))
}

pub(super) fn connect(id: [u8; 32]) -> Result<UnixStream> {
	let client = UnixStream::connect_addr(&address(id)?)?;
	let uid = getsockopt(&client, PeerCredentials)?.uid();
	ensure!(
		uid == Uid::effective().as_raw() || Uid::effective().is_root(),
		"unknown listener owner"
	);
	client.set_read_timeout(Some(TIMEOUT))?;
	client.set_write_timeout(Some(TIMEOUT))?;
	Ok(client)
}

pub(super) fn request(
	mut client: UnixStream,
	fingerprint: [u8; 32],
	change: Option<(&str, bool)>,
) -> Result<Vec<WebKey>> {
	client.write_all(&fingerprint)?;
	client.write_all(&serde_json::to_vec(&change)?)?;
	client.shutdown(Shutdown::Write)?;
	let mut data = Vec::new();
	client.take(8 << 20).read_to_end(&mut data)?;
	Ok(serde_json::from_slice(&data)?)
}

async fn serve(
	mut client: tokio::net::UnixStream,
	fingerprint: [u8; 32],
	state: &Arc<Mutex<Registry>>,
) -> Result<()> {
	let uid = client.peer_cred()?.uid();
	ensure!(
		uid == 0 || uid == Uid::effective().as_raw(),
		"unknown local user"
	);
	let mut buf = Vec::new();
	(&mut client).take(256).read_to_end(&mut buf).await?;
	if buf.is_empty() {
		return Ok(());
	}
	let Some(data) = buf.strip_prefix(&fingerprint) else {
		return Ok(());
	};
	let change: Option<(String, bool)> = serde_json::from_slice(data)?;
	let rows = match change {
		None => state.lock().unwrap().list(),
		Some((id, enabled)) => Registry::set_enabled(state, &id, enabled)
			.into_iter()
			.collect(),
	};
	client.write_all(&serde_json::to_vec(&rows)?).await?;
	Ok(())
}

fn bind(id: [u8; 32]) -> Result<tokio::net::UnixListener> {
	let socket = UnixListener::bind_addr(&address(id)?)?;
	socket.set_nonblocking(true)?;
	Ok(tokio::net::UnixListener::from_std(socket)?)
}

pub(super) fn listen(id: [u8; 32], state: Arc<Mutex<Registry>>, net: &Network) {
	let Ok(socket) = bind(state.lock().unwrap().local_id) else {
		tracing::warn!("Telegram WEB local TUI control unavailable");
		return;
	};
	let stop = net.shutdown.stop.clone();
	net.shutdown.spawn(async move {
		loop {
			tokio::select! {
				_ = stop.cancelled()=>break,
				accepted=socket.accept()=>{
					let Ok((client,_))=accepted else {break};
					let _=tokio::time::timeout(TIMEOUT,serve(client,id,&state)).await;
				}
			}
		}
	});
}
