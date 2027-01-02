use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use tokio::{
	io::{AsyncReadExt, AsyncWriteExt},
	net::{UnixListener, UnixStream},
	time::timeout,
};

use crate::{
	config::{Config, Upstream},
	net::Network,
};

// Linux abstract UNIX socket живёт только в сетевом пространстве имён процесса.
// В адрес входят параметры пробросов, без ключей, паролей и путей к файлам.
pub fn address(cfg: &Config) -> Result<Option<String>> {
	let mut routes = Vec::new();
	let mut relays = Vec::new();
	let mut turns = Vec::new();
	for upstream in &cfg.upstreams {
		if let Upstream::Ssh(ssh) = upstream {
			if !ssh.reverse.is_empty()
				&& let Some(relay) = &ssh.https_relay
			{
				relays.push((routes.len(), ssh.reverse.len(), &relay.address, relay.ip));
			}
			if !ssh.reverse.is_empty()
				&& let Some(turn) = &ssh.turn_relay
			{
				turns.push((
					routes.len(),
					ssh.reverse.len(),
					&turn.address,
					turn.ip,
					turn.transport.unwrap_or_default() as u8,
					turn.provider,
					turn.peer,
					&turn.public_key,
				));
			}
			for rule in &ssh.reverse {
				routes.push((
					&ssh.host,
					ssh.port,
					&ssh.username,
					rule.listen,
					&rule.target,
				));
			}
		}
	}
	if routes.is_empty() && cfg.telegram.is_none() && !cfg.management.controlled() {
		return Ok(None);
	}
	// Порты другого процесса не должны дополнять чистый reverse до смешанного режима.
	let mut listeners = cfg.local_listeners();
	listeners.sort_unstable();
	let digest = if !turns.is_empty() {
		Sha256::digest(serde_json::to_vec(&(routes, listeners, relays, turns))?)
	} else if relays.is_empty() {
		Sha256::digest(serde_json::to_vec(&(routes, listeners))?)
	} else {
		Sha256::digest(serde_json::to_vec(&(routes, listeners, relays))?)
	};
	Ok(Some(format!(
		"\0retriever.reverse.{}",
		base16ct::lower::encode_string(&digest)
	)))
}

#[cfg(test)]
#[test]
fn https_relay_health_distinguishes_the_route_but_ignores_credentials() -> Result<()> {
	let key = |relay: &str| {
		address(&crate::config::parse(&noyalib::from_str(&format!(
			"upstreams: [{{type: ssh, host: ssh.invalid, username: guest, agent: true, reverse: [{{listen: '127.0.0.1:2222', target: '127.0.0.1:22'}}]{relay}}}]"
		))?)?)
	};
	let relay = ", httpsRelay: {address: 'edge.invalid:443', ip: 192.0.2.1, auth: {username: user, password: first}}";
	let active = key(relay)?;
	assert_ne!(active, key("")?);
	assert_ne!(active, key(&relay.replace("edge", "other"))?);
	assert_ne!(active, key(&relay.replace("192.0.2.1", "192.0.2.2"))?);
	assert_eq!(active, key(&relay.replace("first", "second"))?);
	Ok(())
}

// Получаем эффективный UID тем же способом, что у второй стороны, без /proc.
fn uid() -> Result<u32> {
	Ok(UnixStream::pair()?.0.peer_cred()?.uid())
}

pub async fn check(address: &str) -> Result<bool> {
	use crate::language::t;
	timeout(Duration::from_secs(2), async {
		let mut socket = UnixStream::connect(address).await.context(t(
			"Нет данных об обратных пробросах SSH",
			"SSH reverse status unavailable",
			"无法获取 SSH 反向转发状态",
		))?;
		ensure!(
			socket.peer_cred()?.uid() == uid()?,
			t(
				"Запустите health от пользователя службы Retriever",
				"run health as the Retriever service user",
				"请以 Retriever 服务用户身份运行 health"
			)
		);
		let status = socket.read_u8().await?;
		ensure!(
			matches!(status, 1 | 2),
			t(
				"Обратные пробросы SSH не готовы",
				"SSH reverse forwarding not ready",
				"SSH 反向转发尚未就绪"
			)
		);
		// Временные службы могут слушать на других портах.
		Ok::<_, anyhow::Error>(status == 2)
	})
	.await
	.context(t(
		"Истекло время проверки обратных пробросов SSH",
		"SSH reverse status timed out",
		"查询 SSH 反向转发状态超时",
	))?
}

pub(crate) fn status(net: &Network, temporary: bool) -> u8 {
	let ready = net
		.upstream_stats()
		.filter_map(|(_, _, pool)| pool)
		.all(|p| p.reverse_ready());
	if ready && temporary {
		2
	} else {
		u8::from(ready)
	}
}

// Сокет контроля живёт всё время работы бота, включая переключение портов.
pub fn managed(
	address: String,
	state: tokio::sync::watch::Receiver<Option<Arc<crate::runtime::View>>>,
) -> Result<tokio_util::task::AbortOnDropHandle<Result<()>>> {
	let listener = UnixListener::bind(address).context("bind managed status socket")?;
	let user = uid()?;
	Ok(tokio_util::task::AbortOnDropHandle::new(tokio::spawn(
		respond(listener, user, move || {
			state
				.borrow()
				.as_ref()
				.filter(|v| v.ready)
				.map_or(0, |v| status(&v.net, true))
		}),
	)))
}
pub async fn serve(address: String, net: Arc<Network>) -> Result<()> {
	let listener = UnixListener::bind(address).context("bind SSH reverse status socket")?;
	let user = uid()?;
	net.shutdown.ready().await;
	tokio::select! {
		_=net.shutdown.stop.cancelled()=>Ok(()),
		result=respond(listener,user,||status(&net,false))=>result,
	}
}
async fn respond(listener: UnixListener, user: u32, read: impl Fn() -> u8) -> Result<()> {
	loop {
		let (mut socket, _) = match listener.accept().await {
			Ok(client) => client,
			Err(error) => {
				tracing::warn!(%error, "SSH reverse status accept failed");
				tokio::time::sleep(Duration::from_secs(1)).await;
				continue;
			}
		};
		if !socket.peer_cred().is_ok_and(|peer| peer.uid() == user) {
			continue;
		}
		let _ = socket.write_u8(read()).await;
	}
}
