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
	async fn upload(
		&self,
		chat: i64,
		name: &str,
		caption: &str,
		content: &[u8],
		link: Option<&str>,
	) -> Result<()>;
}

pub(super) struct Client<T = Network> {
	token: Zeroizing<String>,
	network: Arc<T>,
	origin: Url,
}

pub(super) trait Connector: Send + Sync {
	fn open(&self, url: &Url) -> impl Future<Output = Result<crate::BoxIo>> + Send;
}

impl Connector for Network {
	async fn open(&self, url: &Url) -> Result<crate::BoxIo> {
		self.telegram_socket(url).await
	}
}

impl<T: Connector> Client<T> {
	pub(super) fn new(token: Zeroizing<String>, network: Arc<T>) -> Result<Self> {
		Ok(Self {
			token,
			network,
			origin: Url::parse(&format!("https://{API_HOST}/"))?,
		})
	}

	async fn post(&self, method: &str, mut data: Value) -> Result<Value> {
		if let Some(result) = self
			.submit(method, "application/json", serde_json::to_vec(&data)?)
			.await?
		{
			return Ok(result);
		}
		// Панель удалена или недоступна для редактирования. Повторяем только показ готового экрана.
		data.as_object_mut()
			.context("missing Telegram panel")?
			.remove("message_id");
		self.submit(
			"sendMessage",
			"application/json",
			serde_json::to_vec(&data)?,
		)
		.await?
		.context("missing Telegram message")
	}

	async fn submit(&self, method: &str, kind: &str, data: Vec<u8>) -> Result<Option<Value>> {
		let io = self.network.open(&self.origin).await?;
		let request = Request::post(format!("/bot{}/{method}", self.token.as_str()))
			.header(header::HOST, API_HOST)
			.header(header::CONTENT_TYPE, kind)
			.header(header::CONNECTION, "close")
			.body(Body::from(data))?;
		let reply = net::exchange(io, request).await?;
		let status = reply.status();
		let bytes = to_bytes(Body::new(reply.into_body()), 4 * 1024 * 1024).await?;
		let mut value: Value = serde_json::from_slice(&bytes)?;
		if method == "editMessageText" && status == hyper::StatusCode::BAD_REQUEST {
			match value["description"].as_str() {
				Some(
					"Bad Request: message to edit not found"
					| "Bad Request: message can't be edited",
				) => return Ok(None),
				// Повторное нажатие «Обновить» без новых данных Telegram считает ошибкой.
				Some(s) if s.starts_with("Bad Request: message is not modified") => {
					return Ok(Some(Value::Bool(true)));
				}
				_ => (),
			}
		}
		ensure!(status.is_success(), "Telegram HTTP error");
		ensure!(
			value["ok"] == true && value.get("result").is_some(),
			"Telegram API failure"
		);
		Ok(Some(value["result"].take()))
	}
}

async fn bounded<T>(duration: Duration, request: impl Future<Output = Result<T>>) -> Result<T> {
	// Ответы API и ошибки разбора URI могут содержать токен или пользовательский текст.
	timeout(duration, request)
		.await
		.context("Telegram timeout")?
		.map_err(|_| anyhow::anyhow!("Telegram transport or API failure"))
}

fn multipart(
	chat: i64,
	name: &str,
	caption: &str,
	content: &[u8],
	link: Option<&str>,
) -> Result<(String, Vec<u8>)> {
	use std::io::Write;
	let mime = if name.ends_with(".png") {
		"image/png"
	} else {
		"application/yaml"
	};
	let boundary = format!("retriever-{}", nonce()?);
	let mut body = Vec::new();
	let mut fields = vec![("chat_id", chat.to_string())];
	if let Some(link) = link {
		fields.push(("caption", format!("{link}\n\n{caption}")));
		let code = json!([{"type":"code","offset":0,"length":link.encode_utf16().count()}]);
		fields.push(("caption_entities", code.to_string()));
		// CopyTextButton ограничен 256 символами. Длинная ссылка остаётся в подписи.
		if link.chars().count() <= 256 {
			let keyboard = json!({"inline_keyboard":[[{"text":t("Копировать ссылку", "Copy link", "复制链接"),"copy_text":{"text":link}}]]});
			fields.push(("reply_markup", keyboard.to_string()));
		}
	} else {
		fields.push(("caption", caption.to_owned()));
	}
	for (key, value) in fields {
		write!(
			body,
			"--{boundary}\r\nContent-Disposition: form-data; name=\"{key}\"\r\n\r\n{value}\r\n"
		)?;
	}
	write!(
		body,
		"--{boundary}\r\nContent-Disposition: form-data; name=\"document\"; filename=\"{name}\"\r\nContent-Type: {mime}\r\n\r\n"
	)?;
	body.extend_from_slice(content);
	write!(body, "\r\n--{boundary}--\r\n")?;
	Ok((format!("multipart/form-data; boundary={boundary}"), body))
}

#[async_trait::async_trait]
impl<T: Connector> Rpc for Client<T> {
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
			let io = self.network.open(&self.origin).await?;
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

	async fn upload(
		&self,
		chat: i64,
		name: &str,
		caption: &str,
		content: &[u8],
		link: Option<&str>,
	) -> Result<()> {
		let (kind, body) = multipart(chat, name, caption, content, link)?;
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
		let mut delay = 0;
		let mut unavailable = false;
		loop {
			// Прерываем только повторное ожидание или getUpdates. Обработку уже
			// полученных команд завершаем, оставляя смещение и диалоги прежними.
			let updates = tokio::select! {
				biased;
				_ = async { self.control.as_ref().unwrap().resumed().await }, if self.control.is_some() => {
					self.net.recover();
					delay = 0;
					continue;
				}
				result = async {
					if delay > 0 {
						sleep(Duration::from_secs(delay)).await;
					}
					self.updates(offset).await
				} => result,
			};
			match updates {
				Ok(batch) => {
					let recovered = std::mem::take(&mut unavailable);
					delay = 0;
					self.deliver(&batch, &mut offset, &mut dialogs).await;
					if recovered && notifications {
						for id in &self.admins {
							self.language(*id)
								.scope(async {
									let _ = self
										.send(
											*id,
											Page::new(t(
												"Связь с Telegram восстановлена",
												"Telegram connection restored",
												"Telegram 连接已恢复",
											))
											.home(),
										)
										.await;
								})
								.await;
						}
					}
				}
				Err(_) => {
					if !unavailable {
						tracing::warn!("Telegram unavailable, retrying in background");
					}
					unavailable = true;
					delay = (delay * 2).clamp(1, 60);
				}
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn web_link_in_caption_and_copy_button() -> Result<()> {
		for len in [256, 257] {
			let link = "a".repeat(len);
			let (_, body) = multipart(17, "telegram-web.png", "QR", b"fixture", Some(&link))?;
			let text = String::from_utf8(body)?;
			assert!(text.contains(&format!("name=\"caption\"\r\n\r\n{link}\n\nQR")));
			assert!(text.contains("name=\"caption_entities\""));
			assert!(text.contains(&format!("\"length\":{len}")));
			assert_eq!(text.contains("name=\"reply_markup\""), len == 256);
			assert_eq!(
				text.contains(&format!("\"copy_text\":{{\"text\":\"{link}\"}}")),
				len == 256
			);
			assert!(!text.contains("callback_data"));
		}
		Ok(())
	}

	#[test]
	fn multipart_document_preserves_all_bytes() -> Result<()> {
		let yaml = "privateKeyContent: |\n  password: % ! $ #\n  ключ\n";
		let (kind, body) = multipart(17, "retriever.yaml", "⚠️ Временно", yaml.as_bytes(), None)?;
		let boundary = kind.strip_prefix("multipart/form-data; boundary=").unwrap();
		let body = String::from_utf8(body)?;
		assert_eq!(body.matches(boundary).count(), 4);
		assert!(body.contains("name=\"chat_id\"\r\n\r\n17\r\n"));
		assert!(body.contains("name=\"caption\"\r\n\r\n⚠️ Временно\r\n"));
		assert!(body.ends_with(&format!("name=\"document\"; filename=\"retriever.yaml\"\r\nContent-Type: application/yaml\r\n\r\n{yaml}\r\n--{boundary}--\r\n")));
		let png = b"\x89PNG\r\n\x1a\n\0\xff";
		let (kind, body) = multipart(17, "retriever.png", "QR", png, None)?;
		let boundary = kind.strip_prefix("multipart/form-data; boundary=").unwrap();
		assert!(
			body.ends_with(
				&[
					b"Content-Type: image/png\r\n\r\n".as_slice(),
					png,
					format!("\r\n--{boundary}--\r\n").as_bytes()
				]
				.concat()
			)
		);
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

	#[tokio::test]
	async fn bot_api_round_trip_polls_and_transfers_documents() -> Result<()> {
		use hyper::{Response, body::Incoming, server::conn::http1, service::service_fn};
		use hyper_util::rt::TokioIo;
		use tokio::io::DuplexStream;
		use tokio::sync::mpsc;

		struct Local(mpsc::UnboundedSender<DuplexStream>);
		impl Connector for Local {
			async fn open(&self, url: &Url) -> Result<crate::BoxIo> {
				assert_eq!(url.as_str(), "https://api.telegram.org/");
				let (client, server) = tokio::io::duplex(8192);
				self.0.send(server)?;
				Ok(Box::new(client))
			}
		}

		let (tx, mut rx) = mpsc::unbounded_channel();
		let api = Client::new(Zeroizing::new("0:fixture".into()), Arc::new(Local(tx)))?;
		let client = async {
			let updates = api
				.call("getUpdates", json!({"offset":7,"timeout":30}))
				.await?;
			assert_eq!(updates[0]["update_id"], 8);
			let file = api.download("config").await?;
			assert_eq!(file.as_str(), "test: 42\n");
			api.upload(17, "config.yaml", "YAML", file.as_bytes(), None)
				.await?;
			let edit = json!({"chat_id":17,"message_id":19,"text":"Меню",
				"reply_markup":{"inline_keyboard":[[{"text":"Отмена","callback_data":"cancel"}]]}});
			api.call("editMessageText", edit.clone()).await?;
			assert_eq!(api.call("editMessageText", edit.clone()).await?, true);
			for id in [21, 22] {
				assert_eq!(
					api.call("editMessageText", edit.clone()).await?["message_id"],
					id
				);
			}
			assert!(api.call("editMessageText", edit.clone()).await.is_err());
			assert!(api.call("editMessageText", edit.clone()).await.is_err());
			let error = api.call("editMessageText", edit).await.unwrap_err();
			assert!(!format!("{error:#}").contains("fixture"));
			let error = api.download("invalid").await.unwrap_err();
			assert!(!format!("{error:#}").contains("fixture"));
			Ok::<_, anyhow::Error>(())
		};
		let server = async {
			for (path, response) in [
				(
					"/bot0:fixture/getUpdates",
					r#"{"ok":true,"result":[{"update_id":8}]}"#,
				),
				(
					"/bot0:fixture/getFile",
					r#"{"ok":true,"result":{"file_path":"docs/a.yaml"}}"#,
				),
				("/file/bot0:fixture/docs/a.yaml", "test: 42\n"),
				("/bot0:fixture/sendDocument", r#"{"ok":true,"result":{}}"#),
				(
					"/bot0:fixture/editMessageText",
					r#"{"ok":true,"result":{"message_id":19}}"#,
				),
				(
					"/bot0:fixture/editMessageText",
					r#"{"ok":false,"description":"Bad Request: message is not modified: same text"}"#,
				),
				(
					"/bot0:fixture/editMessageText",
					r#"{"ok":false,"description":"Bad Request: message to edit not found"}"#,
				),
				(
					"/bot0:fixture/sendMessage",
					r#"{"ok":true,"result":{"message_id":21}}"#,
				),
				(
					"/bot0:fixture/editMessageText",
					r#"{"ok":false,"description":"Bad Request: message can't be edited"}"#,
				),
				(
					"/bot0:fixture/sendMessage",
					r#"{"ok":true,"result":{"message_id":22}}"#,
				),
				(
					"/bot0:fixture/editMessageText",
					r#"{"ok":false,"description":"Bad Request: message to edit not found"}"#,
				),
				(
					"/bot0:fixture/sendMessage",
					r#"{"ok":false,"description":"Bad Request: message to edit not found"}"#,
				),
				(
					"/bot0:fixture/editMessageText",
					r#"{"ok":false,"error_code":403,"description":"Bad Request: message can't be edited"}"#,
				),
				(
					"/bot0:fixture/editMessageText",
					r#"{"ok":false,"description":"Bad Request: fixture"}"#,
				),
				(
					"/bot0:fixture/getFile",
					r#"{"ok":true,"result":{"file_path":"../fixture"}}"#,
				),
			] {
				let socket = rx.recv().await.context("missing API request")?;
				let service = service_fn(|request: Request<Incoming>| async move {
					assert_eq!(request.uri().path(), path);
					assert_eq!(request.headers()[header::HOST], API_HOST);
					assert_eq!(
						request.method(),
						if path.starts_with("/file/") {
							"GET"
						} else {
							"POST"
						}
					);
					let body = to_bytes(Body::new(request.into_body()), 8192).await?;
					if path.ends_with("getUpdates") {
						assert_eq!(
							serde_json::from_slice::<Value>(&body)?,
							json!({"offset":7,"timeout":30})
						);
					} else if path.ends_with("sendDocument") {
						assert!(std::str::from_utf8(&body)?.contains("test: 42\n"));
					}
					let mut reply = Response::new(Body::from(response));
					if path.ends_with("editMessageText") || path.ends_with("sendMessage") {
						let data = serde_json::from_slice::<Value>(&body)?;
						assert_eq!(data["chat_id"], 17);
						assert_eq!(data["text"], "Меню");
						assert_eq!(
							data["reply_markup"]["inline_keyboard"][0][0]["callback_data"],
							"cancel"
						);
						if path.ends_with("editMessageText") {
							assert_eq!(data["message_id"], 19);
						} else {
							assert!(data.get("message_id").is_none());
						}
						if response.contains(r#""ok":false"#) {
							*reply.status_mut() = if response.contains(r#""error_code":403"#) {
								hyper::StatusCode::FORBIDDEN
							} else {
								hyper::StatusCode::BAD_REQUEST
							};
						}
					}
					Ok::<_, anyhow::Error>(reply)
				});
				http1::Builder::new()
					.serve_connection(TokioIo::new(socket), service)
					.await?;
			}
			Ok::<_, anyhow::Error>(())
		};
		timeout(Duration::from_secs(5), async {
			tokio::try_join!(server, client)
		})
		.await??;
		Ok(())
	}
}
