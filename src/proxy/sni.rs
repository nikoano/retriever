// Выбор обработчика до TLS. У каждого домена свои сертификат, маршрут и статистика.
use super::{Accept, App};
use crate::{
	BoxIo,
	net::{self, Network, Shutdown},
	smart_dns::{self, rules},
};
use anyhow::{Context, Result, ensure};
use hyper::{Request, header};
use std::{
	collections::HashMap,
	io::Cursor,
	net::{IpAddr, SocketAddr},
	sync::Arc,
	time::Duration,
};
use tokio::{
	io::{AsyncReadExt, join},
	net::{TcpListener, TcpStream},
	sync::{OwnedSemaphorePermit, Semaphore},
	time::timeout,
};
use tokio_rustls::rustls::server::Acceptor;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

struct Target {
	app: Arc<App>,
	accept: Accept,
	net: Arc<Network>,
}

#[derive(Default)]
pub(crate) struct Port {
	targets: HashMap<String, Arc<Target>>,
	pub dns: Option<smart_dns::SniEndpoint>,
}

impl Port {
	pub fn add(&mut self, names: &[String], accept: Accept, app: App, net: Arc<Network>) {
		let target = Arc::new(Target {
			app: Arc::new(app),
			accept,
			net,
		});
		for name in names {
			self.targets.insert(name.clone(), target.clone());
		}
	}

	pub async fn listen(self, addr: SocketAddr, shutdown: Shutdown) -> Result<()> {
		let socket = TcpListener::bind(addr)
			.await
			.context(crate::runtime::Bind("SNI", addr))?;
		for target in self.targets.values() {
			if let App::TelegramWeb(web) = target.app.as_ref() {
				web.register(&target.net);
			}
		}
		let permits = Arc::new(Semaphore::new(if self.dns.is_some() { 1024 } else { 4096 }));
		let port = Arc::new(self);
		tracing::info!("SNI listening on {addr}");
		shutdown.ready().await;
		loop {
			let (stream, peer, permit) = tokio::select! {
				biased;
				_ = shutdown.stop.cancelled()=>return Ok(()),
				result=async{
					let permit=permits.clone().acquire_owned().await?;
					let (stream,peer)=net::accept_tcp(&socket).await?;
					Ok::<_,anyhow::Error>((stream,peer.ip().to_canonical(),permit))
				}=>result?,
			};
			let port = port.clone();
			shutdown.spawn(async move {
				if port.dispatch(stream, peer, permit).await.is_err() {
					tracing::debug!("SNI connection closed");
				}
			});
		}
	}

	async fn dispatch(
		&self,
		mut stream: TcpStream,
		peer: IpAddr,
		permit: OwnedSemaphorePermit,
	) -> Result<()> {
		let local = stream.local_addr()?.ip().to_canonical();
		let (host, prefix) = timeout(HANDSHAKE_TIMEOUT, peek_sni(&mut stream)).await??;
		if let Some(target) = self.targets.get(&host) {
			if matches!(target.app.as_ref(), App::TelegramWeb(_))
				&& let Err(error) = stream.set_nodelay(true)
			{
				tracing::debug!("Telegram WEB TCP_NODELAY failed: {error}");
			}
			return target
				.serve(replay(stream, prefix), peer, host, permit)
				.await;
		}
		let dns = self.dns.as_ref().context("unknown SNI")?;
		dns.serve(&host, replay(stream, prefix), peer, local).await
	}
}

impl Target {
	async fn serve(
		&self,
		io: BoxIo,
		peer: IpAddr,
		host: String,
		permit: OwnedSemaphorePermit,
	) -> Result<()> {
		let service = self.app.http_service();
		let metrics = &self.net.metrics;
		let connection = metrics.enabled.then(|| metrics.connection(service));
		let result = async {
			let Some(io) = timeout(HANDSHAKE_TIMEOUT, self.accept.clone().accept(io)).await??
			else {
				return Ok(());
			};
			let stream: BoxIo = match connection {
				Some(connection) => Box::new(connection.measure(io)),
				None => io,
			};
			super::serve(
				stream,
				self.app.clone(),
				self.net.clone(),
				Arc::new(permit),
				None,
				peer,
				Some(host.into()),
			)
			.await
		}
		.await;
		if result.is_err() && metrics.enabled {
			metrics.fail(service);
		}
		result
	}
}

// Запросы к разным сайтам могут прийти в одном HTTP/2-соединении при общем сертификате.
pub(crate) fn matches_authority<B>(req: &Request<B>, domain: &str) -> bool {
	let matches = |host: &str| host.trim_end_matches('.').eq_ignore_ascii_case(domain);
	let mut headers = req.headers().get_all(header::HOST).iter();
	let host = headers.next();
	let authority = req.uri().authority();
	(host.is_some() || authority.is_some())
		&& headers.next().is_none()
		&& authority.is_none_or(|a| matches(a.host()))
		&& host.is_none_or(|v| {
			v.to_str()
				.ok()
				.and_then(|s| s.parse::<axum::http::uri::Authority>().ok())
				.is_some_and(|a| matches(a.host()))
		})
}

// Rustls разбирает ClientHello, включая фрагментированные записи. Сайту отправляем
// все прочитанные байты, в том числе данные, полученные вместе с ClientHello.
fn replay(socket: TcpStream, prefix: Vec<u8>) -> BoxIo {
	let (rx, tx) = socket.into_split();
	Box::new(join(Cursor::new(prefix).chain(rx), tx))
}

async fn peek_sni(socket: &mut TcpStream) -> Result<(String, Vec<u8>)> {
	let mut parser = Acceptor::default();
	let mut prefix = Vec::new();
	let mut buf = [0; 4096];
	loop {
		let n = socket.read(&mut buf).await?;
		ensure!(
			n > 0 && prefix.len() + n <= 65536,
			"missing or oversized TLS ClientHello"
		);
		prefix.extend_from_slice(&buf[..n]);
		let mut input = &buf[..n];
		while !input.is_empty() {
			ensure!(parser.read_tls(&mut input)? > 0, "invalid TLS record");
			if let Some(hello) = parser.accept().map_err(|(err, _)| err)? {
				let host = hello
					.client_hello()
					.server_name()
					.and_then(rules::normalize)
					.context("invalid or absent SNI")?;
				return Ok((host, prefix));
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use tokio::io::AsyncWriteExt;
	use tokio_rustls::rustls::{ClientConfig, ClientConnection, RootCertStore};

	#[tokio::test]
	async fn fragmented_client_hello_replays_the_complete_stream() -> Result<()> {
		let mut config = ClientConfig::builder_with_provider(crate::provider())
			.with_safe_default_protocol_versions()?
			.with_root_certificates(RootCertStore::empty())
			.with_no_client_auth();
		config.max_fragment_size = Some(96);
		let mut client = ClientConnection::new(Arc::new(config), "www.example.org".try_into()?)?;
		let mut bytes = Vec::new();
		while client.wants_write() {
			client.write_tls(&mut bytes)?;
		}
		ensure!(
			usize::from(u16::from_be_bytes([bytes[3], bytes[4]])) + 5 < bytes.len(),
			"ClientHello not fragmented"
		);
		bytes.extend_from_slice(b"trailing data");
		let listener = TcpListener::bind("127.0.0.1:0").await?;
		let mut sender = TcpStream::connect(listener.local_addr()?).await?;
		let (mut socket, _) = listener.accept().await?;
		let send = async {
			for chunk in bytes.chunks(31) {
				sender.write_all(chunk).await?;
				tokio::task::yield_now().await;
			}
			sender.shutdown().await
		};
		let receive = async {
			let (name, prefix) = peek_sni(&mut socket).await?;
			let mut socket = replay(socket, prefix);
			assert_eq!(name, "www.example.org");
			let mut replay = Vec::new();
			socket.read_to_end(&mut replay).await?;
			assert_eq!(replay, bytes);
			Ok::<_, anyhow::Error>(())
		};
		let (a, b) = timeout(Duration::from_secs(3), async {
			tokio::join!(send, receive)
		})
		.await?;
		a?;
		b
	}
}
