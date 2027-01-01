use crate::{
	Io,
	net::{CONNECT_TIMEOUT, Network},
};
use anyhow::{Result, bail, ensure};
use aws_lc_rs::cipher::{
	AES_256, EncryptionContext, StreamingEncryptingKey as Ctr, UnboundCipherKey,
};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tokio::{
	io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, split},
	time::timeout,
};
use zeroize::Zeroizing;

const PADDED: [u8; 4] = [0xdd; 4];

// Прямые адреса Telegram Desktop, включая медиа (отрицательный ID).
// Для CDN 203 в core.telegram.org/getProxyConfig опубликован только IPv4.
fn addresses(dc: i16) -> Result<(&'static str, Option<&'static str>)> {
	Ok(match dc.unsigned_abs() {
		1 => ("149.154.175.50", Some("2001:b28:f23d:f001::a")),
		2 => ("149.154.167.51", Some("2001:67c:4e8:f002::a")),
		3 => ("149.154.175.100", Some("2001:b28:f23d:f003::a")),
		4 => ("149.154.167.91", Some("2001:67c:4e8:f004::a")),
		5 => ("149.154.171.5", Some("2001:b28:f23f:f005::a")),
		203 => ("91.105.192.110", None),
		_ => bail!("unsupported Telegram DC {dc}"),
	})
}

fn cipher(header: &[u8; 64], secret: Option<&[u8; 16]>) -> Result<Ctr> {
	let mut key = Zeroizing::new(<[u8; 32]>::try_from(&header[8..40])?);
	if let Some(secret) = secret {
		*key = Sha256::new()
			.chain_update(key.as_slice())
			.chain_update(secret)
			.finalize()
			.into();
	}
	let context = EncryptionContext::Iv128(header[40..56].try_into()?);
	Ok(Ctr::less_safe_ctr(
		UnboundCipherKey::new(&AES_256, &*key)?,
		context,
	)?)
}

// https://core.telegram.org/mtproto/mtproto-transports#transport-obfuscation
// В CTR операция симметрична. Первые 64 байта учитываются только в направлении
// от клиента к серверу. На проводе преобразуются последние восемь байт заголовка.
fn initialize(header: &mut [u8; 64], secret: Option<&[u8; 16]>) -> Result<(Ctr, Ctr)> {
	let mut reverse = *header;
	reverse.reverse();
	let mut send = cipher(header, secret)?;
	let receive = cipher(&reverse, secret)?;
	let mut output = [0; 64 + 16];
	send.update(header, &mut output)?;
	header[56..].copy_from_slice(&output[56..64]);
	Ok((send, receive))
}

fn direct_header(dc: i16) -> Result<[u8; 64]> {
	let mut header = [0; 64];
	loop {
		aws_lc_rs::rand::fill(&mut header)?;
		if header[0] != 0xef
			&& header[4..8] != [0; 4]
			&& !matches!(
				&header[..4],
				b"HEAD"
					| b"POST"
					| b"GET "
					| b"OPTI"
					| b"\x16\x03\x01\x02"
					| b"\xdd\xdd\xdd\xdd"
					| b"\xee\xee\xee\xee"
			) {
			header[56..60].copy_from_slice(&PADDED);
			header[60..62].copy_from_slice(&dc.to_le_bytes());
			return Ok(header);
		}
	}
}

async fn forward(
	mut reader: impl AsyncRead + Unpin,
	mut writer: impl AsyncWrite + Unpin,
	mut decrypt: Ctr,
	mut encrypt: Ctr,
) -> Result<()> {
	const CHUNK: usize = 8192;
	let mut wire = vec![0; CHUNK + 16];
	let mut data = vec![0; CHUNK + 16];
	loop {
		let n = reader.read(&mut wire[..CHUNK]).await?;
		if n == 0 {
			return Ok(());
		}
		let input = decrypt.update(&wire[..n], &mut data)?;
		let output = encrypt.update(input.written(), &mut wire)?;
		writer.write_all(output.written()).await?;
		writer.flush().await?;
	}
}

pub(super) async fn relay(mut io: impl Io, net: Arc<Network>, secret: [u8; 16]) -> Result<()> {
	let secret = Zeroizing::new(secret);
	let mut header = [0; 64];
	timeout(CONNECT_TIMEOUT, io.read_exact(&mut header)).await??;
	let (from_client, to_client) = initialize(&mut header, Some(&secret))?;
	ensure!(header[56..60] == PADDED, "invalid Telegram WEB transport");
	let dc = i16::from_le_bytes([header[60], header[61]]);
	let (ipv4, ipv6) = addresses(dc)?;
	let mut remote = match net.connect(ipv4, 443).await {
		Ok(socket) => socket,
		Err(err) => net.connect(ipv6.ok_or(err)?, 443).await?,
	};
	let mut direct = direct_header(dc)?;
	let (to_dc, from_dc) = initialize(&mut direct, None)?;
	timeout(CONNECT_TIMEOUT, async {
		remote.write_all(&direct).await?;
		remote.flush().await
	})
	.await??;
	let (client_read, client_write) = split(io);
	let (dc_read, dc_write) = split(remote);
	// В WEB v1 завершение одной стороны закрывает весь логический поток.
	tokio::select! {
		sent = forward(client_read, dc_write, from_client, to_dc) => sent,
		received = forward(dc_read, client_write, from_dc, to_client) => received,
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use base16ct::lower::decode_vec;
	use tokio::io::{AsyncBufReadExt, BufReader, duplex};
	use tokio::net::TcpListener;

	// Независимый вектор AES-256-CTR (Python cryptography) для медийного DC 4.
	const SECRET: [u8; 16] = *b"\x00\x01\x02\x03\x04\x05\x06\x07\x08\x09\x0a\x0b\x0c\x0d\x0e\x0f";
	const INIT: &str = concat!(
		"000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
		"202122232425262728292a2b2c2d2e2f30313233343536377fb7a7ad45f793db"
	);

	#[test]
	fn only_production_destinations() -> Result<()> {
		for dc in [1, 2, 3, 4, 5, 203] {
			let (v4, v6) = addresses(dc)?;
			assert_eq!(addresses(-dc)?, (v4, v6));
			assert!(v4.parse::<std::net::Ipv4Addr>().is_ok());
			if let Some(v6) = v6 {
				assert!(v6.parse::<std::net::Ipv6Addr>().is_ok());
			}
		}
		for dc in [0, 6, 10001, -10003, i16::MIN] {
			assert!(addresses(dc).is_err());
		}
		Ok(())
	}

	#[tokio::test(start_paused = true)]
	async fn rejects_incomplete_and_invalid_headers_before_dial() -> Result<()> {
		let net = Network::new(vec![], false, false, false, &Default::default())?;
		let (mut client, io) = duplex(64);
		client.write_all(&[1; 63]).await?;
		let error = relay(io, net.clone(), SECRET).await.unwrap_err();
		assert!(error.is::<tokio::time::error::Elapsed>());
		let (mut client, io) = duplex(64);
		client.write_all(&decode_vec(INIT).unwrap()).await?;
		let error = relay(io, net.clone(), [0; 16]).await.unwrap_err();
		assert!(error.to_string().contains("invalid Telegram WEB transport"));
		let (mut client, io) = duplex(64);
		let mut header = direct_header(0)?;
		initialize(&mut header, Some(&SECRET))?;
		client.write_all(&header).await?;
		let error = relay(io, net, SECRET).await.unwrap_err();
		assert!(error.to_string().contains("unsupported Telegram DC"));
		Ok(())
	}

	#[tokio::test]
	async fn media_retry_uses_the_same_proxy_and_preserves_stream_positions() -> Result<()> {
		let proxy = TcpListener::bind("127.0.0.1:0").await?;
		let exit = noyalib::from_str(&format!("type: http\naddress: '{}'", proxy.local_addr()?))?;
		let net = Network::new(vec![exit], false, false, false, &Default::default())?;
		let (mut client, io) = duplex(3);
		let telegram = async {
			for host in ["149.154.167.91", "[2001:67c:4e8:f004::a]"] {
				let mut socket = BufReader::new(proxy.accept().await?.0);
				let mut line = String::new();
				socket.read_line(&mut line).await?;
				assert_eq!(line, format!("CONNECT {host}:443 HTTP/1.1\r\n"));
				while line != "\r\n" {
					line.clear();
					assert!(socket.read_line(&mut line).await? > 0);
				}
				if !host.starts_with('[') {
					socket
						.write_all(b"HTTP/1.1 503 Busy\r\nContent-Length: 0\r\n\r\n")
						.await?;
					continue;
				}
				socket.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await?;
				let mut header = [0; 64];
				socket.read_exact(&mut header).await?;
				let (mut from_relay, mut to_relay) = initialize(&mut header, None)?;
				assert_eq!(header[56..60], PADDED);
				assert_eq!(header[60..62], (-4i16).to_le_bytes());
				let mut wire = [0; 20];
				socket.read_exact(&mut wire).await?;
				let mut buf = [0; 64];
				assert_eq!(
					from_relay.update(&wire, &mut buf)?.written(),
					b"example first packet"
				);
				let reply = to_relay.update(b"example response", &mut buf)?;
				socket.write_all(reply.written()).await?;
			}
			Ok::<_, anyhow::Error>(())
		};
		let app = async {
			client.write_all(&decode_vec(INIT).unwrap()).await?;
			client
				.write_all(&decode_vec("33a6ad076a1d096dba2a537a24114d3d6e175624").unwrap())
				.await?;
			let mut answer = Vec::new();
			client.read_to_end(&mut answer).await?;
			assert_eq!(
				answer,
				decode_vec("c571b6e5f42b30c14be68c000d244a5e").unwrap()
			);
			Ok::<_, anyhow::Error>(())
		};
		timeout(std::time::Duration::from_secs(5), async {
			tokio::try_join!(relay(io, net, SECRET), telegram, app)
		})
		.await??;
		Ok(())
	}
}
