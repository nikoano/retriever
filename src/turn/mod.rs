mod allocation;
mod identity;
pub mod meeting;
mod tcp;
pub(crate) use tcp::Lease;
#[cfg(test)]
pub(crate) mod test_server;
pub(crate) mod udp;

use crate::{
	config::{Login, authority, supplied},
	net::{self, Shutdown},
};
use anyhow::{Context, Result, ensure};
use identity::PrivateKey;
use quinn::{Connection, Endpoint, TransportConfig};
use serde::Deserialize;
use std::{
	net::{IpAddr, Ipv4Addr, SocketAddr},
	path::PathBuf,
	sync::Arc,
	time::Duration,
};
use tokio::{net::lookup_host, task::JoinSet, time::timeout};
use tokio_rustls::rustls::pki_types::ServerName;

const HANDSHAKE: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Default, Deserialize, serde::Serialize, Hash, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
	#[default]
	Udp,
	Tcp,
	Tls,
}

#[derive(Clone, Deserialize, Hash)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Relay {
	#[serde(default, deserialize_with = "supplied")]
	pub address: Option<String>,
	#[serde(default, deserialize_with = "supplied")]
	pub ip: Option<IpAddr>,
	#[serde(default, deserialize_with = "supplied")]
	pub transport: Option<Transport>,
	#[serde(default, deserialize_with = "supplied")]
	pub ca_file: Option<PathBuf>,
	#[serde(default, deserialize_with = "supplied")]
	auth: Option<Login>,
	#[serde(default, deserialize_with = "supplied")]
	pub provider: Option<meeting::Provider>,
	#[serde(default, deserialize_with = "supplied")]
	meeting_link: Option<String>,
	#[serde(skip)]
	access: crate::config::Prepared<Arc<meeting::Access>>,
	#[serde(skip)]
	tun_endpoint: crate::config::Prepared<(SocketAddr, Transport, String)>,
	pub peer: SocketAddr,
	private_key_content: PrivateKey,
	pub public_key: String,
	#[serde(skip)]
	pool: crate::config::Prepared<Arc<tcp::Pool>>,
}

#[derive(Deserialize, Hash)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Local {
	pub listen: SocketAddr,
	pub(crate) turn_relay: Relay,
}

#[derive(Clone, Copy, Deserialize, Hash, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Protocol {
	Udp,
	Tcp,
	Socks5,
}

#[derive(Deserialize, Hash)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Server {
	pub listen: SocketAddr,
	target: SocketAddr,
	protocol: Protocol,
	private_key_content: PrivateKey,
	public_key: String,
}

fn valid_ip(ip: IpAddr) -> bool {
	let ip = ip.to_canonical();
	!ip.is_unspecified() && !ip.is_multicast() && ip != Ipv4Addr::BROADCAST
}

fn transport(client: bool) -> Arc<TransportConfig> {
	let mut config = TransportConfig::default();
	let mut bbr = quinn::congestion::BbrConfig::default();
	bbr.initial_window(12_000);
	// TURN добавляет к пакету собственный заголовок. Не увеличиваем MTU
	// по результатам пробы только одного участка пути.
	config
		.mtu_discovery_config(None)
		.initial_mtu(1200)
		.max_idle_timeout(Some(Duration::from_secs(20).try_into().unwrap()))
		.max_concurrent_uni_streams(u32::from(client).into())
		.max_concurrent_bidi_streams(if client { 0u32 } else { 128u32 }.into())
		.stream_receive_window((1024u32 * 1024).into())
		.receive_window((4u32 * 1024 * 1024).into())
		.send_window(512 * 1024)
		.congestion_controller_factory(Arc::new(bbr))
		.datagram_receive_buffer_size(Some(256 * 1024))
		.datagram_send_buffer_size(256 * 1024);
	if client {
		config.keep_alive_interval(Some(Duration::from_secs(7)));
	}
	Arc::new(config)
}

impl Relay {
	pub(crate) fn validate(&self) -> Result<()> {
		ensure!(
			valid_ip(self.peer.ip())
				&& self.peer.port() != 0
				&& self.peer.ip().to_canonical() == self.peer.ip(),
			"invalid TURN peer"
		);
		match (self.provider, self.meeting_link.as_deref()) {
			(Some(provider), Some(link)) => {
				ensure!(
					self.address.is_none()
						&& self.auth.is_none()
						&& self.ip.is_none()
						&& self.ca_file.is_none()
						&& self.transport.is_none(),
					"meeting and static TURN settings are mutually exclusive"
				);
				ensure!(
					meeting::Provider::from_link(link)? == provider,
					"meeting link does not match provider"
				);
			}
			(None, None) => {
				let (name, port) = self.destination()?;
				let server = ServerName::try_from(name.as_str()).context("invalid TURN address")?;
				ensure!(
					self.ip.is_none() || matches!(server, ServerName::DnsName(_)),
					"turnRelay.ip requires a DNS name in address"
				);
				if let Some(ip) = self.ip.or_else(|| name.parse().ok()) {
					ensure!(
						valid_ip(ip) && SocketAddr::new(ip.to_canonical(), port) != self.peer,
						"invalid TURN address or peer"
					);
				}
				if let Some(ca) = &self.ca_file {
					ensure!(
						self.transport == Some(Transport::Tls),
						"TURN caFile requires TLS"
					);
					net::client_tls(Some(ca))?;
				}
				ensure!(
					self.auth.as_ref().is_some_and(meeting::valid_login),
					"invalid TURN credentials"
				);
			}
			_ => anyhow::bail!("turnRelay requires provider and meetingLink together"),
		}
		self.private_key_content.client(&self.public_key)?;
		Ok(())
	}

	pub(crate) fn available(&self) -> Result<()> {
		if let Some(provider) = self.provider
			&& !provider.available()
		{
			return Err(
				anyhow::Error::new(meeting::Error::Unavailable).context(format!(
					"{} adapter is not installed in this build",
					provider.label()
				)),
			);
		}
		Ok(())
	}

	pub(crate) fn destination(&self) -> Result<(String, u16)> {
		authority(
			self.address
				.as_deref()
				.context("missing static TURN address")?,
		)
	}

	async fn resolve(&self, pinned: Option<SocketAddr>) -> Result<SocketAddr> {
		let (name, port) = self.destination()?;
		let addr = match pinned.or_else(|| self.ip.map(|ip| SocketAddr::new(ip, port))) {
			Some(addr) => addr,
			None => lookup_host((name.as_str(), port))
				.await?
				.next()
				.context("missing TURN address")?,
		};
		ensure!(
			SocketAddr::new(addr.ip().to_canonical(), addr.port()) != self.peer
				&& valid_ip(addr.ip()),
			"invalid TURN address or peer"
		);
		Ok(addr)
	}

	async fn grant(&self) -> Result<Option<Arc<meeting::Session>>> {
		let Some(provider) = self.provider else {
			return Ok(None);
		};
		self.available()?;
		let invitation = self
			.meeting_link
			.as_deref()
			.context("missing meeting link")?;
		self.access
			.get_or_init(Default::default)
			.get(provider, invitation, self.peer)
			.await
			.map(Some)
	}

	pub(crate) async fn pin_meeting(&self) -> Result<SocketAddr> {
		let grant = self.grant().await?.context("meeting session required")?;
		ensure!(
			self.tun_endpoint
				.set((grant.address, grant.transport, grant.name.clone()))
				.is_ok(),
			"meeting route already pinned"
		);
		Ok(grant.address)
	}

	pub(crate) fn tun_transport(&self) -> Result<Transport> {
		if self.provider.is_none() {
			return Ok(self.transport.unwrap_or_default());
		}
		self.tun_endpoint
			.get()
			.map(|(_, transport, _)| *transport)
			.context("meeting route not pinned")
	}

	async fn connect(&self, pinned: Option<SocketAddr>, protocol: Protocol) -> Result<Connection> {
		self.open(pinned, protocol, None).await
	}

	async fn open(
		&self,
		pinned: Option<SocketAddr>,
		protocol: Protocol,
		listener: Option<SocketAddr>,
	) -> Result<Connection> {
		let grant = self.grant().await?;
		if let Some(session) = grant {
			let access = self.access.get().context("missing meeting session")?;
			tokio::select! {
				biased;
				_ = access.ended.cancelled() => Err(meeting::Error::Ended.into()),
				_ = tokio::time::sleep_until(session.expires) => Err(meeting::Error::Expired.into()),
				result = self.establish(pinned,protocol,listener,Some(&session)) => result,
			}
		} else {
			self.establish(pinned, protocol, listener, None).await
		}
	}

	async fn establish(
		&self,
		pinned: Option<SocketAddr>,
		protocol: Protocol,
		listener: Option<SocketAddr>,
		grant: Option<&meeting::Session>,
	) -> Result<Connection> {
		let expires = grant.map(|g| g.expires);
		let (addr, transport, name, auth) = if let Some(session) = grant {
			ensure!(
				pinned.is_none_or(|pin| pin == session.address)
					&& self
						.tun_endpoint
						.get()
						.is_none_or(|(addr, transport, name)| {
							*addr == session.address
								&& *transport == session.transport
								&& *name == session.name
						}),
				"TURN endpoint changed, reconnect VPN"
			);
			(
				session.address,
				session.transport,
				session.name.clone(),
				&session.login,
			)
		} else {
			(
				timeout(HANDSHAKE, self.resolve(pinned))
					.await
					.context("TURN resolution timed out")??,
				self.transport.unwrap_or_default(),
				self.destination()?.0,
				self.auth.as_ref().context("missing TURN credentials")?,
			)
		};
		if let Some(listen) = listener {
			Local::check_loop(listen, addr, transport)?;
		}
		let socket = timeout(
			HANDSHAKE,
			allocation::allocate(
				addr,
				self.peer,
				auth,
				expires,
				transport,
				&name,
				self.ca_file.as_deref(),
			),
		)
		.await
		.context("TURN allocation timed out")?
		.context("TURN allocation")?;
		let endpoint = Endpoint::new_with_abstract_socket(
			Default::default(),
			None,
			socket,
			Arc::new(quinn::TokioRuntime),
		)?;
		let config = self.private_key_content.client(&self.public_key)?;
		timeout(HANDSHAKE, async {
			let conn = endpoint
				.connect_with(config, self.peer, "retriever.invalid")?
				.await?;
			// Ждём подтверждения проверки ключа клиента на приёмнике.
			let hello = conn.accept_uni().await?.read_to_end(1).await?;
			ensure!(
				match protocol {
					Protocol::Udp => hello == b"U",
					Protocol::Tcp => hello == b"T" || hello == b"S",
					Protocol::Socks5 => hello == b"S",
				},
				"unexpected TURN receiver protocol"
			);
			if let Some(deadline) = expires {
				let ended = self.access.get().context("missing meeting session")?.ended.clone();
				ensure!(!ended.is_cancelled(),meeting::Error::Ended);
				// Перед удалением allocation даём QUIC передать CONNECTION_CLOSE.
				// Иначе SSH-сервер удерживает обратный порт до таймаута.
				let grace = Duration::from_millis(250).min(deadline.saturating_duration_since(tokio::time::Instant::now())/10);
				tokio::spawn(async move {
					tokio::select! {
						_ = endpoint.wait_idle() => (),
						_ = ended.cancelled() => endpoint.close(1u32.into(),b"meeting ended"),
						_ = tokio::time::sleep_until(deadline-grace) => endpoint.close(0u32.into(),b"credential expiry"),
					}
				});
			}
			Ok(conn)
		})
		.await
		.context("TURN receiver handshake timed out")?
		.context("TURN receiver")
	}
}

impl Local {
	pub(crate) fn validate(&self) -> Result<()> {
		ensure!(
			self.listen.ip().is_loopback(),
			"turnUdp requires a loopback address"
		);
		self.turn_relay.validate()?;
		if self.turn_relay.provider.is_none() {
			let (name, port) = self.turn_relay.destination()?;
			if let Some(ip) = self.turn_relay.ip.or_else(|| name.parse().ok()) {
				Self::check_loop(
					self.listen,
					SocketAddr::new(ip, port),
					self.turn_relay.transport.unwrap_or_default(),
				)?;
			}
		}
		Ok(())
	}

	fn check_loop(listen: SocketAddr, addr: SocketAddr, transport: Transport) -> Result<()> {
		ensure!(
			transport != Transport::Udp
				|| addr.port() != listen.port()
				|| addr.ip().to_canonical() != listen.ip().to_canonical(),
			"turnUdp cannot relay to itself"
		);
		Ok(())
	}

	async fn open(&self) -> Result<Connection> {
		self.turn_relay
			.open(None, Protocol::Udp, Some(self.listen))
			.await
	}

	pub(crate) async fn check(&self) -> Result<()> {
		self.open().await?.close(0u32.into(), b"doctor");
		Ok(())
	}

	pub(crate) async fn run(self, shutdown: Shutdown) -> Result<()> {
		udp::listen(self, shutdown).await
	}
}

// При замене профиля порт должен освободиться до открытия нового входа.
// Драйверы Quinn запускаются отдельно от задачи, принимающей соединения.
struct ReceiverRuntime(Shutdown);

impl std::fmt::Debug for ReceiverRuntime {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str("ReceiverRuntime")
	}
}

impl quinn::Runtime for ReceiverRuntime {
	fn new_timer(&self, at: std::time::Instant) -> std::pin::Pin<Box<dyn quinn::AsyncTimer>> {
		quinn::TokioRuntime.new_timer(at)
	}

	fn wrap_udp_socket(
		&self,
		socket: std::net::UdpSocket,
	) -> std::io::Result<Arc<dyn quinn::AsyncUdpSocket>> {
		quinn::TokioRuntime.wrap_udp_socket(socket)
	}

	fn spawn(&self, job: std::pin::Pin<Box<dyn Future<Output = ()> + Send>>) {
		self.0.spawn(job);
	}
}

impl Server {
	pub(crate) fn validate(&self) -> Result<()> {
		ensure!(
			self.target.port() != 0 && valid_ip(self.target.ip()) && self.listen != self.target,
			"invalid TURN target"
		);
		self.private_key_content.server(&self.public_key)?;
		Ok(())
	}

	pub(crate) async fn run(self, shutdown: Shutdown) -> Result<()> {
		let config = self.private_key_content.server(&self.public_key)?;
		let endpoint = Endpoint::new(
			Default::default(),
			Some(config),
			std::net::UdpSocket::bind(self.listen)
				.context(crate::runtime::Bind("TURN UDP", self.listen))?,
			Arc::new(ReceiverRuntime(shutdown.clone())),
		)?;
		shutdown.ready().await;
		let mut sessions = JoinSet::new();
		loop {
			tokio::select! {
				_ = shutdown.stop.cancelled() => break,
				Some(result) = sessions.join_next() => result?,
				request = endpoint.accept() => {
					let request = request.context("TURN receiver closed")?;
					if sessions.len() >= 128 {
						request.refuse();
					} else if !request.remote_address_validated() && request.may_retry() {
						let _ = request.retry();
					} else {
						let stop = shutdown.stop.clone();
						sessions.spawn(shutdown.active.track_future(async move {
							let conn = tokio::select! {
								_ = stop.cancelled() => return,
								result = timeout(HANDSHAKE, request) => match result {
									Ok(Ok(conn)) => conn,
									_ => return,
								},
							};
							let result = match self.protocol {
								Protocol::Udp => tokio::select! {
									_ = stop.cancelled() => return,
									result = udp::serve(conn, self.target) => result,
								},
								mode => tcp::serve(conn,self.target,mode, stop).await,
							};
							if let Err(error) = result {
								tracing::debug!("TURN receiver session ended: {error:#}");
							}
						}));
					}
				}
			}
		}
		while let Some(session) = sessions.join_next().await {
			session?;
		}
		endpoint.close(0u32.into(), b"stopping");
		Ok(())
	}
}

#[cfg(test)]
pub(crate) mod tests;
