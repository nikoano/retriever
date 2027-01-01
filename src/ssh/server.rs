use std::{
	collections::HashMap,
	net::{IpAddr, SocketAddr},
	path::PathBuf,
	sync::Arc,
	time::Duration,
};

use anyhow::{Context, Result, ensure};
use russh::{
	ChannelOpenFailure,
	keys::{PrivateKey, PublicKey},
	server,
};
use serde::Deserialize;
use tokio::{
	io::copy_bidirectional,
	net::{TcpListener, TcpStream},
	sync::{Semaphore, oneshot},
	task::{JoinHandle, JoinSet},
	time::timeout,
};

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Server {
	pub listen: SocketAddr,
	pub username: String,
	#[serde(default, deserialize_with = "super::supplied")]
	pub host_key: Option<PathBuf>,
	#[serde(default, deserialize_with = "super::supplied")]
	pub host_key_content: Option<zeroize::Zeroizing<String>>,
	#[serde(default, deserialize_with = "super::supplied")]
	pub authorized_keys: Option<PathBuf>,
	#[serde(default, deserialize_with = "super::supplied")]
	pub authorized_keys_content: Option<String>,
	#[serde(default)]
	pub allow_reverse: bool,
	#[serde(default)]
	pub gateway_ports: bool,
}

impl std::hash::Hash for Server {
	fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
		let Self {
			listen,
			username,
			host_key,
			host_key_content,
			authorized_keys,
			authorized_keys_content,
			allow_reverse,
			gateway_ports,
		} = self;
		(
			listen,
			username,
			host_key,
			host_key_content.as_deref(),
			authorized_keys,
			authorized_keys_content,
			allow_reverse,
			gateway_ports,
		)
			.hash(state)
	}
}

impl Server {
	fn keys(&self) -> Result<(PrivateKey, Vec<PublicKey>)> {
		ensure!(!self.username.is_empty(), "SSH username is required");
		ensure!(
			!self.gateway_ports || self.allow_reverse,
			"SSH gatewayPorts requires allowReverse"
		);
		let host_key = super::secret_key(
			self.host_key.as_deref(),
			self.host_key_content.as_ref(),
			"hostKey",
			None,
		)?;
		let file = super::key_text(
			self.authorized_keys.as_deref(),
			self.authorized_keys_content.as_deref(),
			"authorizedKeys",
		)?;
		let mut authorized = Vec::new();
		for (i, line) in file.lines().enumerate() {
			let line = line.trim();
			if !line.is_empty() && !line.starts_with('#') {
				authorized
					.push(PublicKey::from_openssh(line).map_err(|_| {
						anyhow::anyhow!("invalid SSH public key on line {}", i + 1)
					})?);
			}
		}
		ensure!(!authorized.is_empty(), "SSH authorizedKeys is empty");
		Ok((host_key, authorized))
	}

	pub fn validate(&self) -> Result<()> {
		self.keys().map(|_| ())
	}
}

struct Access {
	shutdown: crate::net::Shutdown,
	config: Server,
	authorized: Vec<PublicKey>,
}

struct Peer {
	access: Arc<Access>,
	logged_in: Option<oneshot::Sender<()>>,
	forwards: HashMap<(String, u32), JoinHandle<()>>,
}

impl Drop for Peer {
	fn drop(&mut self) {
		for task in self.forwards.values() {
			task.abort();
		}
	}
}

pub async fn serve(
	cfg: Server,
	shutdown: crate::net::Shutdown,
	metrics: Arc<crate::metrics::Metrics>,
) -> Result<()> {
	let socket = TcpListener::bind(cfg.listen)
		.await
		.context(crate::runtime::Bind("SSH", cfg.listen))?;
	run_inner(cfg, socket, shutdown, metrics).await
}

#[cfg(test)]
pub(super) async fn run(
	cfg: Server,
	socket: TcpListener,
	shutdown: crate::net::Shutdown,
) -> Result<()> {
	run_inner(cfg, socket, shutdown, Default::default()).await
}

async fn run_inner(
	mut cfg: Server,
	socket: TcpListener,
	shutdown: crate::net::Shutdown,
	metrics: Arc<crate::metrics::Metrics>,
) -> Result<()> {
	let (key, authorized) = cfg.keys()?;
	cfg.host_key_content = None;
	cfg.authorized_keys_content = None;
	shutdown.ready().await;
	let mut options = server::Config::default();
	options.keys.push(key);
	options.methods = russh::MethodSet::from(&[russh::MethodKind::PublicKey][..]);
	options.auth_rejection_time_initial = Some(Duration::ZERO);
	options.keepalive_interval = Some(Duration::from_secs(30));
	let options = Arc::new(options);
	let access = Arc::new(Access {
		shutdown,
		config: cfg,
		authorized,
	});
	let handshakes = Arc::new(Semaphore::new(32));
	let mut clients = JoinSet::new();
	loop {
		let (stream, _) = tokio::select! {
			biased;
			_ = access.shutdown.stop.cancelled() => {
				// Сессии нужны до закрытия каналов. Пустые сеансы не задерживают выход.
				clients.detach_all();
				return Ok(());
			}
			accepted = crate::net::accept_tcp(&socket) => accepted?,
			_ = clients.join_next(), if !clients.is_empty() => continue,
		};
		let Ok(permit) = handshakes.clone().try_acquire_owned() else {
			continue;
		};
		if let Err(error) = stream.set_nodelay(true) {
			tracing::debug!("SSH TCP_NODELAY failed: {error}");
			continue;
		}
		let (tx, rx) = oneshot::channel();
		let peer = Peer {
			access: access.clone(),
			logged_in: Some(tx),
			forwards: HashMap::new(),
		};
		let options = options.clone();
		let metrics = metrics.clone();
		clients.spawn(
			access
				.shutdown
				.force
				.clone()
				.run_until_cancelled_owned(async move {
					let stream = metrics.measure(stream, crate::metrics::Service::Ssh);
					let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
					let Ok(Ok((_handle, session))) = tokio::time::timeout_at(
						deadline,
						server::start_stream(options, stream, peer),
					)
					.await
					else {
						metrics.fail(crate::metrics::Service::Ssh);
						return;
					};
					tokio::pin!(session);
					let ready = tokio::select! {
						_ = &mut session => false,
						_ = tokio::time::sleep_until(deadline) => false,
						result = rx => result.is_ok(),
					};
					if !ready {
						metrics.fail(crate::metrics::Service::Ssh);
						return;
					}
					drop(permit);
					let _ = session.await;
				}),
		);
	}
}

impl server::Handler for Peer {
	type Error = anyhow::Error;
	async fn auth_publickey(
		&mut self,
		user: &str,
		key: server::VerifiedPublicKey<'_>,
	) -> Result<server::Auth> {
		Ok(
			if self.access.config.username == user
				&& self
					.access
					.authorized
					.iter()
					.any(|k| k.key_data() == key.public_key.key_data())
			{
				server::Auth::Accept
			} else {
				server::Auth::reject()
			},
		)
	}

	async fn auth_succeeded(&mut self, _: &mut server::Session) -> Result<()> {
		if let Some(tx) = self.logged_in.take() {
			let _ = tx.send(());
		}
		Ok(())
	}

	// Остальные виды каналов, в том числе session для shell и exec, russh отклоняет.
	async fn channel_open_direct_tcpip(
		&mut self,
		channel: russh::Channel<server::Msg>,
		host: &str,
		port: u32,
		_: &str,
		_: u32,
		reply: server::ChannelOpenHandle,
		_: &mut server::Session,
	) -> Result<()> {
		if self.access.shutdown.stop.is_cancelled() {
			return Ok(());
		}
		let Ok(port) = u16::try_from(port) else {
			return Ok(());
		};
		let host = host.to_owned();
		self.access.shutdown.spawn(async move {
			if let Ok(Ok(mut socket)) = timeout(
				Duration::from_secs(15),
				TcpStream::connect((host.as_str(), port)),
			)
			.await
			{
				reply.accept().await;
				let _ = copy_bidirectional(&mut channel.into_stream(), &mut socket).await;
			} else {
				reply.reject(ChannelOpenFailure::ConnectFailed).await;
			}
		});
		Ok(())
	}

	async fn tcpip_forward(
		&mut self,
		address: &str,
		port: &mut u32,
		session: &mut server::Session,
	) -> Result<bool> {
		if self.access.shutdown.stop.is_cancelled() || !self.access.config.allow_reverse {
			return Ok(false);
		}
		let ip: IpAddr = match address {
			"localhost" => std::net::Ipv4Addr::LOCALHOST.into(),
			"" | "*" => std::net::Ipv4Addr::UNSPECIFIED.into(),
			_ => match address.parse() {
				Ok(ip) => ip,
				Err(_) => return Ok(false),
			},
		};
		if !ip.is_loopback() && !self.access.config.gateway_ports {
			return Ok(false);
		}
		let Ok(p) = u16::try_from(*port) else {
			return Ok(false);
		};
		let Ok(listener) = TcpListener::bind((ip, p)).await else {
			return Ok(false);
		};
		*port = listener.local_addr()?.port().into();
		let binding = (address.to_owned(), *port);
		self.forwards.insert(
			binding.clone(),
			tokio::spawn(forward(
				listener,
				binding,
				session.handle(),
				self.access.shutdown.clone(),
			)),
		);
		Ok(true)
	}

	async fn cancel_tcpip_forward(
		&mut self,
		address: &str,
		port: u32,
		_: &mut server::Session,
	) -> Result<bool> {
		if let Some(task) = self.forwards.remove(&(address.to_owned(), port)) {
			task.abort();
			return Ok(true);
		}
		Ok(false)
	}
}

async fn forward(
	listener: TcpListener,
	binding: (String, u32),
	handle: server::Handle,
	shutdown: crate::net::Shutdown,
) {
	let slots = Arc::new(Semaphore::new(128));
	loop {
		let accepted = tokio::select! {
			biased;
			_ = shutdown.stop.cancelled() => return,
			result = crate::net::accept_tcp(&listener) => result,
		};
		let (mut socket, peer) = match accepted {
			Ok(connection) => connection,
			Err(error) => {
				tracing::warn!("SSH reverse listener failed: {error}");
				// Клиент повторно регистрирует удалённые порты при переподключении.
				let _ = handle
					.disconnect(
						russh::Disconnect::ByApplication,
						"reverse listener failed".into(),
						String::new(),
					)
					.await;
				return;
			}
		};
		let Ok(permit) = slots.clone().try_acquire_owned() else {
			continue;
		};
		// OpenSSH сверяет и порт, и исходную строку привязки, включая localhost.
		let (address, port) = binding.clone();
		let handle = handle.clone();
		shutdown.spawn(async move {
			let _permit = permit;
			let open = handle.channel_open_forwarded_tcpip(
				address,
				port,
				peer.ip().to_string(),
				peer.port().into(),
			);
			if let Ok(Ok(channel)) = timeout(Duration::from_secs(15), open).await {
				let _ = copy_bidirectional(&mut channel.into_stream(), &mut socket).await;
			}
		});
	}
}
