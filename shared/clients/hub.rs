use super::*;
use retriever_core::catalog::{self, Catalog, Kind, Service};
use std::time::Duration;

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connection {
	pub url: String,
	pub token: String,
	pub ca_file: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Snapshot {
	pub connection: Connection,
	pub catalog: Catalog,
}

impl Connection {
	pub async fn fetch(&self) -> Result<Snapshot> {
		let endpoint = catalog::endpoint(&self.url, &self.token).map_err(|_| {
			anyhow::anyhow!(t(
				"Проверьте HTTPS-адрес Hub и токен чтения",
				"Check the Hub HTTPS URL and read token",
				"请检查 Hub HTTPS 地址和读取令牌"
			))
		})?;
		let mut builder = reqwest::Client::builder()
			.no_proxy()
			.https_only(true)
			.http1_only()
			.redirect(reqwest::redirect::Policy::none())
			.timeout(Duration::from_secs(12));
		if !self.ca_file.is_empty() {
			let path = Path::new(&self.ca_file);
			ensure!(
				path.is_absolute(),
				t(
					"Укажите абсолютный путь к PEM",
					"Enter an absolute path to the PEM file",
					"请输入 PEM 文件的绝对路径"
				)
			);
			let meta = tokio::fs::metadata(path).await.context(t(
				"Не удалось открыть файл CA",
				"Could not open CA file",
				"无法打开 CA 文件",
			))?;
			ensure!(
				meta.is_file() && meta.len() <= 1024 * 1024,
				t(
					"Ожидался файл CA до 1 МиБ",
					"Expected a CA file of at most 1 MiB",
					"CA 文件不能超过 1 MiB"
				)
			);
			let pem = tokio::fs::read(path).await.context(t(
				"Не удалось прочитать файл CA",
				"Could not read CA file",
				"无法读取 CA 文件",
			))?;
			let certs = reqwest::Certificate::from_pem_bundle(&pem).context(t(
				"Проверьте формат PEM",
				"Check PEM format",
				"请检查 PEM 格式",
			))?;
			ensure!(
				!certs.is_empty(),
				t(
					"В файле CA нет сертификатов",
					"No certificates in the CA file",
					"CA 文件中没有证书"
				)
			);
			builder = builder.tls_certs_only(certs);
		}
		let mut response = builder
			.build()?
			.get(endpoint)
			.bearer_auth(&self.token)
			.send()
			.await
			.map_err(|_| {
				anyhow::anyhow!(t(
					"Нет связи с Hub. Проверьте адрес и сертификат",
					"Cannot connect to Hub. Check the address and certificate",
					"无法连接到 Hub。请检查地址和证书"
				))
			})?;
		let status = response.status();
		ensure!(
			status == reqwest::StatusCode::OK,
			"Hub · HTTP {}",
			status.as_u16()
		);
		ensure!(
			response
				.content_length()
				.is_none_or(|n| n <= catalog::MAX_BYTES as u64),
			t(
				"Слишком большой ответ Hub",
				"Hub response too large",
				"Hub 响应过大"
			)
		);
		let mut body = Vec::new();
		while let Some(chunk) = response.chunk().await.context(t(
			"Загрузка каталога прервалась",
			"Catalog download interrupted",
			"目录下载中断",
		))? {
			ensure!(
				body.len() + chunk.len() <= catalog::MAX_BYTES,
				t(
					"Слишком большой ответ Hub",
					"Hub response too large",
					"Hub 响应过大"
				)
			);
			body.extend_from_slice(&chunk);
		}
		let catalog = Catalog::decode(&body).map_err(|_| {
			anyhow::anyhow!(t(
				"Некорректный каталог Hub",
				"Invalid Hub catalog",
				"Hub 目录无效"
			))
		})?;
		Ok(Snapshot {
			connection: self.clone(),
			catalog,
		})
	}
}

impl Snapshot {
	pub fn service(&self, name: &str) -> Option<&Service> {
		self.catalog.services.iter().find(|s| s.name == name)
	}
}

// В мастер передаётся только адрес. Даже если Hub и зеркало имеют общий домен,
// у них остаются разные реквизиты.
pub fn choice(
	service: &Service,
	tool: Tool,
	mirror: bool,
	proxy: bool,
	template: bool,
) -> Option<String> {
	let url = &service.url;
	if service.kind == Kind::Mirror {
		return (mirror && (!(template || tool == Tool::Nuget) || url.starts_with("https://")))
			.then(|| url.clone());
	}
	if !proxy {
		return None;
	}
	let addr = if tool == Tool::Gradle {
		url.replacen("socks5h://", "socks5://", 1)
	} else {
		url.clone()
	};
	let form = Form {
		proxy: addr.clone(),
		..Default::default()
	};
	form.proxy_url(tool).ok().flatten().map(|_| addr)
}

#[cfg(test)]
mod tests {
	use super::*;
	use base64::{Engine as _, engine::general_purpose::STANDARD};
	use retriever_core::engine::{Engine, document};

	#[tokio::test]
	async fn desktop_reads_only_its_grants_and_refreshes_after_hub_reload() -> Result<()> {
		retriever_core::init();
		let temp = tempfile::tempdir()?;
		let cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()])?;
		let pem = |name: &str, label: &str, bytes: &[u8]| -> Result<String> {
			let path = temp.path().join(name);
			fs::write(
				&path,
				format!(
					"-----BEGIN {label}-----\n{}\n-----END {label}-----\n",
					STANDARD.encode(bytes)
				),
			)?;
			Ok(path.display().to_string())
		};
		let ca = pem("chain.pem", "CERTIFICATE", cert.cert.der().as_ref())?;
		let key = pem("key.pem", "PRIVATE KEY", &cert.signing_key.serialize_der())?;
		let addr = tokio::net::TcpListener::bind("127.0.0.1:0")
			.await?
			.local_addr()?;
		let mut connection = Connection {
			url: format!("https://{addr}"),
			token: "catalog-fixture-1234567890".into(),
			ca_file: String::new(),
		};
		let draft = |port, grant: &str| {
			document(&format!(
				r#"
management:
  hub:
    listen: '{addr}'
    tls: {{mode: manual, cert: '{ca}', key: '{key}'}}
    services:
      - {{name: repo, type: mirror, url: 'https://mirror.example.com'}}
      - {{name: home, type: proxy, url: 'http://10.1.1.1:{port}'}}
    readers:
      - {{name: laptop, token: catalog-fixture-1234567890, services: [{grant}]}}
      - {{name: ci, token: ci-fixture-1234567890, services: [repo]}}
"#
			))
		};
		let engine = Engine::start(draft(3128, "home")?).await?;
		assert!(connection.fetch().await.is_err());
		connection.ca_file = ca.clone();
		let first = connection.fetch().await?;
		assert_eq!(first.catalog.services.len(), 1);
		assert_eq!(first.service("home").unwrap().url, "http://10.1.1.1:3128");
		assert!(first.service("repo").is_none());
		engine.apply(draft(8000, "home,repo")?, false).await?;
		let second = connection.fetch().await?;
		assert_eq!(second.service("home").unwrap().url, "http://10.1.1.1:8000");
		assert!(second.service("repo").is_some());
		engine.apply(draft(8000, "")?, false).await?;
		assert!(connection.fetch().await?.catalog.services.is_empty());
		connection.token = "ci-fixture-1234567890".into();
		assert_eq!(connection.fetch().await?.catalog.services[0].name, "repo");
		connection.token = "unknown-fixture-1234567890".into();
		let Err(e) = connection.fetch().await else {
			panic!("unrecognized reader")
		};
		assert!(e.to_string().contains("401") && !e.to_string().contains(&connection.token));
		engine.stop().await
	}

	#[test]
	fn validate_before_offering_addresses() -> Result<()> {
		for body in [
			r#"{"services":[{"name":"ex","type":"proxy","url":"http://user:pass@home"}]}"#,
			r#"{"services":[{"name":"ex","type":"mirror","url":"https://host/../"}]}"#,
			r#"{"services":[{"name":"ex","type":"proxy","url":"file:///tmp/test"}]}"#,
			r#"{"services":[{"name":"ex","type":"proxy","url":"http://host","token":"hidden"}]}"#,
			r#"{"services":[{"name":"ex","type":"proxy","url":"http://host"},{"name":"EX","type":"mirror","url":"https://host"}]}"#,
			r#"{"services":[],"clients":[]}"#,
		] {
			assert!(Catalog::decode(body.as_bytes()).is_err());
		}
		assert!(Catalog::decode(&vec![0; catalog::MAX_BYTES + 1]).is_err());
		let proxy = Service {
			name: "home".into(),
			kind: Kind::Proxy,
			url: "socks5h://home:1080".into(),
		};
		assert!(choice(&proxy, Tool::Npm, true, true, false).is_none());
		assert_eq!(
			choice(&proxy, Tool::Gradle, true, true, false).as_deref(),
			Some("socks5://home:1080")
		);
		assert_eq!(
			choice(&proxy, Tool::Docker, false, true, false).as_deref(),
			Some(proxy.url.as_str())
		);
		let mirror = Service {
			name: "repo".into(),
			kind: Kind::Mirror,
			url: "https://repo.example.com".into(),
		};
		assert!(choice(&mirror, Tool::Docker, false, true, false).is_none());
		assert!(choice(&mirror, Tool::Npm, true, false, true).is_some());
		Ok(())
	}
}
