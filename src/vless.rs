mod reality;

use crate::{
	BoxIo,
	config::{Prepared, Tls, authority},
	net::{self, CONNECT_TIMEOUT, Network},
};
use anyhow::{Context, Result, bail, ensure};
use beam_core::{
	client::VlessClientStream,
	tls::TlsStream,
	vision::VisionStream,
	vless::{VISION_ADDONS, VISION_ADDONS_LEN},
};
use rand::{SeedableRng, rngs::SmallRng};
use serde::Deserialize;
use std::{
	io::{self, ErrorKind},
	net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
	path::PathBuf,
	pin::Pin,
	sync::Arc,
	task::{Context as TaskContext, Poll, ready},
};
use subtle::ConstantTimeEq;
use tokio::{
	io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf, copy_bidirectional},
	net::TcpStream,
	time::timeout,
};
use tokio_rustls::rustls::ClientConnection;
use tokio_rustls::{TlsConnector, rustls::pki_types::ServerName};
use zeroize::Zeroizing;

#[derive(Clone, Deserialize)]
#[serde(try_from = "String")]
struct UserId(Zeroizing<[u8; 16]>);

impl std::hash::Hash for UserId {
	fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
		self.0.hash(state)
	}
}

impl TryFrom<String> for UserId {
	type Error = &'static str;
	fn try_from(value: String) -> Result<Self, Self::Error> {
		const INVALID: &str = "VLESS requires a UUID in 8-4-4-4-12 format";
		let value = Zeroizing::new(value);
		if value.len() != 36 {
			return Err(INVALID);
		}
		let id = uuid::Uuid::try_parse_ascii(value.as_bytes()).map_err(|_| INVALID)?;
		Ok(Self(Zeroizing::new(id.into_bytes())))
	}
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq, Hash)]
enum Flow {
	#[serde(rename = "xtls-rprx-vision")]
	Vision,
}

#[derive(Clone, Deserialize, Hash)]
#[serde(deny_unknown_fields)]
pub struct Server {
	pub listen: SocketAddr,
	#[serde(default)]
	pub tls: Tls,
	uuid: UserId,
	flow: Option<Flow>,
	reality: Option<Box<reality::Inbound>>,
}

impl Server {
	pub fn validate(&self) -> Result<()> {
		if let Some(reality) = &self.reality {
			ensure!(
				matches!(self.tls, Tls::Off),
				"VLESS requires either TLS or REALITY"
			);
			return reality.validate(self.listen);
		}
		ensure!(
			!matches!(self.tls, Tls::Off),
			"VLESS requires TLS or REALITY"
		);
		crate::proxy::tls_check(&self.tls)?;
		Ok(())
	}

	pub fn advanced(&self) -> bool {
		self.flow.is_some() || self.reality.is_some()
	}

	pub fn label(&self) -> &'static str {
		match (self.reality.is_some(), self.flow.is_some()) {
			(true, true) => "VLESS + REALITY + Vision",
			(true, false) => "VLESS + REALITY",
			(false, true) => "VLESS + TLS + Vision",
			(false, false) => "VLESS + TLS",
		}
	}
}

#[derive(Clone, Deserialize, Hash)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Client {
	pub address: String,
	#[serde(default, deserialize_with = "crate::config::supplied")]
	pub(crate) https_relay: Option<Box<crate::config::HttpsRelay>>,
	#[serde(
		rename = "turnRelay",
		default,
		deserialize_with = "crate::config::supplied"
	)]
	pub(crate) turn_relay: Option<Box<crate::turn::Relay>>,
	uuid: UserId,
	server_name: Option<String>,
	pub(crate) ca_file: Option<PathBuf>,
	flow: Option<Flow>,
	reality: Option<Box<reality::Outbound>>,
	#[serde(skip)]
	connector: Prepared<TlsConnector>,
}

impl Client {
	pub(crate) fn transport(&self) -> &'static str {
		match (self.reality.is_some(), self.flow.is_some()) {
			(false, false) => "vless-tls",
			(false, true) => "vless-tls-vision",
			(true, false) => "vless-reality",
			(true, true) => "vless-reality-vision",
		}
	}
	pub fn validate(&self) -> Result<()> {
		let (host, _) = authority(&self.address)?;
		ensure!(
			self.https_relay.is_none() || (self.flow.is_none() && self.reality.is_none()),
			"httpsRelay does not support Vision or REALITY"
		);
		ensure!(
			self.turn_relay.is_none() || (self.flow.is_none() && self.reality.is_none()),
			"turnRelay does not support Vision or REALITY"
		);
		if let Some(reality) = &self.reality {
			ensure!(self.ca_file.is_none(), "REALITY does not use caFile");
			return reality.validate(
				self.server_name
					.as_deref()
					.context("missing REALITY serverName")?,
			);
		}
		ServerName::try_from(self.server_name.as_deref().unwrap_or(&host))?;
		let _ = self
			.connector
			.set(net::client_tls(self.ca_file.as_deref())?);
		Ok(())
	}
}

fn vision<S: beam_core::tls::RawTlsHandoff>(io: S, id: &UserId) -> Result<VisionStream<S>> {
	let mut seed = [0u8; 32];
	aws_lc_rs::rand::fill(&mut seed).map_err(|_| anyhow::anyhow!("could not seed Vision"))?;
	Ok(VisionStream::new(
		io,
		*id.0,
		Vec::new(),
		SmallRng::from_seed(seed),
	))
}

fn request(uuid: &UserId, host: &str, port: u16, flow: Option<Flow>) -> Result<Zeroizing<Vec<u8>>> {
	ensure!(port != 0, "invalid VLESS port");
	let mut buf = Zeroizing::new(Vec::with_capacity(278 + VISION_ADDONS.len()));
	buf.push(0);
	buf.extend_from_slice(&*uuid.0);
	if flow.is_some() {
		buf.push(VISION_ADDONS_LEN);
		buf.extend_from_slice(VISION_ADDONS);
	} else {
		buf.push(0);
	}
	buf.push(1);
	buf.extend_from_slice(&port.to_be_bytes());
	match host.parse::<IpAddr>() {
		Ok(IpAddr::V4(ip)) => {
			buf.push(1);
			buf.extend_from_slice(&ip.octets());
		}
		Ok(IpAddr::V6(ip)) => {
			buf.push(3);
			buf.extend_from_slice(&ip.octets());
		}
		Err(_) => {
			ServerName::try_from(host)?;
			buf.extend_from_slice(&[2, u8::try_from(host.len())?]);
			buf.extend_from_slice(host.as_bytes());
		}
	}
	Ok(buf)
}

async fn destination(
	io: &mut (impl AsyncRead + Unpin),
	uuid: &UserId,
	flow: Option<Flow>,
) -> Result<(String, u16)> {
	ensure!(io.read_u8().await? == 0, "unsupported VLESS version");
	let mut id = Zeroizing::new([0; 16]);
	io.read_exact(&mut *id).await?;
	ensure!(
		bool::from(uuid.0.ct_eq(&*id)),
		"VLESS authentication failed"
	);
	let addons = io.read_u8().await?;
	if flow.is_some() {
		ensure!(addons == VISION_ADDONS_LEN, "VLESS Vision required");
		let mut buf = [0; VISION_ADDONS_LEN as usize];
		io.read_exact(&mut buf).await?;
		ensure!(buf == VISION_ADDONS, "unexpected VLESS flow");
	} else {
		ensure!(addons == 0, "unsupported VLESS addons");
	}
	ensure!(io.read_u8().await? == 1, "unsupported VLESS command");
	let port = io.read_u16().await?;
	ensure!(port != 0, "invalid VLESS port");
	let host = match io.read_u8().await? {
		1 => Ipv4Addr::from(io.read_u32().await?).to_string(),
		2 => {
			let mut bytes = vec![0; io.read_u8().await? as usize];
			io.read_exact(&mut bytes).await?;
			let name = String::from_utf8(bytes)?;
			ServerName::try_from(name.as_str())?;
			name
		}
		3 => Ipv6Addr::from(io.read_u128().await?).to_string(),
		_ => bail!("invalid VLESS address type"),
	};
	Ok((host, port))
}

pub async fn serve(mut io: BoxIo, cfg: &Server, net: Arc<Network>) -> Result<()> {
	let (host, port) = timeout(CONNECT_TIMEOUT, destination(&mut io, &cfg.uuid, None)).await??;
	let mut target = net.connect(&host, port).await?;
	io.write_all(&[0, 0]).await?;
	io.flush().await?;
	copy_bidirectional(&mut io, &mut target).await?;
	Ok(())
}

pub async fn session(
	socket: TcpStream,
	cfg: &Server,
	accept: crate::proxy::Accept,
	net: Arc<Network>,
	connection: Option<crate::metrics::Connection>,
) -> Result<()> {
	// Заголовок VLESS и первый блок Vision передаются разными записями TLS.
	socket.set_nodelay(true)?;
	let handshake = async {
		if let Some(reality) = &cfg.reality {
			return reality.accept(socket).await;
		}
		let Some(stream) = accept.vision(socket).await? else {
			return Ok(None);
		};
		Ok(Some(reality::Session::Authorized(Box::new(stream))))
	};
	let mut io = match timeout(CONNECT_TIMEOUT, handshake).await?? {
		Some(reality::Session::Authorized(stream)) => *stream,
		Some(reality::Session::Fallback(inbound)) => return inbound.relay(net).await,
		None => return Ok(()),
	};
	let (host, port) =
		timeout(CONNECT_TIMEOUT, destination(&mut io, &cfg.uuid, cfg.flow)).await??;
	let mut target = net.connect(&host, port).await?;
	io.write_all(&[0, 0]).await?;
	io.flush().await?;
	let mut stream: BoxIo = if cfg.flow.is_some() {
		Box::new(vision(io, &cfg.uuid)?)
	} else {
		Box::new(io)
	};
	if let Some(connection) = connection {
		stream = Box::new(connection.measure(stream));
	}
	copy_bidirectional(&mut stream, &mut target).await?;
	Ok(())
}

impl Client {
	pub(crate) fn header(&self, host: &str, port: u16) -> Result<Zeroizing<Vec<u8>>> {
		request(&self.uuid, host, port, self.flow)
	}

	pub(crate) async fn open(&self, socket: net::ProxySocket, header: &[u8]) -> Result<BoxIo> {
		let (addr, _) = authority(&self.address)?;
		let name = self.server_name.as_deref().unwrap_or(&addr);
		if self.flow.is_some() || self.reality.is_some() {
			let socket = socket.tcp()?;
			socket.set_nodelay(true)?;
			let conn = if let Some(reality) = &self.reality {
				reality.connect()?
			} else {
				let tls = self.connector.get().context("missing TLS connector")?;
				ClientConnection::new(tls.config().clone(), name.to_owned().try_into()?)?
			};
			let mut io = TlsStream::connect(socket, conn).await?;
			io.write_all(header).await?;
			io.flush().await?;
			let vless = VlessClientStream::new(io);
			let stream: BoxIo = if self.flow.is_some() {
				Box::new(vision(vless, &self.uuid)?)
			} else {
				Box::new(vless)
			};
			return Ok(stream);
		}
		let tls = self
			.connector
			.get()
			.context("missing VLESS TLS configuration")?;
		let mut io = tls
			.connect(name.to_owned().try_into()?, socket.io())
			.await?;
		io.write_all(header).await?;
		io.flush().await?;
		Ok::<BoxIo, anyhow::Error>(Box::new(Response {
			io: Box::new(io),
			received: 0,
		}))
	}
}

// Сервер может прислать заголовок только с первыми данными от цели.
// Запись должна работать сразу, иначе протоколы вроде HTTP зависнут.
struct Response {
	io: BoxIo,
	received: usize,
}

impl AsyncRead for Response {
	fn poll_read(
		mut self: Pin<&mut Self>,
		cx: &mut TaskContext<'_>,
		buf: &mut ReadBuf<'_>,
	) -> Poll<io::Result<()>> {
		if buf.remaining() == 0 {
			return Poll::Ready(Ok(()));
		}
		while self.received < 2 {
			let mut bytes = [0; 2];
			let mut header = ReadBuf::new(&mut bytes[self.received..]);
			ready!(Pin::new(&mut self.io).poll_read(cx, &mut header))?;
			if header.filled().is_empty() {
				return Poll::Ready(Err(ErrorKind::UnexpectedEof.into()));
			}
			if header.filled().iter().any(|&b| b != 0) {
				return Poll::Ready(Err(io::Error::new(
					ErrorKind::InvalidData,
					"invalid VLESS response",
				)));
			}
			self.received += header.filled().len();
		}
		Pin::new(&mut self.io).poll_read(cx, buf)
	}
}

impl AsyncWrite for Response {
	fn poll_write(
		mut self: Pin<&mut Self>,
		cx: &mut TaskContext<'_>,
		buf: &[u8],
	) -> Poll<io::Result<usize>> {
		Pin::new(&mut self.io).poll_write(cx, buf)
	}

	fn poll_flush(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
		Pin::new(&mut self.io).poll_flush(cx)
	}

	fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
		Pin::new(&mut self.io).poll_shutdown(cx)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[tokio::test]
	async fn address_roundtrip_preserves_payload_and_rejects_bad_requests() -> Result<()> {
		let id = UserId::try_from("49ccf012-982f-477f-87cd-4735e12364f2".to_owned()).unwrap();
		for host in ["localhost", "one.example.test", "127.0.0.1", "2001:db8::1"] {
			let mut wire = request(&id, host, 443, None)?;
			wire.extend_from_slice(b"payload");
			let mut reader = &wire[..];
			assert_eq!(
				destination(&mut reader, &id, None).await?,
				(host.to_owned(), 443)
			);
			assert_eq!(reader, b"payload");
		}
		for (index, bad) in [
			(0, 1),
			(1, 0),
			(17, 1),
			(18, 2),
			(20, 0),
			(21, 4),
			(22, 0),
			(23, b'/'),
		] {
			let mut wire = request(&id, "example.test", 80, None)?;
			wire[index] = bad;
			assert!(destination(&mut &wire[..], &id, None).await.is_err());
		}
		Ok(())
	}

	#[tokio::test]
	async fn response_accepts_fragmented_header_and_rejects_bad_version_or_addons() -> Result<()> {
		for (prefix, valid) in [([0, 0], true), ([0, 1], false), ([1, 0], false)] {
			let (client, mut server) = tokio::io::duplex(1);
			let mut reader = Response {
				io: Box::new(client),
				received: 0,
			};
			let (value, _) = tokio::join!(reader.read_u8(), async {
				server.write_all(&prefix).await.unwrap();
				if valid {
					server.write_all(&[42]).await.unwrap();
				}
			});
			if valid {
				assert_eq!(value?, 42);
			} else {
				assert_eq!(value.unwrap_err().kind(), ErrorKind::InvalidData);
			}
		}
		Ok(())
	}
}
