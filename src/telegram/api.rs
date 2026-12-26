use super::*;
use crate::net;
use axum::body::{Body, to_bytes};
use hyper::{Request, header};
use url::Url;

const API_HOST: &str = "api.telegram.org";
const LONG_POLL: u64 = 30;

#[async_trait::async_trait]
pub(super) trait Rpc: Send + Sync {
	async fn call(&self, method: &'static str, data: Value) -> Result<Value>;
	async fn download(&self, id: &str) -> Result<Zeroizing<String>>;
	async fn upload(&self, chat: i64, name: &str, caption: &str, content: &str) -> Result<()>;
}

pub(super) struct Client {
	token: Zeroizing<String>,
	network: Arc<Network>,
	origin: Url,
}

impl Client {
	pub(super) fn new(token: Zeroizing<String>, network: Arc<Network>) -> Result<Self> {
		Ok(Self {
			token,
			network,
			origin: Url::parse(&format!("https://{API_HOST}/"))?,
		})
	}

	async fn post(&self, method: &str, data: Value) -> Result<Value> {
		self.submit(method, "application/json", serde_json::to_vec(&data)?)
			.await
	}

	async fn submit(&self, method: &str, kind: &str, data: Vec<u8>) -> Result<Value> {
		let io = self.network.telegram_socket(&self.origin).await?;
		let request = Request::post(format!("/bot{}/{method}", self.token.as_str()))
			.header(header::HOST, API_HOST)
			.header(header::CONTENT_TYPE, kind)
			.header(header::CONNECTION, "close")
			.body(Body::from(data))?;
		let reply = net::exchange(io, request).await?;
		ensure!(reply.status().is_success(), "Telegram HTTP error");
		let bytes = to_bytes(Body::new(reply.into_body()), 4 * 1024 * 1024).await?;
		let mut value: Value = serde_json::from_slice(&bytes)?;
		ensure!(
			value["ok"] == true && value.get("result").is_some(),
			"Telegram API failure"
		);
		Ok(value["result"].take())
	}
}

async fn bounded<T>(duration: Duration, request: impl Future<Output = Result<T>>) -> Result<T> {
	// Ответы API и ошибки разбора URI могут содержать токен или пользовательский текст.
	timeout(duration, request)
		.await
		.context("Telegram timeout")?
		.map_err(|_| anyhow::anyhow!("Telegram transport or API failure"))
}

fn multipart(chat: i64, name: &str, caption: &str, content: &str) -> Result<(String, Vec<u8>)> {
	let boundary = format!("retriever-{}", nonce()?);
	let mut body = String::new();
	let id = chat.to_string();
	for (key, value) in [("chat_id", id.as_str()), ("caption", caption)] {
		body.push_str(&format!(
			"--{boundary}\r\nContent-Disposition: form-data; name=\"{key}\"\r\n\r\n{value}\r\n"
		));
	}
	body.push_str(&format!("--{boundary}\r\nContent-Disposition: form-data; name=\"document\"; filename=\"{name}\"\r\nContent-Type: application/yaml\r\n\r\n"));
	body.push_str(content);
	body.push_str(&format!("\r\n--{boundary}--\r\n"));
	Ok((
		format!("multipart/form-data; boundary={boundary}"),
		body.into_bytes(),
	))
}

#[async_trait::async_trait]
impl Rpc for Client {
	async fn download(&self, id: &str) -> Result<Zeroizing<String>> {
		bounded(Duration::from_secs(40), async {
			let file = self.post("getFile", json!({"file_id":id})).await?;
			let path = file["file_path"].as_str().context("missing file")?;
			ensure!(
				path.split('/').all(|s| !matches!(s, "" | "." | "..")
					&& s.bytes()
						.all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))),
				"invalid file path"
			);
			let io = self.network.telegram_socket(&self.origin).await?;
			let request = Request::get(format!("/file/bot{}/{path}", self.token.as_str()))
				.header(header::HOST, API_HOST)
				.header(header::CONNECTION, "close")
				.body(Body::empty())?;
			let response = net::exchange(io, request).await?;
			ensure!(response.status().is_success(), "Telegram file unavailable");
			let bytes = to_bytes(Body::new(response.into_body()), wizard::MAX_BYTES).await?;
			Ok(Zeroizing::new(String::from_utf8(bytes.to_vec())?))
		})
		.await
	}

	async fn upload(&self, chat: i64, name: &str, caption: &str, content: &str) -> Result<()> {
		let (kind, body) = multipart(chat, name, caption, content)?;
		bounded(
			Duration::from_secs(40),
			self.submit("sendDocument", &kind, body),
		)
		.await?;
		Ok(())
	}

	async fn call(&self, method: &'static str, data: Value) -> Result<Value> {
		let seconds = match method {
			"getUpdates" => LONG_POLL + 30,
			"answerCallbackQuery" => 6,
			_ => 20,
		};
		bounded(Duration::from_secs(seconds), self.post(method, data)).await
	}
}

impl Bot {
	pub(super) async fn updates(&self, offset: i64) -> Result<Vec<Value>> {
		let init = offset == -1;
		let value = self
			.api
			.call(
				"getUpdates",
				json!({
					"offset":offset,"timeout":if init {0}else{LONG_POLL},"limit":if init {1}else{20},
					"allowed_updates":["message","callback_query"]
				}),
			)
			.await?;
		match value {
			Value::Array(updates) => Ok(updates),
			_ => anyhow::bail!("unexpected Telegram response"),
		}
	}

	pub(super) async fn deliver(
		self: &Arc<Self>,
		updates: &[Value],
		offset: &mut i64,
		dialogs: &mut HashMap<i64, Dialog>,
	) {
		let skip = *offset == -1;
		if skip {
			*offset = 0;
		}
		for update in updates {
			let Some(id) = update["update_id"].as_i64() else {
				continue;
			};
			if id < *offset {
				continue;
			}
			*offset = id.saturating_add(1);
			if !skip && self.update(update, dialogs).await.is_err() {
				tracing::warn!("could not process Telegram update");
			}
		}
	}

	pub(super) async fn poll(self: &Arc<Self>, notifications: bool) {
		// Смещение -1 забывает очередь предыдущего запуска, включая старые команды управления.
		let mut offset = -1;
		let mut dialogs = HashMap::new();
		let mut delay = 1;
		loop {
			match self.updates(offset).await {
				Ok(batch) => {
					let recovered = delay > 1;
					delay = 1;
					self.deliver(&batch, &mut offset, &mut dialogs).await;
					if recovered && notifications {
						for id in &self.admins {
							let _ = self
								.send(*id, Page::new("Связь с Telegram восстановлена").home())
								.await;
						}
					}
				}
				Err(_) => {
					if delay == 1 {
						tracing::warn!("Telegram unavailable, retrying in background");
					}
					sleep(Duration::from_secs(delay)).await;
					delay = (delay * 2).min(60);
				}
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn multipart_document_preserves_all_bytes() -> Result<()> {
		let yaml = "privateKeyContent: |\n  password: % ! $ #\n  ключ\n";
		let (kind, body) = multipart(17, "retriever.yaml", "⚠️ Временно", yaml)?;
		let boundary = kind.strip_prefix("multipart/form-data; boundary=").unwrap();
		let body = String::from_utf8(body)?;
		assert_eq!(body.matches(boundary).count(), 4);
		assert!(body.contains("name=\"chat_id\"\r\n\r\n17\r\n"));
		assert!(body.contains("name=\"caption\"\r\n\r\n⚠️ Временно\r\n"));
		assert!(body.ends_with(&format!("name=\"document\"; filename=\"retriever.yaml\"\r\nContent-Type: application/yaml\r\n\r\n{yaml}\r\n--{boundary}--\r\n")));
		Ok(())
	}

	#[tokio::test]
	async fn polling_does_not_change_client_dial_counters() -> Result<()> {
		use std::sync::atomic::Ordering::Relaxed;
		use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
		let proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
		let exit = noyalib::from_str(&format!("type: http\naddress: '{}' ", proxy.local_addr()?))?;
		let network = Network::new(vec![exit], true, true, false, &Default::default())?;
		let (_, stats, _) = network.upstream_stats().next().unwrap();
		stats.record(true);
		let mut api = Client::new(Zeroizing::new("0:fixture".into()), network.clone())?;
		// Весь трафик завершает локальная заглушка CONNECT до отправки токена.
		api.origin = Url::parse("https://1.1.1.1/")?;
		let proxy = async {
			let mut conn = BufReader::new(proxy.accept().await?.0);
			let mut line = String::new();
			conn.read_line(&mut line).await?;
			assert_eq!(line, "CONNECT 1.1.1.1:443 HTTP/1.1\r\n");
			conn.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n")
				.await?;
			Ok::<_, anyhow::Error>(())
		};
		let (result, mock) = timeout(Duration::from_secs(3), async {
			tokio::join!(api.call("getUpdates", json!({})), proxy)
		})
		.await?;
		mock?;
		assert!(result.is_err());
		assert_eq!(stats.last.load(Relaxed), 1);
		assert_eq!(stats.success.load(Relaxed), 1);
		assert_eq!(stats.errors.load(Relaxed), 0);
		Ok(())
	}

	#[tokio::test]
	async fn timeout_and_api_failures_never_disclose_secrets() {
		let stalled = bounded(
			Duration::from_millis(5),
			std::future::pending::<Result<()>>(),
		)
		.await
		.unwrap_err();
		assert!(stalled.to_string().contains("timeout"));
		let failed = bounded::<()>(Duration::from_secs(5), async {
			anyhow::bail!("secret/token")
		})
		.await
		.unwrap_err();
		assert!(!format!("{failed:#}").contains("secret"));
	}
}
