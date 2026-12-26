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
	for upstream in &cfg.upstreams {
		if let Upstream::Ssh(ssh) = upstream {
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
	if routes.is_empty() && cfg.telegram.is_none() {
		return Ok(None);
	}
	// Порты другого процесса не должны дополнять чистый reverse до смешанного режима.
	let listeners = (
		cfg.smart_dns.as_ref().map(|s| s.listeners()),
		cfg.vless.as_ref().map(|l| l.listen),
		cfg.http.as_ref().map(|l| l.listen),
		cfg.socks.as_ref().map(|l| l.listen),
		cfg.metrics.as_ref().map(|l| l.listen),
		cfg.mirror.as_ref().map(|l| l.listen),
		cfg.server.as_ref().map(|l| l.listen),
		cfg.tunnels.iter().map(|t| t.listen).collect::<Vec<_>>(),
	);
	let digest = Sha256::digest(serde_json::to_vec(&(routes, listeners))?);
	Ok(Some(format!(
		"\0retriever.reverse.{}",
		base16ct::lower::encode_string(&digest)
	)))
}

// Получаем эффективный UID тем же способом, что у второй стороны, без /proc.
fn uid() -> Result<u32> {
	Ok(UnixStream::pair()?.0.peer_cred()?.uid())
}

pub async fn check(address: &str) -> Result<bool> {
	timeout(Duration::from_secs(2), async {
		let mut socket = UnixStream::connect(address)
			.await
			.context("SSH reverse status unavailable")?;
		ensure!(
			socket.peer_cred()?.uid() == uid()?,
			"run health as the Retriever service user"
		);
		let status = socket.read_u8().await?;
		ensure!(matches!(status, 1 | 2), "SSH reverse forwarding not ready");
		// Временные службы могут слушать на других портах.
		Ok::<_, anyhow::Error>(status == 2)
	})
	.await
	.context("SSH reverse status timed out")?
}

pub async fn serve(address: String, net: Arc<Network>, temporary: bool) -> Result<()> {
	let listener = UnixListener::bind(address).context("bind SSH reverse status socket")?;
	let user = uid()?;
	net.shutdown.ready().await;
	loop {
		let accepted = tokio::select! {
			biased;
			_ = net.shutdown.stop.cancelled() => return Ok(()),
			result = listener.accept() => result,
		};
		let (mut socket, _) = match accepted {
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
		let ready = net
			.upstream_stats()
			.filter_map(|(_, _, pool)| pool)
			.all(|pool| pool.reverse_ready());
		let _ = socket
			.write_u8(if ready && temporary {
				2
			} else {
				u8::from(ready)
			})
			.await;
	}
}
