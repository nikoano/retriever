use crate::{language::t, tr};
// Канал обновлений использует исходный профиль и не открывает его входы или обратные порты.
use crate::{
	config::{self, Login, Upstream},
	net::{self, Network},
	proxy,
};
use anyhow::{Context, Result, bail, ensure};
use axum::body::{Body, to_bytes};
use futures_util::StreamExt;
use hyper::{Request, StatusCode, header};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{path::Path, sync::Arc, time::Duration};
use tokio::{io::AsyncWriteExt, time::timeout};
use tokio_util::task::AbortOnDropHandle;
use url::{Position, Url};

pub const REPOSITORY: &str = "nikoano/retriever";
pub const DAY: Duration = Duration::from_secs(24 * 3600);
const MANIFEST_LIMIT: usize = 1024 * 1024;
const ASSET_LIMIT: u64 = 512 * 1024 * 1024;

#[derive(Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
	#[default]
	Auto,
	Direct,
	Upstreams,
}

#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
	pub enabled: bool,
	pub transport: Transport,
	pub via: Option<Vec<String>>,
	pub mirror: Option<String>,
	pub auth: Option<Login>,
}
impl Default for Config {
	fn default() -> Self {
		Self {
			enabled: true,
			transport: Transport::Auto,
			via: None,
			mirror: None,
			auth: None,
		}
	}
}

impl Config {
	pub(crate) fn validate(&self, names: &[String]) -> Result<()> {
		if let Some(mirror) = &self.mirror {
			mirror_base(mirror)?;
		}
		if let Some(login) = &self.auth {
			ensure!(
				self.mirror.is_some(),
				"updates.auth requires updates.mirror"
			);
			login.validate()?;
		}
		ensure!(
			self.transport != Transport::Direct || self.via.is_none(),
			"updates.via is incompatible with direct"
		);
		ensure!(
			self.transport != Transport::Upstreams || !names.is_empty(),
			"updates.transport requires upstreams"
		);
		config::resolve(names, self.via.as_deref()).context("updates.via")?;
		Ok(())
	}
}

pub fn mirror_base(mirror: &str) -> Result<Url> {
	let url = Url::parse(mirror).context(t(
		"Некорректный адрес зеркала обновлений",
		"Invalid update mirror URL",
		"更新镜像地址无效",
	))?;
	net::doctor::validate(&url)?;
	ensure!(
		url.query().is_none(),
		t(
			"Зеркало обновлений не должно содержать параметры",
			"Update mirror URL must not contain query parameters",
			"更新镜像地址不能包含查询参数"
		)
	);
	Ok(Url::parse(&format!(
		"{}/",
		url.as_str().trim_end_matches('/')
	))?)
}

pub fn version(text: &str) -> Result<Version> {
	let v = Version::parse(text).context(t(
		"Ожидается стабильная версия X.Y.Z",
		"Expected a stable version X.Y.Z",
		"应为稳定版本 X.Y.Z",
	))?;
	ensure!(
		v.pre.is_empty() && v.build.is_empty(),
		t(
			"Ожидается стабильная версия X.Y.Z",
			"Expected a stable version X.Y.Z",
			"应为稳定版本 X.Y.Z"
		)
	);
	Ok(v)
}

fn latest(data: &[u8], github: bool) -> Result<Version> {
	let value;
	let tag = if github {
		value = serde_json::from_slice::<serde_json::Value>(data)?;
		ensure!(
			value["draft"] == false && value["prerelease"] == false,
			t(
				"Ожидается стабильный выпуск",
				"Expected a stable release",
				"应为稳定版本"
			)
		);
		value["tag_name"].as_str().context(t(
			"Нет тега выпуска",
			"Missing release tag",
			"缺少发布标签",
		))?
	} else {
		std::str::from_utf8(data)?.trim()
	};
	version(tag.strip_prefix('v').context(t(
		"Ожидается тег vX.Y.Z",
		"Expected a vX.Y.Z tag",
		"应为 vX.Y.Z 标签",
	))?)
}

pub struct Client {
	pub options: Config,
	net: Arc<Network>,
	tls: tokio_rustls::TlsConnector,
	routed: bool,
}

impl Drop for Client {
	fn drop(&mut self) {
		self.net.shutdown.cancel(true);
	}
}

impl Client {
	pub fn mobile(link: &str, options: Config) -> Result<Self> {
		let mut cfg = if link.is_empty() || options.transport == Transport::Direct {
			crate::Config::default()
		} else {
			let doc = crate::profile::mobile_document(link, "", "")?;
			Self::config(&doc)?
		};
		cfg.updates = options;
		Self::new(cfg)
	}

	pub fn new(mut cfg: crate::Config) -> Result<Self> {
		cfg.updates.validate(&cfg.names)?;
		crate::runtime::disable_forwards(&mut cfg);
		let routed = cfg.updates.transport != Transport::Direct && !cfg.names.is_empty();
		let exits = if routed {
			let indices = config::resolve(&cfg.names, cfg.updates.via.as_deref())?;
			let mut entries: Vec<_> = cfg.upstreams.into_iter().map(Some).collect();
			indices
				.into_iter()
				.map(|i| entries[i].take().unwrap())
				.collect()
		} else {
			vec![Upstream::Direct]
		};
		let net = Network::new(exits, false, false, false, &cfg.dns)?;
		Ok(Self {
			net,
			options: cfg.updates,
			tls: net::client_tls(None)?,
			routed,
		})
	}

	pub fn load(path: Option<&Path>) -> Result<Self> {
		let doc = config::read_document(path, &[], false, &["updates", "upstreams", "dns"])?;
		Client::new(Client::config(&doc)?)
	}

	pub fn config(doc: &noyalib::Value) -> Result<crate::Config> {
		let cfg = config::decode(doc)?;
		cfg.dns.validate()?;
		cfg.validate_upstreams()?;
		Ok(cfg)
	}

	// Для внешних клиентов (Cosign, Desktop) открываем на время операции
	// случайный локальный порт с одноразовыми реквизитами.
	pub async fn proxy(&self) -> Result<Option<String>> {
		if !self.routed {
			return Ok(None);
		}
		let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
		let password = uuid::Uuid::new_v4().simple().to_string();
		let proxy = format!("http://update:{password}@{}", socket.local_addr()?);
		let app = proxy::App::Http(
			Some(Login {
				username: "update".into(),
				password,
			}),
			None,
		);
		let accept = proxy::Accept::new(&config::Tls::Off)?;
		let net = self.net.clone();
		self.net.shutdown.spawn(async move {
			let _ = proxy::serve_listener(socket, accept, app, net).await;
		});
		Ok(Some(proxy))
	}

	pub fn root(&self) -> Result<Url> {
		let host = match &self.options.mirror {
			Some(s) => mirror_base(s)?,
			None => Url::parse("https://github.com/")?,
		};
		Ok(host.join(&format!("{REPOSITORY}/releases/"))?)
	}

	async fn get(&self, mut url: Url) -> Result<Body> {
		for _ in 0..6 {
			let mut req = Request::get(&url[Position::BeforePath..])
				.header(
					header::HOST,
					&url[Position::BeforeHost..Position::AfterPort],
				)
				.header(
					header::USER_AGENT,
					concat!("Retriever/", env!("CARGO_PKG_VERSION")),
				)
				.header(header::CONNECTION, "close");
			if let Some(login) = &self.options.auth {
				ensure!(
					self.options.mirror.is_some() && self.root()?.origin() == url.origin(),
					t(
						"Неверный адрес зеркала",
						"Invalid mirror URL",
						"镜像地址无效"
					)
				);
				req = req.header(header::AUTHORIZATION, net::basic(login));
			}
			let socket = self
				.net
				.agent_socket(&url, &self.tls, true)
				.await
				.context(t(
					"Ошибка подключения к источнику обновлений",
					"Could not connect to the update source",
					"连接更新源失败",
				))?
				.context(t(
					"Нет соединения с источником обновлений",
					"No connection to the update source",
					"无法连接到更新源",
				))?;
			let response = net::exchange(socket, req.body(Body::empty())?).await?;
			if response.status().is_redirection() {
				let next = url.join(
					response
						.headers()
						.get(header::LOCATION)
						.context(t(
							"Нет адреса перенаправления",
							"Missing redirect URL",
							"缺少重定向地址",
						))?
						.to_str()?,
				)?;
				net::doctor::validate(&next)?;
				ensure!(
					next.origin() == url.origin()
						|| (self.options.mirror.is_none()
							&& next.port().is_none()
							&& matches!(
								next.host_str(),
								Some(
									"github.com"
										| "release-assets.githubusercontent.com"
										| "objects.githubusercontent.com"
										| "github-releases.githubusercontent.com"
								)
							)),
					t(
						"Недопустимый адрес перенаправления",
						"Invalid redirect URL",
						"重定向地址无效"
					)
				);
				url = next;
				continue;
			}
			ensure!(
				response.status() == StatusCode::OK,
				tr!(
					"Источник обновлений вернул HTTP {}",
					"Update source returned HTTP {}",
					"更新源返回 HTTP {}",
					response.status()
				)
			);
			return Ok(Body::new(response.into_body()));
		}
		bail!(t(
			"Слишком много перенаправлений",
			"Too many redirects",
			"重定向次数过多"
		))
	}

	pub async fn available(&self) -> Result<Option<Version>> {
		let github = self.options.mirror.is_none();
		let url = if github {
			Url::parse(&format!(
				"https://api.github.com/repos/{REPOSITORY}/releases/latest"
			))?
		} else {
			self.root()?.join("latest/download/latest.txt")?
		};
		let data = timeout(Duration::from_secs(30), async {
			Ok::<_, anyhow::Error>(to_bytes(self.get(url).await?, MANIFEST_LIMIT).await?)
		})
		.await
		.context(t(
			"Истёк срок проверки обновлений",
			"Update check timed out",
			"检查更新超时",
		))??;
		let v = latest(&data, github)?;
		Ok((v > version(env!("CARGO_PKG_VERSION"))?).then_some(v))
	}

	// Проверка издателя выполняется до установки (Cosign либо сертификат APK).
	pub async fn download(&self, desired: &str, asset: &str, dest: &Path) -> Result<()> {
		let v = version(desired)?;
		ensure!(
			v > version(env!("CARGO_PKG_VERSION"))?,
			t(
				"Версия не новее установленной",
				"Version is not newer than the installed one",
				"版本不高于已安装的版本"
			)
		);
		ensure!(
			asset.starts_with("retriever-")
				&& asset
					.bytes()
					.all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b)),
			t("Некорректное имя файла", "Invalid filename", "文件名无效")
		);
		let base = self.root()?.join(&format!("download/v{v}/"))?;
		timeout(Duration::from_secs(600), async {
			let sums = to_bytes(self.get(base.join("SHA256SUMS")?).await?, MANIFEST_LIMIT).await?;
			let hash = checksum(std::str::from_utf8(&sums)?, asset)?;
			let mut body = self.get(base.join(asset)?).await?.into_data_stream();
			let mut file = tokio::fs::File::create_new(dest).await?;
			let mut sha = Sha256::new();
			let mut size = 0;
			while let Some(chunk) = body.next().await {
				let chunk = chunk?;
				size += chunk.len() as u64;
				ensure!(
					size <= ASSET_LIMIT,
					t("Слишком большой пакет", "Package too large", "软件包过大")
				);
				sha.update(&chunk);
				file.write_all(&chunk).await?;
			}
			ensure!(
				size > 0 && sha.finalize().as_slice() == hash,
				t(
					"Не совпала контрольная сумма пакета",
					"Package checksum mismatch",
					"软件包校验和不匹配"
				)
			);
			file.sync_all().await?;
			Ok(())
		})
		.await
		.context(t(
			"Истёк срок загрузки обновления",
			"Update download timed out",
			"下载更新超时",
		))?
	}

	pub async fn signature(&self, v: &Version, asset: &str) -> Result<Vec<u8>> {
		let url = self
			.root()?
			.join(&format!("download/v{v}/{asset}.sigstore.json"))?;
		Ok(timeout(Duration::from_secs(60), async {
			Ok::<_, anyhow::Error>(to_bytes(self.get(url).await?, MANIFEST_LIMIT).await?)
		})
		.await??
		.to_vec())
	}
}

fn checksum(text: &str, asset: &str) -> Result<[u8; 32]> {
	let mut matches = text
		.lines()
		.filter_map(|line| line.split_once("  "))
		.filter(|(_, name)| *name == asset);
	let (hash, _) = matches.next().context(t(
		"Нет контрольной суммы пакета",
		"Missing package checksum",
		"缺少软件包校验和",
	))?;
	let mut bytes = [0; 32];
	ensure!(
		matches.next().is_none()
			&& hash.len() == 64
			&& base16ct::mixed::decode(hash, &mut bytes).is_ok(),
		t(
			"Некорректная контрольная сумма",
			"Invalid checksum",
			"校验和无效"
		)
	);
	Ok(bytes)
}

pub(crate) fn monitor(
	doc: noyalib::Value,
	metrics: Arc<crate::metrics::Metrics>,
) -> AbortOnDropHandle<()> {
	AbortOnDropHandle::new(tokio::spawn(async move {
		// Проверка не задерживает запуск и короткие однократные команды.
		tokio::time::sleep(Duration::from_secs(60)).await;
		loop {
			let result = async {
				let client = Client::new(Client::config(&doc)?)?;
				client.available().await
			}
			.await;
			match result {
				Ok(version) => {
					let next = version.map(|v| v.to_string());
					let mut current = metrics.available_update.lock().unwrap();
					if next != *current
						&& let Some(v) = &next
					{
						tracing::info!(
							"{}",
							tr!(
								"Доступна новая версия Retriever {v} (установлена {})",
								"Retriever {v} available (installed: {})",
								"Retriever {v} 可用（已安装 {}）",
								env!("CARGO_PKG_VERSION")
							)
						);
					}
					*current = next;
				}
				Err(_) => tracing::warn!(
					"{}",
					t(
						"Не удалось проверить обновления Retriever",
						"Could not check for Retriever updates",
						"检查 Retriever 更新失败"
					)
				),
			}
			tokio::time::sleep(DAY).await;
		}
	}))
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::net::SocketAddr;
	use tokio::{
		io::AsyncReadExt,
		net::{TcpListener, TcpStream},
	};

	fn client(yaml: &str) -> Result<Client> {
		Client::new(Client::config(&noyalib::from_str(yaml)?)?)
	}

	#[test]
	fn installation_reads_only_the_route() -> Result<()> {
		let temp = tempfile::tempdir()?;
		let file = temp.path().join("config.yaml");
		std::fs::write(
			&file,
			"mirror: {auth: {password: '${UNSET_UPDATE_FIXTURE}'}}\nupdates: {transport: upstreams}\nupstreams: [{type: direct}]",
		)?;
		assert!(Client::load(Some(&file))?.routed);
		Ok(())
	}

	#[test]
	fn stable_releases_only() -> Result<()> {
		assert!(latest(b"v1.10.0\n", false)? > version("1.9.9")?);
		assert_eq!(
			latest(
				br#"{"tag_name":"v3.0.0","draft":false,"prerelease":false}"#,
				true
			)?,
			version("3.0.0")?
		);
		for text in [
			"1.0.0",
			"v1.0.1-dev",
			"v0.1.1+meta",
			"v1.03.1",
			"v1.2.3/../test",
			"v1.2.3\nv1.0.0",
		] {
			assert!(latest(text.as_bytes(), false).is_err());
		}
		for (draft, pre) in [(true, false), (false, true)] {
			let doc = serde_json::json!({"tag_name":"v9.0.0","draft":draft,"prerelease":pre});
			assert!(latest(doc.to_string().as_bytes(), true).is_err());
		}
		Ok(())
	}

	#[test]
	fn exact_manifest_entry_is_required() -> Result<()> {
		let hash = "45".repeat(32);
		let entry = format!("{hash}  retriever-android.apk\n");
		assert_eq!(checksum(&entry, "retriever-android.apk")?, [0x45; 32]);
		for bad in [
			entry.repeat(2),
			entry.replace("apk", "apk.tmp"),
			entry.replace('4', "g"),
			entry[2..].to_string(),
		] {
			assert!(checksum(&bad, "retriever-android.apk").is_err());
		}
		Ok(())
	}

	#[test]
	fn mirror_and_transport_settings() -> Result<()> {
		for bad in [
			"http://localhost",
			"https://u:pass@example.org",
			"https://example.org?a",
			"https://example.org/#x",
			"file:///tmp",
		] {
			assert!(mirror_base(bad).is_err());
		}
		for bad in [
			"{transport: upstreams}",
			"{transport: direct,via: [one]}",
			"{via: [missing]}",
			"{via: []}",
			"{auth: {username: user,password: pass}}",
			"{transport: invalid}",
		] {
			assert!(client(&format!("updates: {bad}")).is_err());
		}
		let direct = client("updates: {mirror: https://mirror.example.org/github/}")?;
		assert!(!direct.routed);
		assert_eq!(
			direct.root()?.as_str(),
			"https://mirror.example.org/github/nikoano/retriever/releases/"
		);
		let base = "upstreams: [{name: relay, type: http, address: '127.0.0.1:1'}, {name: other, type: direct}]";
		assert!(client(base)?.routed);
		assert!(!client(&format!("{base}\nupdates: {{transport: direct}}"))?.routed);
		assert!(client(&format!("{base}\nupdates: {{via: [relay,relay]}}")).is_err());
		assert!(
			Client::mobile(
				"",
				Config {
					transport: Transport::Upstreams,
					..Default::default()
				}
			)
			.is_err()
		);
		Ok(())
	}

	#[tokio::test]
	async fn mirror_download_is_bound_to_the_checked_tag_and_checksum() -> Result<()> {
		use tokio_rustls::{
			TlsAcceptor,
			rustls::{ServerConfig, pki_types::PrivatePkcs8KeyDer},
		};
		let temp = tempfile::tempdir()?;
		let cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()])?;
		let ca = temp.path().join("ca.pem");
		std::fs::write(&ca, cert.cert.pem())?;
		let acceptor = TlsAcceptor::from(Arc::new(
			ServerConfig::builder_with_provider(crate::provider())
				.with_safe_default_protocol_versions()?
				.with_no_client_auth()
				.with_single_cert(
					vec![cert.cert.der().clone()],
					PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()).into(),
				)?,
		));
		let listener = TcpListener::bind("127.0.0.1:0").await?;
		let mut client = client(&format!(
			"updates: {{mirror: 'https://{}', auth: {{username: reader,password: secret}}}}",
			listener.local_addr()?
		))?;
		client.tls = net::client_tls(Some(&ca))?;
		let asset = "retriever-android.apk";
		let server = async {
			let manifest = format!(
				"{}  {asset}\n",
				base16ct::lower::encode_string(&Sha256::digest(b"package"))
			);
			let prefix = "/nikoano/retriever/releases";
			for (file, body) in [
				("latest/download/latest.txt", "v99.0.0\n"),
				("download/v99.0.0/SHA256SUMS", &manifest),
				("download/v99.0.0/retriever-android.apk", "package"),
				(
					"download/v99.0.0/retriever-android.apk.sigstore.json",
					"bundle",
				),
				("download/v99.0.0/SHA256SUMS", &manifest),
				("download/v99.0.0/retriever-android.apk", "tampered"),
				("latest/download/latest.txt", "redirect"),
				("latest/download/latest.txt", "missing"),
				("latest/download/latest.txt", "failure"),
			] {
				let mut conn = acceptor.accept(listener.accept().await?.0).await?;
				let mut request = Vec::new();
				while !request.ends_with(b"\r\n\r\n") {
					request.push(conn.read_u8().await?);
				}
				let request = std::str::from_utf8(&request)?;
				assert!(request.starts_with(&format!("GET {prefix}/{file} HTTP/1.1")));
				assert!(request.contains("Basic cmVhZGVyOnNlY3JldA=="));
				let status = match body {
					"redirect" => "302 Found\r\nLocation: https://other.example.org/",
					"missing" => "302 Found",
					"failure" => "503 Service Unavailable",
					_ => "200 OK",
				};
				conn.write_all(
					format!(
						"HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n{body}",
						body.len()
					)
					.as_bytes(),
				)
				.await?;
				conn.shutdown().await?;
			}
			Ok::<_, anyhow::Error>(())
		};
		let receive = async {
			let v = client.available().await?.unwrap();
			let apk = temp.path().join("test.apk");
			assert!(client.download("0.0.1", asset, &apk).await.is_err());
			client.download(&v.to_string(), asset, &apk).await?;
			assert_eq!(std::fs::read(apk)?, b"package");
			assert_eq!(client.signature(&v, asset).await?, b"bundle");
			assert!(
				client
					.download(&v.to_string(), asset, &temp.path().join("bad.apk"))
					.await
					.is_err()
			);
			assert!(
				client
					.available()
					.await
					.unwrap_err()
					.to_string()
					.contains("перенаправления")
			);
			use crate::language::Language;
			for (lang, expected) in [
				(Language::En, "Missing redirect URL"),
				(Language::Zh, "更新源返回 HTTP 503"),
			] {
				let message = lang
					.scope(client.available())
					.await
					.unwrap_err()
					.to_string();
				assert!(
					message.starts_with(expected) && !message.contains("secret"),
					"{message}"
				);
			}
			Ok::<_, anyhow::Error>(())
		};
		timeout(Duration::from_secs(8), async {
			tokio::try_join!(server, receive)
		})
		.await??;
		Ok(())
	}

	#[tokio::test]
	async fn requests_retain_route_order_and_never_add_a_direct_exit() -> Result<()> {
		let dest = TcpListener::bind("127.0.0.1:0").await?;
		let first = TcpListener::bind("127.0.0.1:0").await?;
		let second = TcpListener::bind("127.0.0.1:0").await?;
		let address = dest.local_addr()?;
		let cfg=format!("updates: {{transport: upstreams, via: [b, a], mirror: 'https://{address}', auth: {{username: reader,password: secret}}}}
upstreams:
- {{name: direct,type: direct}}
- {{name: a,type: http,address: '{}'}}
- {{name: b,type: http,address: '{}'}}",first.local_addr()?,second.local_addr()?);
		let client = client(&cfg)?;
		let reject = async |listener: &TcpListener| -> Result<()> {
			let (mut s, _) = listener.accept().await?;
			let mut buf = [0; 1024];
			let n = s.read(&mut buf).await?;
			let req = std::str::from_utf8(&buf[..n])?;
			assert!(req.starts_with(&format!("CONNECT {address} HTTP/1.1")));
			assert!(!req.to_ascii_lowercase().contains("authorization"));
			s.write_all(b"HTTP/1.1 503 Busy\r\nContent-Length: 0\r\n\r\n")
				.await?;
			Ok(())
		};
		let refused = async {
			reject(&second).await?;
			reject(&first).await
		};
		timeout(Duration::from_secs(5), async {
			tokio::select! {
				_ = dest.accept()=>panic!("unexpected direct connection"),
				result=async {tokio::join!(client.available(),refused)}=>{
					assert!(result.0.is_err());result.1
				}
			}
		})
		.await??;
		Ok(())
	}

	#[tokio::test]
	async fn proxy_requires_auth_and_closes_with_the_client() -> Result<()> {
		let client = client("upstreams: [{type: direct}]")?;
		let url = Url::parse(&client.proxy().await?.unwrap())?;
		let addr: SocketAddr = format!("127.0.0.1:{}", url.port().unwrap()).parse()?;
		let mut conn = TcpStream::connect(addr).await?;
		conn.write_all(b"CONNECT 127.0.0.1:1 HTTP/1.1\r\nHost: 127.0.0.1:1\r\n\r\n")
			.await?;
		let mut data = [0u8; 128];
		let n = timeout(Duration::from_secs(2), conn.read(&mut data)).await??;
		assert!(data[..n].starts_with(b"HTTP/1.1 407"));
		let shutdown = client.net.shutdown.clone();
		drop(client);
		timeout(Duration::from_secs(2), shutdown.drain()).await?;
		assert!(TcpStream::connect(addr).await.is_err());
		Ok(())
	}
}
