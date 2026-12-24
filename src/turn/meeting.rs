//! Доступ к TURN, разрешённый приложению для конкретного приёмника.
//! Адаптер задаётся приложением при запуске. Профиль не может подменить его URL или код.
use super::HANDSHAKE;
pub use super::Transport;
use crate::config::Login;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
	fmt,
	net::SocketAddr,
	sync::{
		Arc, OnceLock,
		atomic::{AtomicU64, Ordering::Relaxed},
	},
	time::Duration,
};
use tokio::{sync::Mutex, time::Instant};
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_util::sync::CancellationToken;
use url::Url;
use zeroize::Zeroize;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Hash, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
	Vk,
	Telemost,
}

type Adapter = Arc<dyn Client>;
static VK: OnceLock<Adapter> = OnceLock::new();
static TELEMOST: OnceLock<Adapter> = OnceLock::new();

impl Provider {
	fn slot(self) -> &'static OnceLock<Adapter> {
		match self {
			Self::Vk => &VK,
			Self::Telemost => &TELEMOST,
		}
	}

	/// Регистрирует обработчик только своей площадки. Заменить его на лету нельзя.
	pub fn install(self, client: Adapter) -> Result<()> {
		self.slot()
			.set(client)
			.map_err(|_| anyhow::anyhow!("meeting provider already registered"))
	}

	pub fn available(self) -> bool {
		self.slot().get().is_some()
	}

	pub(crate) fn label(self) -> &'static str {
		match self {
			Self::Vk => "VK",
			Self::Telemost => "Yandex Telemost",
		}
	}

	pub(crate) fn from_link(link: &str) -> Result<Self> {
		let invalid = "invalid meeting link";
		ensure!(link.len() <= 2048 && link.starts_with("https://"), invalid);
		let url = Url::parse(link).ok().context(invalid)?;
		let (platform, prefix) = match url.host_str() {
			Some("vk.com" | "vk.ru") => (Self::Vk, "/call/join/"),
			Some("telemost.yandex.ru" | "telemost.yandex.com") => (Self::Telemost, "/j/"),
			_ => anyhow::bail!("unsupported meeting link"),
		};
		let id = url.path().strip_prefix(prefix).context(invalid)?;
		ensure!(
			url.as_str() == link
				&& url.port().is_none()
				&& url.username().is_empty()
				&& url.password().is_none()
				&& url.query().is_none()
				&& url.fragment().is_none()
				&& !id.is_empty()
				&& id
					.bytes()
					.all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')),
			invalid
		);
		Ok(platform)
	}
}

// Ошибки, которые могут содержать приглашения, тела ответов или токены, не покидают адаптер.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
	Unavailable,
	TemporarilyUnavailable,
	ConfirmationRequired,
	Denied,
	Ended,
	Expired,
	InvalidSession,
}

impl fmt::Display for Error {
	fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
		out.write_str(match self {
			Self::Unavailable => "meeting provider unavailable",
			Self::TemporarilyUnavailable => "meeting service temporarily unavailable",
			Self::ConfirmationRequired => "meeting requires user confirmation",
			Self::Denied => "meeting does not permit this destination",
			Self::Ended => "meeting ended",
			Self::Expired => "meeting invitation or access expired",
			Self::InvalidSession => "invalid meeting session",
		})
	}
}
impl std::error::Error for Error {}

/// Только для доверенного кода, встроенного в приложение. Не передавайте
/// приглашение другим площадкам или сторонним сервисам выдачи реквизитов.
#[async_trait::async_trait]
pub trait Client: Send + Sync {
	/// Отмените `ended`, когда встреча завершится. Для нового подключения
	/// после этого нужен новый запуск профиля.
	async fn join(
		&self,
		invitation: &str,
		peer: SocketAddr,
		ended: CancellationToken,
	) -> Result<Session, Error>;
}

/// Разрешённый первый узел и временный доступ к нему. Не сериализуются в профиль.
pub struct Session {
	pub(super) address: SocketAddr,
	pub(super) transport: Transport,
	pub(super) name: String,
	pub(super) login: Login,
	refresh: Instant,
	pub(super) expires: Instant,
}

impl Drop for Session {
	fn drop(&mut self) {
		self.login.username.zeroize();
		self.login.password.zeroize();
	}
}

pub(super) fn valid_login(login: &Login) -> bool {
	[&login.username, &login.password]
		.iter()
		.all(|s| !s.trim().is_empty() && s.len() <= 512 && !s.chars().any(char::is_control))
}

impl Session {
	pub fn new(
		address: SocketAddr,
		transport: Transport,
		tls_name: Option<&str>,
		username: String,
		password: String,
		lifetime: Duration,
	) -> Result<Self, Error> {
		if !super::valid_ip(address.ip())
			|| address.port() == 0
			|| address.ip().to_canonical() != address.ip()
			|| !(Duration::from_secs(1)..=Duration::from_secs(86400)).contains(&lifetime)
		{
			return Err(Error::InvalidSession);
		}
		let name = match (transport, tls_name) {
			(Transport::Tls, Some(name)) if ServerName::try_from(name).is_ok() => name.to_owned(),
			(Transport::Tls, None) | (Transport::Udp | Transport::Tcp, None) => {
				address.ip().to_string()
			}
			_ => return Err(Error::InvalidSession),
		};
		let expires = Instant::now() + lifetime;
		let session = Self {
			address,
			transport,
			name,
			login: Login { username, password },
			refresh: expires - lifetime / 10,
			expires,
		};
		if !valid_login(&session.login) {
			return Err(Error::InvalidSession);
		}
		Ok(session)
	}
}

#[derive(Default)]
pub(super) struct Access {
	state: Mutex<State>,
	generation: AtomicU64,
	pub(super) ended: CancellationToken,
}

#[derive(Default)]
enum State {
	#[default]
	Empty,
	Ready(u64, Arc<Session>),
	Blocked(Error),
	RetryAt(u64, Instant),
}

impl Access {
	pub(super) fn recover(&self) {
		self.generation.fetch_add(1, Relaxed);
		if let Ok(mut state) = self.state.try_lock()
			&& !matches!(
				*state,
				State::Blocked(Error::Denied | Error::Expired | Error::Ended)
			) {
			*state = State::Empty;
		}
	}

	pub(super) async fn get(
		&self,
		provider: Provider,
		invitation: &str,
		peer: SocketAddr,
	) -> Result<Arc<Session>> {
		let client = provider.slot().get().context(Error::Unavailable)?;
		self.request(client.as_ref(), invitation, peer).await
	}

	async fn request(
		&self,
		client: &dyn Client,
		invitation: &str,
		peer: SocketAddr,
	) -> Result<Arc<Session>> {
		let mut state = self.state.lock().await;
		let generation = self.generation.load(Relaxed);
		let now = Instant::now();
		match &*state {
			State::Blocked(reason) => return Err((*reason).into()),
			_ if self.ended.is_cancelled() => {
				*state = State::Blocked(Error::Ended);
				return Err(Error::Ended.into());
			}
			State::Ready(id, session) if *id == generation && now < session.refresh => {
				return Ok(session.clone());
			}
			State::RetryAt(id, deadline) if *id == generation && now < *deadline => {
				return Err(Error::TemporarilyUnavailable.into());
			}
			_ => *state = State::Empty,
		}
		// Только один запрос на профиль, в том числе при одновременном запуске SSH и UDP.
		let result = tokio::select! {
			biased;
			_ = self.ended.cancelled() => Err(Error::Ended),
			_ = tokio::time::sleep(HANDSHAKE) => Err(Error::TemporarilyUnavailable),
			result = client.join(invitation, peer, self.ended.clone()) => result,
		};
		ensure!(
			generation == self.generation.load(Relaxed),
			"network changed during meeting setup"
		);
		let result = result.and_then(|session| {
			if self.ended.is_cancelled() {
				return Err(Error::Ended);
			}
			if session.address == peer {
				return Err(Error::InvalidSession);
			}
			if session.refresh <= Instant::now() {
				return Err(Error::Expired);
			}
			Ok(session)
		});
		match result {
			Ok(session) => {
				let session = Arc::new(session);
				*state = State::Ready(generation, session.clone());
				Ok(session)
			}
			Err(error) => {
				*state = if error == Error::TemporarilyUnavailable {
					State::RetryAt(generation, Instant::now() + Duration::from_secs(5))
				} else {
					if matches!(error, Error::Denied | Error::Ended | Error::Expired) {
						self.ended.cancel();
					}
					State::Blocked(error)
				};
				Err(error.into())
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn meeting_links_are_validated_without_revealing_the_invitation() -> Result<()> {
		assert_eq!(
			Provider::from_link("https://vk.ru/call/join/abc-_123")?,
			Provider::Vk
		);
		assert_eq!(
			Provider::from_link("https://vk.com/call/join/abc123")?,
			Provider::Vk
		);
		for domain in ["telemost.yandex.ru", "telemost.yandex.com"] {
			assert_eq!(
				Provider::from_link(&format!("https://{domain}/j/12345678901234"))?,
				Provider::Telemost
			);
		}
		for link in [
			"http://vk.com/call/join/private-id",
			"https://vk.com.test/call/join/private-id",
			"https://someone@vk.com/call/join/private-id",
			"https://vk.com/call/join/",
			"https://vk.com/call/join/private-id?key=secret",
			"https://vk.com/call/join/private-id/other",
			"https://vk.com:1234/call/join/private-id",
			"https://telemost.yandex.ru.exception.invalid/j/private-id",
			"https://telemost.yandex.ru/other/private-id",
			"https://telemost.yandex.ru/j/private-id/extra",
			"https://telemost.yandex.ru/j/private-id#invite",
		] {
			let err = Provider::from_link(link).unwrap_err().to_string();
			assert!(!err.contains("private-id") && !err.contains("secret"));
		}
		Ok(())
	}

	#[test]
	fn rejected_sessions_never_echo_logins_or_passwords() -> Result<()> {
		let addr = "192.0.2.1:3478".parse()?;
		for (address, transport, name, ttl) in [
			(addr, Transport::Udp, None, 0),
			(addr, Transport::Tcp, None, 86401),
			(addr, Transport::Tls, Some("user@invalid"), 600),
			(addr, Transport::Udp, Some("unused.invalid"), 600),
			("0.0.0.0:3478".parse()?, Transport::Tcp, None, 10),
			("[::1]:0".parse()?, Transport::Tls, None, 10),
		] {
			let err = Session::new(
				address,
				transport,
				name,
				"sensitive-user".into(),
				"hidden".into(),
				Duration::from_secs(ttl),
			)
			.err()
			.context("malformed session accepted")?;
			assert_eq!(err, Error::InvalidSession);
			assert_eq!(err.to_string(), "invalid meeting session");
		}
		Ok(())
	}

	struct Stub {
		calls: AtomicU64,
		error: Option<Error>,
	}

	#[async_trait::async_trait]
	impl Client for Stub {
		async fn join(
			&self,
			invitation: &str,
			peer: SocketAddr,
			_: CancellationToken,
		) -> Result<Session, Error> {
			let n = self.calls.fetch_add(1, Relaxed);
			if invitation == "timeout" {
				std::future::pending::<()>().await;
			}
			tokio::task::yield_now().await;
			if let Some(error) = self.error {
				return Err(error);
			}
			let addr = if invitation == "same" {
				peer
			} else {
				SocketAddr::from(([192, 0, 2, 2], 3478 + n as u16))
			};
			Session::new(
				addr,
				Transport::Udp,
				None,
				"name".into(),
				"hidden".into(),
				Duration::from_secs(10),
			)
		}
	}

	#[tokio::test(start_paused = true)]
	async fn shared_access_renews_on_demand_and_forgets_the_old_network() -> Result<()> {
		let peer = "192.0.2.1:56000".parse()?;
		let client = Stub {
			calls: AtomicU64::default(),
			error: None,
		};
		let access = Access::default();
		let request = || access.request(&client, "fixture", peer);
		let (first, another) = tokio::try_join!(request(), request())?;
		assert!(Arc::ptr_eq(&first, &another));
		tokio::time::advance(Duration::from_secs(8)).await;
		assert!(Arc::ptr_eq(&first, &request().await?));
		tokio::time::advance(Duration::from_secs(1)).await;
		let second = request().await?;
		assert_ne!(first.address, second.address);
		assert_eq!(client.calls.load(Relaxed), 2);
		access.recover();
		let mut pending = Box::pin(request());
		assert!(futures_util::poll!(&mut pending).is_pending());
		access.recover();
		assert!(pending.await.is_err());
		let after = request().await?;
		assert_ne!(after.address, second.address);
		assert_eq!(client.calls.load(Relaxed), 4);
		access.ended.cancel();
		assert!(request().await.is_err());
		access.recover();
		assert!(request().await.is_err());
		assert_eq!(client.calls.load(Relaxed), 4);
		let fresh = Access::default();
		assert!(fresh.request(&client, "same", peer).await.is_err());
		Ok(())
	}

	#[tokio::test(start_paused = true)]
	async fn a_stalled_meeting_login_times_out_once_for_all_waiters() -> Result<()> {
		let peer = "192.0.2.1:56000".parse()?;
		let client = Stub {
			calls: AtomicU64::default(),
			error: None,
		};
		let access = Access::default();
		let start = Instant::now();
		let request = || access.request(&client, "timeout", peer);
		let (first, second) = tokio::join!(request(), request());
		for result in [first, second] {
			let err = result.err().context("unexpected session")?;
			assert_eq!(
				err.downcast_ref::<Error>(),
				Some(&Error::TemporarilyUnavailable)
			);
		}
		assert_eq!(client.calls.load(Relaxed), 1);
		assert_eq!(start.elapsed(), HANDSHAKE);
		tokio::time::advance(Duration::from_secs(5)).await;
		access.request(&client, "fixture", peer).await?;
		assert_eq!(client.calls.load(Relaxed), 2);
		Ok(())
	}

	#[tokio::test(start_paused = true)]
	async fn meeting_failures_do_not_trigger_a_login_per_packet() -> Result<()> {
		let peer = "192.0.2.1:56000".parse()?;
		for error in [
			Error::Unavailable,
			Error::TemporarilyUnavailable,
			Error::Denied,
			Error::Expired,
			Error::ConfirmationRequired,
			Error::Ended,
		] {
			let client = Stub {
				calls: AtomicU64::default(),
				error: Some(error),
			};
			let access = Access::default();
			for _ in 0..5 {
				let failure = access
					.request(&client, "private-invite", peer)
					.await
					.err()
					.context("missing error")?;
				assert_eq!(failure.downcast_ref::<Error>(), Some(&error));
				assert!(!format!("{failure:#}").contains("private-invite"));
			}
			assert_eq!(client.calls.load(Relaxed), 1);
			tokio::time::advance(Duration::from_secs(30)).await;
			assert!(
				access
					.request(&client, "private-invite", peer)
					.await
					.is_err()
			);
			assert_eq!(
				client.calls.load(Relaxed),
				if error == Error::TemporarilyUnavailable {
					2
				} else {
					1
				}
			);
		}
		Ok(())
	}
}
