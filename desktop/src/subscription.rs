use anyhow::{Context, Result, anyhow, ensure};
use base64::{
	Engine as _,
	engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD},
};
use reqwest::{Client, Url};
use retriever_core::profile::{self, Connection};
use serde::{Deserialize, Serialize};
use std::{
	io::{Cursor, Read},
	path::Path,
	time::Duration,
};

const MAX_BODY: usize = 512 * 1024;
const MAX_ENTRIES: usize = 128;

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct Subscription {
	url: String,
	label: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ImportMode {
	Regular,
	Meeting,
	MeetingUnavailable,
}

impl ImportMode {
	fn of(entry: &Connection) -> Self {
		if matches!(profile::meeting_link(&entry.link), Ok(None)) {
			Self::Regular
		} else if profile::connection_available(&entry.link).unwrap_or(false) {
			Self::Meeting
		} else {
			Self::MeetingUnavailable
		}
	}
}

pub struct Preview {
	pub id: u64,
	pub source: Option<String>,
	pub labels: Vec<String>,
	pub(crate) modes: Vec<ImportMode>,
	url: Option<String>,
	entries: Vec<Connection>,
}

pub fn url(input: &str) -> Result<Url> {
	ensure!(
		!profile::is_meeting_url(input),
		"Ссылку на встречу укажите в turnRelay.meetingLink профиля"
	);
	let addr = Url::parse(input).map_err(|_| anyhow!("Некорректный адрес подписки"))?;
	ensure!(
		input.len() <= 8192
			&& input
				.get(..8)
				.is_some_and(|s| s.eq_ignore_ascii_case("https://"))
			&& !input[8..].starts_with('/')
			&& !input
				.chars()
				.any(|c| c.is_whitespace() || c.is_control() || c == '\\')
			&& addr.scheme() == "https"
			&& addr.host().is_some()
			&& addr.username().is_empty()
			&& addr.password().is_none()
			&& addr.fragment().is_none(),
		"Для подписки нужен HTTPS без имени пользователя, пароля и фрагмента"
	);
	Ok(addr)
}

fn parse(body: &[u8]) -> Result<Vec<Connection>> {
	ensure!(body.len() <= MAX_BODY, "Подписка больше 512 КиБ");
	let raw = std::str::from_utf8(body)?
		.trim_start_matches('\u{feff}')
		.trim();
	let decoded;
	let text = if raw.contains("://") {
		raw
	} else {
		let buf: Vec<_> = raw.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
		decoded = [STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD]
			.iter()
			.find_map(|codec| codec.decode(&buf).ok())
			.context("Ожидается список ссылок или Base64")?;
		std::str::from_utf8(&decoded)?.trim_start_matches('\u{feff}')
	};
	let mut entries = Vec::new();
	for line in text.lines().map(str::trim).filter(|s| !s.is_empty()) {
		ensure!(
			entries.len() < MAX_ENTRIES,
			"В подписке больше 128 подключений"
		);
		entries.push(profile::import(line).context("В подписке есть неподдерживаемая ссылка")?);
	}
	ensure!(!entries.is_empty(), "Пустая подписка");
	Ok(entries)
}

fn client() -> reqwest::ClientBuilder {
	Client::builder()
		.https_only(true)
		.no_proxy()
		.redirect(reqwest::redirect::Policy::none())
		.timeout(Duration::from_secs(20))
}

async fn download(client: Client, addr: Url) -> Result<Vec<Connection>> {
	let mut response = client
		.get(addr)
		.send()
		.await
		.map_err(|_| anyhow!("Не удалось получить подписку по HTTPS"))?;
	ensure!(
		response.status() == reqwest::StatusCode::OK,
		"Подписка вернула HTTP {}",
		response.status().as_u16()
	);
	let mut body = Vec::new();
	while let Some(chunk) = response
		.chunk()
		.await
		.map_err(|_| anyhow!("Загрузка подписки прервалась"))?
	{
		ensure!(
			body.len() + chunk.len() <= MAX_BODY,
			"Подписка больше 512 КиБ"
		);
		body.extend_from_slice(&chunk);
	}
	parse(&body)
}

impl Preview {
	pub async fn load(id: u64, input: String) -> Result<Self> {
		let input = input.trim();
		let (addr, entries) = if input
			.get(..6)
			.is_some_and(|s| s.eq_ignore_ascii_case("https:"))
		{
			let addr = url(input)?;
			let entries = download(client().build()?, addr.clone()).await?;
			(Some(addr), entries)
		} else {
			(None, vec![profile::import(input)?])
		};
		Ok(Self::new(id, addr, entries))
	}

	pub(crate) fn new(id: u64, addr: Option<Url>, entries: Vec<Connection>) -> Self {
		Self {
			id,
			source: addr.as_ref().map(|u| u.origin().ascii_serialization()),
			labels: entries.iter().map(|e| e.label.clone()).collect(),
			modes: entries.iter().map(ImportMode::of).collect(),
			url: addr.map(Into::into),
			entries,
		}
	}

	pub fn select(&self, index: usize) -> Result<(String, Option<Subscription>)> {
		let entry = self.entries.get(index).context("Выберите подключение")?;
		if self.modes[index] != ImportMode::Regular {
			return Ok((entry.yaml.clone(), None));
		}
		if self.url.is_some() {
			unique(&self.entries, &entry.label)?;
		}
		Ok((
			entry.yaml.clone(),
			self.url.as_ref().map(|url| Subscription {
				url: url.clone(),
				label: entry.label.clone(),
			}),
		))
	}
}

// В подписи нет ссылки на встречу. Совпадение подписей не подтверждает приглашение.
fn require_automatic(entry: &Connection) -> Result<()> {
	ensure!(
		profile::meeting_link(&entry.link)?.is_none(),
		"Для смены приглашения повторите импорт и выберите подключение вручную"
	);
	Ok(())
}

// Порядок строк подписки может измениться. Смена адреса требует нового подтверждения.
fn unique<'a>(entries: &'a [Connection], label: &str) -> Result<&'a Connection> {
	let mut matches = entries.iter().filter(|entry| entry.label == label);
	let entry = matches.next().context("Выход исчез из подписки")?;
	ensure!(
		matches.next().is_none(),
		"Несколько выходов одного типа с одинаковым адресом"
	);
	require_automatic(entry)?;
	Ok(entry)
}

impl Subscription {
	pub fn origin(&self) -> Option<String> {
		url(&self.url)
			.ok()
			.map(|u| u.origin().ascii_serialization())
	}

	pub async fn refresh(&self, current: &str) -> Result<Option<String>> {
		// В старых профилях с приглашением могла сохраниться подписка.
		let saved = profile::exports(current)?;
		let [entry] = saved.as_slice() else {
			return Err(anyhow!("Повторите импорт подключения"));
		};
		require_automatic(entry)?;
		let entries = download(client().build()?, url(&self.url)?).await?;
		let entry = unique(&entries, &self.label)?;
		if entry.yaml == current {
			return Ok(None);
		}
		profile::check_replacement(&entry.yaml).await.map_err(|_| {
			anyhow!("Проверка нового подключения не прошла. Сохранён прежний профиль")
		})?;
		Ok(Some(entry.yaml.clone()))
	}
}

pub fn read_qr(path: &Path) -> Result<String> {
	const LIMIT: u64 = 8 * 1024 * 1024;
	let file = std::fs::File::open(path)?;
	ensure!(file.metadata()?.is_file(), "Выберите файл PNG");
	let mut bytes = vec![];
	file.take(LIMIT + 1).read_to_end(&mut bytes)?;
	ensure!(bytes.len() as u64 <= LIMIT, "PNG больше 8 МиБ");
	let mut decoder = png::Decoder::new(Cursor::new(bytes));
	decoder.set_transformations(png::Transformations::normalize_to_color8());
	decoder.set_ignore_text_chunk(true);
	let mut reader = decoder.read_info()?;
	let (w, h) = reader.info().size();
	ensure!(
		(21..=2048).contains(&w)
			&& (21..=2048).contains(&h)
			&& reader.info().animation_control.is_none(),
		"Нужен статический PNG до 2048 × 2048"
	);
	let mut buf =
		vec![0; reader.output_buffer_size().context("Слишком большой PNG")?];
	let frame = reader.next_frame(&mut buf)?;
	let channels = frame.color_type.samples();
	let mut image = rqrr::PreparedImage::prepare_from_greyscale(w as usize, h as usize, |x, y| {
		let i = (y * w as usize + x) * channels;
		let pixel = &buf[i..i + channels];
		let gray = if channels < 3 {
			u32::from(pixel[0])
		} else {
			(299 * u32::from(pixel[0]) + 587 * u32::from(pixel[1]) + 114 * u32::from(pixel[2]))
				/ 1000
		};
		if channels == 2 || channels == 4 {
			(255 - (255 - gray) * u32::from(pixel[channels - 1]) / 255) as u8
		} else {
			gray as u8
		}
	});
	let codes = image.detect_grids();
	ensure!(codes.len() == 1, "Нужен один QR-код");
	let (_, link) = codes[0]
		.decode()
		.map_err(|_| anyhow!("QR-код не читается"))?;
	Ok(link)
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	fn turn_entry(meeting: bool) -> Result<Connection> {
		let client = retriever_core::credentials::turn_keypair()?;
		let server = retriever_core::credentials::turn_keypair()?;
		let mut turn = json!({
			"peer":"192.0.2.10:56000",
			"privateKeyContent":client.lines().next().unwrap().split_once('=').unwrap().1,
			"publicKey":server.lines().last().unwrap().split_once('=').unwrap().1,
		});
		if meeting {
			turn["provider"] = json!("vk");
			turn["meetingLink"] = json!("https://vk.com/call/join/secret-original");
		} else {
			turn["address"] = json!("turn.example:3478");
			turn["auth"] = json!({"username":"user","password":"secret-password"});
		}
		let yaml =
			json!({"upstreams":[{"type":"socks5","address":"exit.example:1080","turnRelay":turn}]});
		profile::exports(&yaml.to_string())?
			.pop()
			.context("missing TURN profile")
	}

	#[tokio::test]
	async fn meeting_import_is_manual_even_if_only_the_invitation_changes() -> Result<()> {
		let meeting = turn_entry(true)?;
		let backup = turn_entry(false)?;
		let changed =
			profile::with_meeting_link(&meeting.link, "https://vk.ru/call/join/secret-new")?;
		assert_eq!(meeting.label, changed.label);
		let body = format!(
			"{}\n{}\nsocks5://proxy.test:1080\n{}",
			meeting.link, backup.link, changed.link
		);
		let url = url("https://feeds.example/secret-url")?;
		let preview = Preview::new(1, Some(url), parse(body.as_bytes())?);
		assert!(!preview.labels.join(" ").contains("secret"));
		for (i, chosen) in [(0, &meeting), (3, &changed)] {
			assert!(preview.modes[i] == ImportMode::MeetingUnavailable);
			let (yaml, subscription) = preview.select(i)?;
			assert!(yaml == chosen.yaml && subscription.is_none());
		}
		for i in [1, 2] {
			assert!(preview.modes[i] == ImportMode::Regular);
			assert!(preview.select(i)?.1.is_some());
		}
		let old = Subscription {
			url: "invalid-secret-url".into(),
			label: meeting.label.clone(),
		};
		let err = old.refresh(&meeting.yaml).await.unwrap_err();
		assert!(err.to_string().contains("импорт") && !format!("{err:#}").contains("secret"));
		assert!(unique(&[changed], &old.label).is_err());
		let dir = tempfile::tempdir()?;
		let file = dir.path().join("meeting.png");
		std::fs::write(&file, retriever_core::qr::png(&meeting.link)?)?;
		let direct = Preview::load(2, read_qr(&file)?).await?;
		assert!(direct.modes[0] == ImportMode::MeetingUnavailable);
		let (yaml, subscription) = direct.select(0)?;
		assert!(yaml == meeting.yaml && subscription.is_none());
		Ok(())
	}

	#[test]
	fn png_round_trip_and_size_limit() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let file = dir.path().join("connection.png");
		let link = profile::import("socks5://user:secret@example.net:1080")?.link;
		for sample in [
			link,
			format!("retriever://v1/{}", "a".repeat(1150)),
			format!("retriever://v1/{}", "z".repeat(2500)),
		] {
			std::fs::write(&file, retriever_core::qr::png(&sample)?)?;
			assert!(read_qr(&file)? == sample);
		}
		std::fs::write(&file, b"invalid")?;
		assert!(read_qr(&file).is_err());
		std::fs::File::create(&file)?.set_len(8 * 1024 * 1024 + 1)?;
		assert!(read_qr(&file).is_err());
		Ok(())
	}

	#[test]
	fn subscription_accepts_the_same_utf8_list_in_plain_text_and_base64() -> Result<()> {
		let text = "\u{feff}socks5://example.net:1080\r\n";
		let plain = parse(text.as_bytes())?;
		let encoded = parse(STANDARD.encode(text).as_bytes())?;
		assert_eq!(encoded.len(), 1);
		assert_eq!(plain[0].yaml, encoded[0].yaml);
		Ok(())
	}

	#[test]
	fn selection_survives_reordering_and_rejects_ambiguous_or_missing_replacements() -> Result<()> {
		let addr = url("https://feeds.example:8443/path-secret?token=secret")?;
		let body = "socks5://alice:secret@a.example:1080\nsocks5://b.example:1081";
		let preview = Preview::new(
			1,
			Some(addr.clone()),
			parse(STANDARD.encode(body).as_bytes())?,
		);
		assert_eq!(
			preview.source.as_deref(),
			Some("https://feeds.example:8443")
		);
		assert!(!preview.labels.join(" ").contains("secret"));
		let (yaml, source) = preview.select(0)?;
		let source = source.unwrap();
		let entries = parse(b"socks5://b.example:1081\nsocks5://alice:new@a.example:1080")?;
		let changed = unique(&entries, &source.label)?;
		assert!(changed.yaml != yaml && changed.yaml.contains("a.example"));
		assert!(unique(&entries[..1], &source.label).is_err());
		let duplicate = parse(b"socks5://a.example:1080\nsocks5://a.example:1080")?;
		assert!(unique(&duplicate, &source.label).is_err());
		assert!(Preview::new(2, Some(addr), duplicate).select(1).is_err());
		assert!(parse(b"socks5://a.example:1080\nhttps://second.example/").is_err());
		assert!(parse(b"management: {agent: {}}").is_err());
		assert!(parse(&vec![0; MAX_BODY + 1]).is_err());
		assert!(
			parse(
				"socks5://a.example:1080\n"
					.repeat(MAX_ENTRIES + 1)
					.as_bytes()
			)
			.is_err()
		);
		for input in [
			"http://a.example",
			"https:token",
			"https:///token",
			"https://a.example/#user",
			"https://a:b@a.example",
		] {
			assert!(url(input).is_err());
		}
		Ok(())
	}

	#[tokio::test]
	async fn tls_subscription_rejects_redirects_partial_reads_and_oversized_downloads() -> Result<()>
	{
		use tokio::{
			io::{AsyncReadExt, AsyncWriteExt},
			net::TcpListener,
		};
		use tokio_rustls::{
			TlsAcceptor,
			rustls::{ServerConfig, pki_types::PrivatePkcs8KeyDer},
		};
		retriever_core::init();
		let cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()])?;
		let config = ServerConfig::builder_with_provider(std::sync::Arc::new(
			tokio_rustls::rustls::crypto::aws_lc_rs::default_provider(),
		))
		.with_safe_default_protocol_versions()?
		.with_no_client_auth()
		.with_single_cert(
			vec![cert.cert.der().clone()],
			PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()).into(),
		)?;
		let acceptor = TlsAcceptor::from(std::sync::Arc::new(config));
		let client = client()
			.tls_certs_only([reqwest::Certificate::from_der(cert.cert.der())?])
			.build()?;
		let server = TcpListener::bind("127.0.0.1:0").await?;
		let addr = url(&format!("https://{}/token-secret", server.local_addr()?))?;
		let body = "socks5://a.example:1080";
		for (status, headers, reply, ok) in [
			(
				"200 OK",
				format!("Content-Length: {}", body.len()),
				body.to_owned(),
				true,
			),
			(
				"302 Found",
				format!("Location: {addr}"),
				String::new(),
				false,
			),
			(
				"200 OK",
				"Content-Length: 300".into(),
				body.to_owned(),
				false,
			),
			(
				"200 OK",
				format!("Content-Length: {}", MAX_BODY + 1),
				"x".repeat(MAX_BODY + 1),
				false,
			),
		] {
			let serve = async {
				let mut stream = acceptor.accept(server.accept().await?.0).await?;
				let mut request = vec![0; 1024];
				let n = stream.read(&mut request).await?;
				assert!(request[..n].starts_with(b"GET /token-secret HTTP/1.1"));
				stream
					.write_all(
						format!(
							"HTTP/1.1 {status}\r\nConnection: close\r\n{headers}\r\n\r\n{reply}"
						)
						.as_bytes(),
					)
					.await?;
				let _ = stream.shutdown().await;
				Ok::<_, anyhow::Error>(())
			};
			let (sent, received) = tokio::time::timeout(Duration::from_secs(5), async {
				tokio::join!(serve, download(client.clone(), addr.clone()))
			})
			.await?;
			sent?;
			match received {
				Ok(list) => assert!(ok && list.len() == 1),
				Err(e) => assert!(!ok && !format!("{e:#}").contains("token-secret"), "{e}"),
			}
		}
		Ok(())
	}
}
