use crate::{
	config::{authority, supplied},
	engine,
	net::host_port,
	turn::{Transport, meeting::Provider},
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use noyalib::{DuplicateKeyPolicy, ParserConfig, Value};
use percent_encoding::percent_decode_str;
use serde::{Deserialize, Serialize};
use std::{
	collections::HashMap,
	net::{IpAddr, Ipv4Addr, SocketAddr},
};
use tokio_rustls::rustls::pki_types::ServerName;
use url::Url;
use zeroize::Zeroizing;

const PREFIX: &str = "retriever://v1/";
const LIMIT: usize = 16 * 1024;
const LISTEN: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 7890);

#[derive(Clone)]
pub struct Connection {
	pub label: String,
	pub yaml: String,
	pub link: String,
}

// Формат ссылки не должен автоматически получать новые возможности конфигурации.
#[derive(Deserialize, Serialize)]
#[serde(
	tag = "type",
	rename_all = "lowercase",
	rename_all_fields = "camelCase",
	deny_unknown_fields
)]
enum Exit {
	Socks5(Proxy),
	Http(Proxy),
	Https(Proxy),
	Ssh {
		host: String,
		#[serde(skip_serializing_if = "Option::is_none")]
		port: Option<u16>,
		username: String,
		private_key_content: String,
		server_host_key: String,
		#[serde(
			default,
			deserialize_with = "supplied",
			skip_serializing_if = "Option::is_none"
		)]
		https_relay: Option<Box<Relay>>,
		#[serde(
			default,
			deserialize_with = "supplied",
			skip_serializing_if = "Option::is_none"
		)]
		turn_relay: Option<Box<Turn>>,
	},
	Vless {
		address: String,
		uuid: String,
		#[serde(skip_serializing_if = "Option::is_none")]
		server_name: Option<String>,
		#[serde(skip_serializing_if = "Option::is_none")]
		flow: Option<String>,
		#[serde(skip_serializing_if = "Option::is_none")]
		reality: Option<Reality>,
		#[serde(
			default,
			deserialize_with = "supplied",
			skip_serializing_if = "Option::is_none"
		)]
		https_relay: Option<Box<Relay>>,
		#[serde(
			default,
			deserialize_with = "supplied",
			skip_serializing_if = "Option::is_none"
		)]
		turn_relay: Option<Box<Turn>>,
	},
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Proxy {
	address: String,
	#[serde(skip_serializing_if = "Option::is_none")]
	auth: Option<Auth>,
	#[serde(
		rename = "httpsRelay",
		default,
		deserialize_with = "supplied",
		skip_serializing_if = "Option::is_none"
	)]
	https_relay: Option<Box<Relay>>,
	#[serde(
		rename = "turnRelay",
		default,
		deserialize_with = "supplied",
		skip_serializing_if = "Option::is_none"
	)]
	turn_relay: Option<Box<Turn>>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Relay {
	address: String,
	#[serde(
		default,
		deserialize_with = "supplied",
		skip_serializing_if = "Option::is_none"
	)]
	ip: Option<IpAddr>,
	#[serde(
		default,
		deserialize_with = "supplied",
		skip_serializing_if = "Option::is_none"
	)]
	auth: Option<Auth>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Turn {
	#[serde(
		default,
		deserialize_with = "supplied",
		skip_serializing_if = "Option::is_none"
	)]
	address: Option<String>,
	#[serde(
		default,
		deserialize_with = "supplied",
		skip_serializing_if = "Option::is_none"
	)]
	ip: Option<IpAddr>,
	#[serde(
		default,
		deserialize_with = "supplied",
		skip_serializing_if = "Option::is_none"
	)]
	transport: Option<Transport>,
	peer: SocketAddr,
	private_key_content: String,
	public_key: String,
	#[serde(
		default,
		deserialize_with = "supplied",
		skip_serializing_if = "Option::is_none"
	)]
	auth: Option<Auth>,
	#[serde(
		default,
		deserialize_with = "supplied",
		skip_serializing_if = "Option::is_none"
	)]
	provider: Option<Provider>,
	#[serde(
		default,
		deserialize_with = "supplied",
		skip_serializing_if = "Option::is_none"
	)]
	meeting_link: Option<String>,
}

impl Turn {
	fn describe(&self, label: &mut String) -> Result<()> {
		use sha2::{Digest, Sha256};
		if let Some(provider) = self.provider {
			label.push_str(&format!(" · TURN · {}", provider.label()));
		} else {
			let address = self.address.as_deref().context("missing TURN address")?;
			let port = validate_address(address)?;
			let mode = match self.transport.unwrap_or_default() {
				Transport::Udp => "UDP",
				Transport::Tcp => "TCP",
				Transport::Tls => "TLS",
			};
			label.push_str(&format!(" · TURN/{mode} · {address}"));
			if let Some(ip) = self.ip {
				validate_address(&SocketAddr::new(ip, port).to_string())?;
				label.push_str(&format!(" ({ip})"));
			}
		}
		let fingerprint = Sha256::digest(&self.public_key);
		label.push_str(&format!(
			" → {} · {}",
			self.peer,
			base16ct::lower::encode_string(&fingerprint[..10])
		));
		Ok(())
	}
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Auth {
	username: String,
	password: String,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Reality {
	public_key: String,
	short_id: String,
}

fn validate_address(address: &str) -> Result<u16> {
	let (host, port) = authority(address)?;
	ServerName::try_from(host.as_str())?;
	ensure!(host_port(&host, port) == address, "invalid endpoint");
	let local = host.trim_end_matches('.').eq_ignore_ascii_case("localhost")
		|| host.parse::<IpAddr>().is_ok_and(|ip| {
			let ip = ip.to_canonical();
			ip.is_unspecified() || ip == LISTEN.ip()
		});
	ensure!(
		port != LISTEN.port() || !local,
		"upstream points to the local listener"
	);
	Ok(port)
}

impl Exit {
	fn turn_mut(&mut self) -> Option<&mut Turn> {
		match self {
			Self::Socks5(p) | Self::Http(p) | Self::Https(p) => p.turn_relay.as_deref_mut(),
			Self::Ssh { turn_relay, .. } | Self::Vless { turn_relay, .. } => {
				turn_relay.as_deref_mut()
			}
		}
	}

	fn connection(mut self) -> Result<Connection> {
		let json = Zeroizing::new(serde_json::to_string(&self)?);
		ensure!(!json.contains("${"), "environment reference");
		let link = format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(json.as_bytes()));
		ensure!(link.len() <= LIMIT, "link too long");

		let (kind, address) = match &self {
			Self::Socks5(p) => ("SOCKS5", p.address.clone()),
			Self::Http(p) => ("HTTP", p.address.clone()),
			Self::Https(p) => ("HTTPS", p.address.clone()),
			Self::Ssh { host, port, .. } => (
				"SSH",
				host_port(host, port.unwrap_or_else(crate::ssh::ssh_port)),
			),
			Self::Vless {
				address, reality, ..
			} => (
				if reality.is_some() {
					"VLESS REALITY"
				} else {
					"VLESS TLS"
				},
				address.clone(),
			),
		};
		validate_address(&address)?;
		let relay = match &self {
			Self::Socks5(p) | Self::Http(p) | Self::Https(p) => &p.https_relay,
			Self::Ssh { https_relay, .. } | Self::Vless { https_relay, .. } => https_relay,
		};
		let mut label = format!("{kind} · {address}");
		if let Some(relay) = relay {
			let port = validate_address(&relay.address)?;
			label.push_str(&format!(" · HTTPS CONNECT · {}", relay.address));
			if let Some(ip) = relay.ip {
				validate_address(&SocketAddr::new(ip, port).to_string())?;
				label.push_str(&format!(" ({ip})"));
			}
		}

		if let Some(turn) = self.turn_mut() {
			turn.describe(&mut label)?;
		}

		let doc = noyalib::to_value(&serde_json::json!({
			"listeners": [{"name": "apps", "type": "mixed", "listen": LISTEN}],
			"upstreams": [self]
		}))?;
		let yaml = noyalib::to_string_value(&doc)?;
		// Проверяем именно текст, который потом прочитает Desktop, до раскрытия переменных.
		ensure!(noyalib::from_str::<Value>(&yaml)? == doc, "invalid YAML");
		engine::validate(&doc)?;
		Ok(Connection { label, yaml, link })
	}
}

pub fn exports(yaml: &str) -> Result<Vec<Connection>> {
	const MAX_BYTES: usize = 4 * 1024 * 1024;
	let parser = ParserConfig::new()
		.max_document_length(MAX_BYTES)
		.max_total_scalar_bytes(MAX_BYTES)
		.max_depth(24)
		.max_nodes(65536)
		.max_documents(1)
		.duplicate_key_policy(DuplicateKeyPolicy::Error);
	let doc: Value = noyalib::from_str_with_config(yaml, &parser)
		.map_err(|_| anyhow!("Invalid profile YAML"))?;
	let Some(items) = doc.get("upstreams").and_then(Value::as_sequence) else {
		return Ok(vec![]);
	};
	let mut connections = Vec::new();
	for (i, item) in items.iter().enumerate() {
		if let Ok(mut c) = export(item) {
			if items.len() > 1 {
				c.label = format!("{} · {}", i + 1, c.label);
			}
			connections.push(c);
		}
	}
	Ok(connections)
}

pub fn export(value: &Value) -> Result<Connection> {
	let mut item = value.clone();
	item.remove("name");
	if item.get("type").and_then(Value::as_str) == Some("ssh") {
		item.remove("pool");
		if item.get("agent") == Some(&Value::Bool(false)) {
			item.remove("agent");
		}
	}
	Exit::deserialize(&item)
		.map_err(anyhow::Error::from)
		.and_then(Exit::connection)
		.map_err(|_| anyhow!("Cannot share this upstream"))
}

pub fn import(link: &str) -> Result<Connection> {
	parse(link)
		.and_then(Exit::connection)
		.map_err(|_| anyhow!("Invalid or unsupported connection link"))
}

/// Ссылка на звонок не является подпиской. Даже ошибочный идентификатор
/// не должен привести к загрузке адреса как обычного списка профилей.
pub fn is_meeting_url(value: &str) -> bool {
	let Ok(url) = Url::parse(value.trim()) else {
		return false;
	};
	let host = url.host_str().unwrap_or_default().trim_end_matches('.');
	let path = percent_decode_str(url.path())
		.decode_utf8_lossy()
		.to_ascii_lowercase();
	match host {
		"vk.com" | "vk.ru" | "www.vk.com" | "www.vk.ru" | "m.vk.com" | "m.vk.ru" => {
			path == "/call/join" || path.starts_with("/call/join/")
		}
		"telemost.yandex.ru" | "telemost.yandex.com" => path == "/j" || path.starts_with("/j/"),
		_ => false,
	}
}

pub fn meeting_link(link: &str) -> Result<Option<String>> {
	let mut exit = parse(link).map_err(|_| anyhow!("Invalid connection link"))?;
	Ok(exit.turn_mut().and_then(|turn| turn.meeting_link.take()))
}

pub fn connection_available(link: &str) -> Result<bool> {
	let mut exit = parse(link).map_err(|_| anyhow!("Invalid connection link"))?;
	let available = exit
		.turn_mut()
		.and_then(|turn| turn.provider)
		.is_none_or(Provider::available);
	exit.connection()
		.map_err(|_| anyhow!("Invalid connection settings"))?;
	Ok(available)
}

pub fn with_meeting_link(link: &str, replacement: &str) -> Result<Connection> {
	let mut exit = parse(link).map_err(|_| anyhow!("Invalid connection link"))?;
	let turn = exit
		.turn_mut()
		.filter(|turn| turn.provider.is_some())
		.context("Meeting profile required")?;
	let value = replacement.trim();
	turn.provider = Some(Provider::from_link(value)?);
	turn.meeting_link = Some(value.to_owned());
	exit.connection()
		.map_err(|_| anyhow!("Invalid connection settings"))
}

// На телефон переносим только объявленные в формате ссылки поля одного выхода.
// Настройки Agent задаёт владелец устройства отдельно от импортируемого документа.
pub fn mobile_document(link: &str, hub: &str, token: &str) -> Result<Value> {
	let mut doc = engine::document(&import(link)?.yaml)?;
	if !hub.is_empty() || !token.is_empty() {
		doc.insert(
			"management",
			noyalib::to_value(&serde_json::json!({
				"agent": {"url":hub, "token":token, "role":"monitor"}
			}))?,
		);
	}
	Ok(doc)
}

pub fn mobile_connections(text: &str) -> Result<String> {
	ensure!(text.len() <= 4 * 1024 * 1024, "profile too large");
	let text = text.trim().trim_start_matches('\u{feff}').trim_start();
	let items = if ["retriever://", "vless://", "socks5://"]
		.iter()
		.any(|s| text.starts_with(s))
	{
		vec![import(text)?]
	} else {
		exports(text)?
	};
	ensure!(
		!items.is_empty() && items.len() <= 128,
		"invalid connection count"
	);
	let list: Vec<_> = items
		.iter()
		.map(|c| serde_json::json!({"label":c.label, "link":c.link}))
		.collect();
	Ok(serde_json::to_string(&list)?)
}

pub async fn check_replacement(yaml: &str) -> Result<()> {
	let prepare = || -> Result<_> {
		let limits = ParserConfig::new()
			.max_document_length(2 * LIMIT)
			.max_total_scalar_bytes(2 * LIMIT)
			.max_depth(8)
			.max_nodes(64)
			.max_documents(1)
			.duplicate_key_policy(DuplicateKeyPolicy::Error);
		let doc: Value = noyalib::from_str_with_config(yaml, &limits)?;
		let item = doc
			.get("upstreams")
			.and_then(Value::as_sequence)
			.and_then(|items| items.first())
			.context("missing upstream")?;
		ensure!(export(item)?.yaml == yaml, "unexpected profile contents");
		crate::prepare(&mut crate::config::parse(&doc)?)
	};
	let net = prepare().map_err(|_| anyhow!("Invalid subscription profile"))?;
	let _cleanup = net.shutdown.stop.clone().drop_guard();
	let probes = net.probes(&Url::parse(crate::DEFAULT_URL)?).await;
	net.retire(None, true);
	net.drain().await;
	ensure!(
		matches!(probes.as_deref(), Ok([p]) if p.passed()),
		"Subscription connection check failed"
	);
	Ok(())
}

fn decode(input: &str) -> Result<String> {
	let value = percent_decode_str(input).decode_utf8()?;
	ensure!(!value.chars().any(char::is_control), "control characters");
	Ok(value.into_owned())
}

fn parse(link: &str) -> Result<Exit> {
	ensure!(link.len() <= LIMIT, "link too long");
	let link = link.trim();
	ensure!(!link.chars().any(char::is_control), "control characters");
	if let Some(data) = link.strip_prefix(PREFIX) {
		let payload = Zeroizing::new(URL_SAFE_NO_PAD.decode(data)?);
		return Ok(serde_json::from_slice(&payload)?);
	}
	let body = link.split('#').next().unwrap_or_default();
	ensure!(
		!body.chars().any(char::is_whitespace)
			&& body.split('%').skip(1).all(|s| s
				.as_bytes()
				.get(..2)
				.is_some_and(|p| p.iter().all(u8::is_ascii_hexdigit))),
		"invalid URL"
	);
	let url = Url::parse(body)?;
	let host = url.host_str().context("missing host")?;
	let port = url.port().context("missing port")?;
	let address = format!("{host}:{port}");
	let raw = body.split_once("://").context("missing scheme")?.1;
	let target = raw.split('?').next().unwrap_or_default();
	ensure!(
		!target.strip_suffix('/').unwrap_or(target).contains('/')
			&& target.matches('@').count() <= 1,
		"invalid authority"
	);
	let user = url.username();
	match url.scheme() {
		"socks5" => {
			ensure!(url.query().is_none(), "SOCKS5 options");
			let auth = if target.contains('@') {
				Some(Auth {
					username: decode(user)?,
					password: decode(url.password().context("missing password")?)?,
				})
			} else {
				None
			};
			Ok(Exit::Socks5(Proxy {
				address,
				auth,
				https_relay: None,
				turn_relay: None,
			}))
		}
		"vless" => {
			ensure!(url.password().is_none(), "unexpected password");
			let mut params = HashMap::new();
			for (key, value) in url.query_pairs() {
				ensure!(params.insert(key, value).is_none(), "duplicate parameter");
			}
			let mut take = |key: &str| params.remove(key).map(|s| s.into_owned());
			ensure!(
				matches!(take("type").as_deref(), None | Some("tcp" | "raw"))
					&& matches!(take("encryption").as_deref(), None | Some("none"))
					&& matches!(take("headerType").as_deref(), None | Some("none"))
					&& matches!(take("allowInsecure").as_deref(), None | Some("0" | "false")),
				"unsupported VLESS options"
			);
			let reality = match take("security").as_deref() {
				Some("tls") => None,
				Some("reality") => {
					ensure!(
						matches!(take("spx").as_deref(), None | Some("/" | "")),
						"unsupported spx"
					);
					Some(Reality {
						public_key: take("pbk").context("missing pbk")?,
						short_id: take("sid").context("missing sid")?,
					})
				}
				_ => bail!("VLESS requires TLS or REALITY"),
			};
			// TLS-клиент Retriever всегда формирует собственный ClientHello.
			take("fp");
			let server_name = take("sni");
			let flow = take("flow").filter(|s| !s.is_empty());
			ensure!(params.is_empty(), "unsupported VLESS parameters");
			Ok(Exit::Vless {
				address,
				uuid: decode(user)?,
				server_name,
				flow,
				reality,
				https_relay: None,
				turn_relay: None,
			})
		}
		_ => bail!("unsupported scheme"),
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use russh::keys;
	use serde_json::json;

	fn payload(data: &str) -> String {
		format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(data.as_bytes()))
	}

	fn roundtrip(connection: &Connection) -> Result<Value> {
		let copy = import(&connection.link)?;
		assert!(copy.yaml == connection.yaml);
		assert!(copy.link == connection.link);
		assert!(connection.label.ends_with(&copy.label));
		let doc = engine::document(&copy.yaml)?;
		engine::validate(&doc)?;
		let layout = engine::describe(&doc)?;
		assert_eq!(layout.entries.len(), 1);
		assert_eq!(layout.exits.len(), 1);
		assert_eq!(layout.entries[0].kind, "mixed");
		assert_eq!(layout.entries[0].listen, "127.0.0.1:7890");
		Ok(doc["upstreams"][0].clone())
	}

	#[test]
	fn proxies_include_only_the_selected_exit() -> Result<()> {
		let choices = exports(
			r#"
telegram: {token: '${TOKEN}'}
management: {agent: {profiles: {trial: 'private'}}}
listeners: [{name: public, type: http, listen: '0.0.0.0:80'}]
upstreams:
  - {name: skip, type: direct}
  - {type: https, address: 'ca.example:443', caFile: local.pem}
  - {type: socks5, address: 'localhost:1080', auth: {username: user, password: '${HOME}'}}
  - {name: private, type: http, address: 'proxy.example:8080', auth: {username: admin, password: 'no'}}
  - {type: https, address: 'proxy.example:443'}
"#,
		)?;
		assert_eq!(choices.len(), 2);
		for c in &choices {
			assert!(!c.yaml.contains("private") && !c.yaml.contains("telegram"));
			assert!(!c.yaml.contains("management") && !c.yaml.contains("0.0.0.0"));
			roundtrip(c)?;
		}
		assert_eq!(choices[0].label, "4 · HTTP · proxy.example:8080");
		assert_eq!(choices[1].label, "5 · HTTPS · proxy.example:443");
		assert!(!choices[1].yaml.contains("admin"));
		Ok(())
	}

	#[test]
	fn socks5_password_and_ipv6() -> Result<()> {
		let c = import("socks5://u%40mail:p%3A%40%23%2B@[2001:db8::1]:1080/#ignored")?;
		assert_eq!(c.label, "SOCKS5 · [2001:db8::1]:1080");
		let item = roundtrip(&c)?;
		assert_eq!(item["auth"]["username"].as_str(), Some("u@mail"));
		assert_eq!(item["auth"]["password"].as_str(), Some("p:@#+"));
		let anonymous = roundtrip(&import("socks5://relay.example:1080")?)?;
		assert!(anonymous.get("auth").is_none());
		Ok(())
	}

	#[test]
	fn vless_tls_and_reality_vision() -> Result<()> {
		let id = crate::credentials::uuid()?;
		let base = format!(
			"vless://{}@198.51.100.1:443?type=tcp&encryption=none&sni=site.example",
			id.as_str()
		);
		let tls = roundtrip(&import(&format!("{base}&security=tls"))?)?;
		assert_eq!(tls["serverName"].as_str(), Some("site.example"));
		assert!(tls.get("reality").is_none());
		let key = URL_SAFE_NO_PAD.encode([42; 32]);
		let c = import(&format!(
			"{base}&security=reality&flow=xtls-rprx-vision&pbk={key}&sid=0001&fp=chrome&spx=%2F#test"
		))?;
		assert_eq!(c.label, "VLESS REALITY · 198.51.100.1:443");
		let reality = roundtrip(&c)?;
		assert_eq!(reality["reality"]["shortId"].as_str(), Some("0001"));
		assert_eq!(reality["flow"].as_str(), Some("xtls-rprx-vision"));
		assert!(!c.yaml.contains("fp"));
		Ok(())
	}

	#[test]
	fn ssh_requires_inline_identity_and_explicit_pin() -> Result<()> {
		let key = keys::PrivateKey::random(&mut rand::rng(), keys::Algorithm::Ed25519)?;
		let host = keys::PrivateKey::random(&mut rand::rng(), keys::Algorithm::Ed25519)?;
		let mut item = noyalib::to_value(&json!({
			"name":"other", "type":"ssh", "host":"ssh.example", "port":2222, "username":"user",
			"pool":{"minConnections":4},
			"privateKeyContent": key.to_openssh(keys::ssh_key::LineEnding::LF)?.as_str(),
			"serverHostKey": host.public_key().to_openssh()?,
		}))?;
		let c = export(&item)?;
		assert_eq!(c.label, "SSH · ssh.example:2222");
		let copy = roundtrip(&c)?;
		assert!(copy.get("pool").is_none());
		assert!(copy["privateKeyContent"] == item["privateKeyContent"]);
		for key in [
			"agent",
			"reverse",
			"knownHosts",
			"privateKey",
			"knownHostsContent",
			"privateKeyPassphrase",
		] {
			item.insert(key, Value::Bool(true));
			assert!(export(&item).is_err());
			item.remove(key);
		}
		item.insert(
			"httpsRelay",
			noyalib::to_value(&json!({"address":"edge.example:443"}))?,
		);
		let relay = export(&item)?;
		assert_eq!(
			relay.label,
			"SSH · ssh.example:2222 · HTTPS CONNECT · edge.example:443"
		);
		assert_eq!(roundtrip(&relay)?["serverHostKey"], item["serverHostKey"]);
		item.remove("serverHostKey");
		assert!(export(&item).is_err());
		Ok(())
	}

	#[test]
	fn relay_import_keeps_both_endpoints_without_exposing_credentials() -> Result<()> {
		let mut value = json!({
			"type":"socks5", "address":"proxy.example:1080",
			"auth":{"username":"remote","password":"one"},
			"httpsRelay":{"address":"edge.example:443","ip":"2001:db8::8",
				"auth":{"username":"relay","password":"two"}}
		});
		let export = |v: &serde_json::Value| import(&payload(&v.to_string()));
		let first = export(&value)?;
		assert_eq!(
			first.label,
			"SOCKS5 · proxy.example:1080 · HTTPS CONNECT · edge.example:443 (2001:db8::8)"
		);
		let doc = roundtrip(&first)?;
		assert_eq!(doc["auth"]["password"].as_str(), Some("one"));
		assert_eq!(doc["httpsRelay"]["auth"]["password"].as_str(), Some("two"));
		value["httpsRelay"]["ip"] = json!("192.0.2.1");
		assert_ne!(export(&value)?.label, first.label);
		value["httpsRelay"]["ip"] = json!("2001:db8::8");
		value["httpsRelay"]["address"] = json!("other.example:443");
		assert_ne!(export(&value)?.label, first.label);
		for relay in [
			json!(null),
			json!({}),
			json!({"address":"edge.example:443","ip":null}),
			json!({"address":"edge.example:443","auth":null}),
			json!({"address":"edge.example:443","caFile":"/private"}),
			json!({"address":"edge.example:443","auth":{"username":"relay","password":"${TOKEN}"}}),
			json!({"address":"edge.example:443","ip":"garbage"}),
			json!({"address":"localhost:7890"}),
			json!({"address":"user@relay:443"}),
			json!({"address":"edge.example:7890","ip":"::ffff:127.0.0.1"}),
		] {
			value["httpsRelay"] = relay;
			assert!(export(&value).is_err());
		}
		let mut vless = json!({"type":"vless","uuid":crate::credentials::uuid()?.as_str(),
			"address":"proxy.example:443","httpsRelay":{"address":"edge.example:443"}});
		roundtrip(&export(&vless)?)?;
		vless["flow"] = json!("xtls-rprx-vision");
		assert!(export(&vless).is_err());
		Ok(())
	}

	#[tokio::test]
	async fn turn_links_keep_the_invitation_out_of_labels() -> Result<()> {
		let fixture = crate::turn::tests::Fixture::new("tcp", "127.0.0.1:22".parse()?).await?;
		let mut item =
			json!({"type":"socks5","address":"origin.invalid:1080","turnRelay":fixture.relay});
		let export = |v: &serde_json::Value| import(&payload(&v.to_string()));
		let direct = export(&item)?;
		assert!(meeting_link(&direct.link)?.is_none());
		assert!(connection_available(&direct.link)?);
		assert!(with_meeting_link(&direct.link, "https://vk.com/call/join/secret").is_err());
		let fields = roundtrip(&direct)?;
		assert_eq!(
			fields["turnRelay"]["auth"]["password"].as_str(),
			Some("password")
		);
		for (key, value) in [
			("transport", json!("tcp")),
			("ip", json!("192.0.2.2")),
			("peer", json!("192.0.2.4:58000")),
			("address", json!("other.invalid:3478")),
		] {
			let mut changed = item.clone();
			changed["turnRelay"][key] = value;
			assert_ne!(export(&changed)?.label, direct.label);
		}
		let relay = &mut item["turnRelay"];
		for name in ["address", "ip", "auth"] {
			relay.as_object_mut().unwrap().remove(name);
		}
		let link = "https://vk.com/call/join/secret-invite";
		relay["provider"] = json!("vk");
		relay["meetingLink"] = json!(link);
		let original = export(&item)?;
		assert_eq!(meeting_link(&original.link)?.as_deref(), Some(link));
		assert!(!connection_available(&original.link)?);
		assert!(original.label.contains("VK") && !original.label.contains("secret"));
		let doc = roundtrip(&original)?;
		assert_eq!(doc["turnRelay"]["meetingLink"].as_str(), Some(link));
		assert!(doc["turnRelay"].get("address").is_none());
		let invite = "https://telemost.yandex.ru/j/12345678901234";
		let changed = with_meeting_link(&original.link, invite)?;
		assert!(
			changed.label.contains("Yandex Telemost") && !changed.label.contains("12345678901234")
		);
		assert_eq!(meeting_link(&changed.link)?.as_deref(), Some(invite));
		roundtrip(&changed)?;
		for bad in ["", "https://vk.com.example.org/call/join/secret"] {
			assert!(with_meeting_link(&original.link, bad).is_err());
		}
		let list: serde_json::Value = serde_json::from_str(&mobile_connections(&changed.yaml)?)?;
		assert_eq!(list[0]["label"], changed.label);
		assert_eq!(list[0]["link"], changed.link);
		for (key, value) in [
			("caFile", json!("/private")),
			("credentials", json!({"token":"secret"})),
			("provider", json!("telemost")),
			("provider", json!(null)),
			("ip", json!("127.0.0.1")),
			("transport", json!("udp")),
			("meetingLink", json!("${PRIVATE}")),
			("address", json!("origin.invalid:443")),
			("auth", json!({"username":"user","password":"secret"})),
		] {
			let mut changed = item.clone();
			changed["turnRelay"][key] = value;
			assert!(export(&changed).is_err(), "{key}");
		}
		fixture.stop().await
	}

	#[test]
	fn untrusted_or_ambiguous_input_is_rejected_without_echoing_secrets() {
		for data in [
			r#"{"type":"direct"}"#,
			r#"{"type":"https","address":"host:443","caFile":"/private"}"#,
			r#"{"type":"http","address":"user:secret@host:80"}"#,
			r#"{"type":"http","address":"host:80","management":{}}"#,
			r#"{"type":"http","address":"host:80","address":"other:80"}"#,
			r#"{"type":"http","address":"host:80","auth":{"username":"x","password":"\u0024{HOME}"}}"#,
			r#"{"type":"socks5","address":"host:80","auth":{"username":"x","password":"secret","file":"x"}}"#,
			r#"{"type":"socks5","address":"host:80","auth":{"username":false,"password":"secret"}}"#,
			r#"{"type":"ssh","host":"host","username":"user","privateKey":"/secret","agent":false}"#,
			r#"{"type":"vless","address":"host:443","uuid":"secret","caFile":"/private"}"#,
			r#"{"type":"vless","address":"host:443","uuid":"secret","reality":{"publicKey":1}}"#,
		] {
			let e = import(&payload(data)).err().unwrap();
			assert!(!format!("{e:#}").contains("secret"));
		}
		assert!(
			import(&payload(&format!(
				"{}0{}",
				"[".repeat(500),
				"]".repeat(500)
			)))
			.is_err()
		);
		assert!(import(&format!("socks5://host:1080#{}", "a".repeat(LIMIT))).is_err());
		for bad in [
			"socks5://user@host:1080",
			"socks5://user:%24%7BHOME%7D@host:1080",
			"socks5://user:bad%G0@host:1080",
			"socks5://user:bad%0d@host:1080",
			"socks5://host:1080/path",
			"socks5://host:1080?udp=true",
			"socks5://127.0.0.1:7890",
			"socks5://[::ffff:127.0.0.1]:7890",
			"socks5://localhost:7890",
			"socks5://host:1080#hello\nsocks5://second:1080",
			"socks5://host:0",
			"socks5://host",
			"retriever://v2/e30",
			"https://host:443/",
		] {
			assert!(import(bad).is_err(), "{bad}");
		}
		for options in [
			"security=none",
			"security=tls&security=tls",
			"security=tls&type=ws",
			"security=tls&allowInsecure=1",
			"security=tls&pbk=ignored",
			"security=reality",
			"security=tls&flow=unknown",
			"security=tls&encryption=unknown",
		] {
			assert!(
				import(&format!(
					"vless://2e1b34d4-881f-4475-b471-843651c4e6d3@host:443?{options}"
				))
				.is_err()
			);
		}
	}

	#[tokio::test]
	async fn replacement_probes_only_the_original_profile_and_hides_network_errors() -> Result<()> {
		use tokio::{
			io::{AsyncReadExt, AsyncWriteExt},
			net::TcpListener,
			time::{Duration, timeout},
		};
		let listener = TcpListener::bind("127.0.0.1:0").await?;
		let c = import(&format!("socks5://user:secret@{}", listener.local_addr()?))?;
		let tampered = format!("{}\nmanagement: {{agent: {{}}}}", c.yaml);
		assert_eq!(
			check_replacement(&tampered).await.unwrap_err().to_string(),
			"Invalid subscription profile"
		);
		let refuse = async {
			let (mut client, _) = listener.accept().await?;
			assert_eq!(client.read_u8().await?, 5);
			let count = client.read_u8().await?;
			client.read_exact(&mut vec![0; usize::from(count)]).await?;
			client.write_all(&[5, 255]).await?;
			assert_eq!(client.read(&mut [0]).await?, 0);
			Ok::<_, anyhow::Error>(())
		};
		let (error, server) = timeout(Duration::from_secs(3), async {
			tokio::join!(check_replacement(&c.yaml), refuse)
		})
		.await?;
		server?;
		assert_eq!(
			format!("{:#}", error.unwrap_err()),
			"Subscription connection check failed"
		);
		Ok(())
	}
}
