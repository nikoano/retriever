mod pool;
mod server;
#[cfg(test)]
mod tests;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use russh::{
	ChannelOpenFailure, client,
	keys::{self, PrivateKey, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate},
};
use serde::Deserialize;
use tokio::{io::copy_bidirectional, net::TcpStream, sync::Semaphore, time::timeout};

pub use pool::Pool;
pub use server::{Server, serve};

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Ssh {
	pub host: String,
	#[serde(default = "ssh_port")]
	pub port: u16,
	pub username: String,
	pub private_key: PathBuf,
	pub known_hosts: PathBuf,
	#[serde(default)]
	pub pool: Limits,
	#[serde(default)]
	pub reverse: Vec<Reverse>,
}

fn ssh_port() -> u16 {
	22
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Reverse {
	pub listen: SocketAddr,
	pub target: String,
}

#[derive(Clone, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Limits {
	pub min_connections: usize,
	pub max_connections: usize,
	pub target_channels_per_connection: usize,
	pub max_channels_per_connection: usize,
	pub max_concurrent_handshakes: usize,
	pub max_queue: usize,
	#[serde(with = "awhile::serde")]
	pub idle_timeout: Duration,
	#[serde(with = "awhile::serde")]
	pub timeout: Duration,
}

impl Default for Limits {
	fn default() -> Self {
		Self {
			min_connections: 0,
			max_connections: 16,
			target_channels_per_connection: 8,
			max_channels_per_connection: 128,
			max_concurrent_handshakes: 2,
			max_queue: 256,
			idle_timeout: Duration::from_secs(300),
			timeout: Duration::from_secs(15),
		}
	}
}

struct Identity {
	cfg: Ssh,
	private_key: Arc<PrivateKey>,
	host_keys: Vec<PublicKey>,
}

impl Identity {
	fn load(cfg: Ssh) -> Result<Self> {
		let p = &cfg.pool;
		ensure!(
			!cfg.username.is_empty() && !cfg.host.is_empty() && cfg.port != 0,
			"SSH requires host, port and username"
		);
		ensure!(
			p.max_connections > 0 && p.min_connections <= p.max_connections,
			"invalid SSH connection limits"
		);
		ensure!(
			p.target_channels_per_connection > 0
				&& p.target_channels_per_connection <= p.max_channels_per_connection
				&& p.max_channels_per_connection <= tokio::sync::Semaphore::MAX_PERMITS,
			"invalid SSH channel limits"
		);
		ensure!(
			p.max_queue > 0
				&& p.max_queue <= tokio::sync::Semaphore::MAX_PERMITS
				&& p.max_concurrent_handshakes > 0
				&& !p.timeout.is_zero(),
			"invalid SSH queue, handshake limit or timeout"
		);
		for (i, reverse) in cfg.reverse.iter().enumerate() {
			ensure!(
				reverse.listen.port() != 0
					&& !cfg.reverse[..i]
						.iter()
						.any(|r| r.listen.port() == reverse.listen.port()),
				"SSH reverse ports must be unique and nonzero"
			);
			ensure!(
				reverse.target.rsplit_once(':').is_some_and(
					|(host, port)| !host.is_empty() && port.parse::<u16>().is_ok_and(|p| p > 0)
				),
				"invalid reverse target, expected host:port"
			);
		}
		let private_key =
			Arc::new(keys::load_secret_key(&cfg.private_key, None).context("SSH privateKey")?);
		// russh читает known_hosts по пути и молча пропускает строки с маркерами.
		let read_hosts = || std::fs::read_to_string(&cfg.known_hosts).context("SSH knownHosts");
		let hosts = read_hosts()?;
		for (i, line) in hosts.lines().enumerate() {
			if let Some(marker) = line
				.trim_start_matches('\u{feff}')
				.split_whitespace()
				.next()
				.filter(|s| s.starts_with('@'))
			{
				anyhow::bail!(
					"unsupported SSH knownHosts marker {marker:?} on line {}. Use a dedicated file of trusted public keys",
					i + 1
				);
			}
		}
		let host_keys: Vec<_> =
			keys::known_hosts::known_host_keys_path(&cfg.host, cfg.port, &cfg.known_hosts)?
				.into_iter()
				.map(|(_, key)| key)
				.collect();
		ensure!(
			read_hosts()? == hosts,
			"SSH knownHosts changed while loading"
		);
		ensure!(
			!host_keys.is_empty(),
			"no trusted key for {}:{} in knownHosts",
			cfg.host,
			cfg.port
		);
		Ok(Self {
			cfg,
			private_key,
			host_keys,
		})
	}

	async fn login(
		self: Arc<Self>,
		reverse: bool,
		slots: Arc<Semaphore>,
	) -> Result<client::Handle<Client>> {
		let cfg = &self.cfg;
		let mut options = client::Config::default();
		options.nodelay = true;
		options.keepalive_interval = Some(Duration::from_secs(30));
		options.max_channels = cfg.pool.max_channels_per_connection;
		let handler = Client {
			slots,
			identity: self.clone(),
			reverse,
		};
		let mut session =
			client::connect(Arc::new(options), (cfg.host.as_str(), cfg.port), handler).await?;
		let key = PrivateKeyWithHashAlg::new(
			self.private_key.clone(),
			if matches!(self.private_key.algorithm(), keys::Algorithm::Rsa { .. }) {
				session.best_supported_rsa_hash().await?.flatten()
			} else {
				None
			},
		);
		ensure!(
			session
				.authenticate_publickey(&cfg.username, key)
				.await?
				.success(),
			"SSH public key rejected"
		);
		if reverse {
			for r in &cfg.reverse {
				session
					.tcpip_forward(r.listen.ip().to_string(), r.listen.port().into())
					.await
					.context("SSH remote port forwarding denied")?;
			}
		}
		Ok(session)
	}
}

struct Client {
	slots: Arc<Semaphore>,
	identity: Arc<Identity>,
	reverse: bool,
}

impl client::Handler for Client {
	type Error = anyhow::Error;
	async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool> {
		Ok(matches!(key, PublicKeyOrCertificate::PublicKey{key,..}
			if self.identity.host_keys.iter().any(|trusted| trusted.key_data() == key.key_data())))
	}

	async fn server_channel_open_forwarded_tcpip(
		&mut self,
		channel: russh::Channel<client::Msg>,
		_address: &str,
		port: u32,
		_origin: &str,
		_origin_port: u32,
		reply: client::ChannelOpenHandle,
		_session: &mut client::Session,
	) -> Result<()> {
		let cfg = &self.identity.cfg;
		// OpenSSH может вернуть конкретный IP вместо wildcard. Порты уникальны для одного выхода.
		let Some(rule) = cfg
			.reverse
			.iter()
			.find(|r| self.reverse && u32::from(r.listen.port()) == port)
		else {
			return Ok(());
		};
		let Ok(permit) = self.slots.clone().try_acquire_owned() else {
			reply.reject(ChannelOpenFailure::ResourceShortage).await;
			return Ok(());
		};
		let target = rule.target.clone();
		let deadline = cfg.pool.timeout;
		tokio::spawn(async move {
			let _permit = permit;
			if let Ok(Ok(mut socket)) = timeout(deadline, TcpStream::connect(target)).await {
				reply.accept().await;
				let _ = copy_bidirectional(&mut socket, &mut channel.into_stream()).await;
			} else {
				reply.reject(ChannelOpenFailure::ConnectFailed).await;
			}
		});
		Ok(())
	}
}
