use crate::{cache, packages, ssh};
use anyhow::{Context, Result, bail, ensure};
use noyalib::Value;
use serde::{Deserialize, Deserializer};
use std::{
	collections::BTreeMap,
	net::{IpAddr, Ipv4Addr, SocketAddr},
	path::PathBuf,
	sync::{LazyLock, OnceLock},
};
use tokio_rustls::{TlsConnector, rustls::pki_types::ServerName};
use zeroize::Zeroizing;

pub const SAMPLE: &str = "socks:\n  listen: 127.0.0.1:1080\nupstreams:\n  - type: direct\n";

pub mod fields;
mod schema;
pub use schema::schema;
mod routes;
pub use routes::{Binding, Fingerprint, Input, Role, Route, resolve};

pub(crate) type SniGroups = BTreeMap<SocketAddr, BTreeMap<String, Vec<String>>>;

// Подготовленные при проверке ресурсы не участвуют в сравнении настроек.
#[derive(Clone)]
pub(crate) struct Prepared<T>(OnceLock<T>);
impl<T> Default for Prepared<T> {
	fn default() -> Self {
		Self(OnceLock::new())
	}
}
impl<T> std::ops::Deref for Prepared<T> {
	type Target = OnceLock<T>;
	fn deref(&self) -> &Self::Target {
		&self.0
	}
}
impl<T> std::hash::Hash for Prepared<T> {
	fn hash<H: std::hash::Hasher>(&self, _: &mut H) {}
}

#[derive(Deserialize, Default)]
#[serde(try_from = "routes::Raw")]
pub struct Config {
	pub(crate) desktop_metrics: bool,
	pub(crate) management: crate::management::Config,
	pub updates: crate::updates::Config,
	pub telegram: Option<crate::telegram::Config>,
	pub dns: crate::net::Dns,
	pub smart_dns: Option<crate::smart_dns::Config>,
	pub shutdown_timeout: Option<std::time::Duration>,
	pub listeners: Vec<Binding>,
	pub mirror: Option<Mirror>,
	pub mirror_route: Option<Route>,
	pub dns_route: Option<Route>,
	pub metrics: Option<Listener>,
	pub dashboard: Option<crate::dashboard::Config>,
	pub upstreams: Vec<Upstream>,
	pub names: Vec<String>,
	pub identities: Vec<Fingerprint>,
	pub cache: Option<cache::Config>,
}
#[derive(Clone, Deserialize, Hash)]
#[serde(deny_unknown_fields)]
pub struct Tunnel {
	pub listen: SocketAddr,
	pub target: String,
}
#[derive(Clone, Deserialize, Hash)]
#[serde(deny_unknown_fields)]
pub struct Listener {
	#[serde(default)]
	pub udp: bool,
	pub site: Option<crate::proxy::Site>,
	pub listen: SocketAddr,
	#[serde(default)]
	pub auth: Option<Login>,
	#[serde(default)]
	pub tls: Tls,
}
#[derive(Clone, Deserialize, Hash)]
#[serde(deny_unknown_fields)]
pub struct Login {
	pub username: String,
	pub password: String,
}

// serde игнорирует лишние поля у вариантов без данных даже с deny_unknown_fields.
fn no_fields<'de, D: serde::Deserializer<'de>>(d: D) -> Result<(), D::Error> {
	#[derive(Deserialize)]
	#[serde(deny_unknown_fields)]
	struct Empty {}

	Empty::deserialize(d).map(|_| ())
}

#[derive(Clone, Deserialize, Default, Hash)]
#[serde(tag = "mode", rename_all = "lowercase", deny_unknown_fields)]
pub enum Tls {
	#[default]
	#[serde(deserialize_with = "no_fields")]
	Off,
	Manual {
		cert: PathBuf,
		key: PathBuf,
		#[serde(default, deserialize_with = "manual_domain")]
		domain: String,
	},
	Auto {
		#[serde(default)]
		domain: String,
		#[serde(default = "acme_dir")]
		directory: PathBuf,
		#[serde(default)]
		staging: bool,
	},
}
fn manual_domain<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
	fields::normalize_domain(&String::deserialize(d)?)
		.ok_or_else(|| serde::de::Error::custom("invalid tls.domain"))
}

fn acme_dir() -> PathBuf {
	"acme".into()
}

#[derive(Deserialize, Hash)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Mirror {
	pub listen: SocketAddr,
	pub public_url: String,
	#[serde(default)]
	pub tls: Tls,
	#[serde(default)]
	pub auth: MirrorAuth,
	#[serde(default)]
	pub sources: packages::Sources,
}
#[derive(Deserialize, Hash)]
#[serde(deny_unknown_fields)]
pub struct MirrorAuth {
	#[serde(default = "yes")]
	pub enabled: bool,
	#[serde(default)]
	pub password: String,
}
fn yes() -> bool {
	true
}
impl Default for MirrorAuth {
	fn default() -> Self {
		Self {
			enabled: true,
			password: String::new(),
		}
	}
}

#[derive(Deserialize, Hash)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Upstream {
	#[serde(deserialize_with = "no_fields")]
	Direct,
	Ssh(Box<ssh::Ssh>),
	Socks5(Proxy),
	Http(Proxy),
	Https(Proxy),
	Vless(crate::vless::Client),
}
#[derive(Clone, Deserialize, Hash)]
#[serde(deny_unknown_fields)]
pub struct Proxy {
	#[serde(rename = "httpsRelay", default, deserialize_with = "supplied")]
	pub(crate) https_relay: Option<Box<HttpsRelay>>,
	#[serde(
		rename = "turnRelay",
		default,
		deserialize_with = "crate::config::supplied"
	)]
	pub(crate) turn_relay: Option<Box<crate::turn::Relay>>,
	#[serde(rename = "caFile")]
	pub ca_file: Option<PathBuf>,
	pub address: String,
	pub auth: Option<Login>,
}

// Явный null не должен незаметно переключать маршрут на прямое подключение.
pub(crate) fn supplied<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
	d: D,
) -> Result<Option<T>, D::Error> {
	T::deserialize(d).map(Some)
}

#[derive(Clone, Deserialize, Hash)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct HttpsRelay {
	pub address: String,
	#[serde(default, deserialize_with = "supplied")]
	pub ip: Option<IpAddr>,
	#[serde(default, deserialize_with = "supplied")]
	pub auth: Option<Login>,
	#[serde(default, deserialize_with = "supplied")]
	pub ca_file: Option<PathBuf>,
	#[serde(skip)]
	pub connector: Prepared<TlsConnector>,
}

impl HttpsRelay {
	fn validate(&self, target: &str, port: u16) -> Result<()> {
		let (name, relay_port) = authority(&self.address)?;
		let server = ServerName::try_from(name.as_str()).context("invalid httpsRelay address")?;
		ensure!(
			self.ip.is_none() || matches!(server, ServerName::DnsName(_)),
			"httpsRelay.ip requires a DNS name in address"
		);
		if let Some(ip) = self.ip.or_else(|| name.parse().ok()) {
			let ip = ip.to_canonical();
			ensure!(
				!ip.is_unspecified() && !ip.is_multicast() && ip != Ipv4Addr::BROADCAST,
				"invalid httpsRelay IP"
			);
		}
		ServerName::try_from(target).context("invalid httpsRelay destination")?;
		ensure!(
			port != relay_port
				|| !name
					.trim_end_matches('.')
					.eq_ignore_ascii_case(target.trim_end_matches('.')),
			"httpsRelay points to its own destination"
		);
		if let Some(auth) = &self.auth {
			auth.validate()?;
		}
		let _ = self
			.connector
			.set(crate::net::client_tls(self.ca_file.as_deref())?);
		Ok(())
	}
}

impl Upstream {
	pub(crate) fn relay(&self) -> Option<&HttpsRelay> {
		match self {
			Self::Direct => None,
			Self::Ssh(s) => s.https_relay.as_deref(),
			Self::Http(p) | Self::Https(p) | Self::Socks5(p) => p.https_relay.as_deref(),
			Self::Vless(v) => v.https_relay.as_deref(),
		}
	}

	pub(crate) fn turn(&self) -> Option<&crate::turn::Relay> {
		match self {
			Self::Direct => None,
			Self::Ssh(s) => s.turn_relay.as_deref(),
			Self::Http(p) | Self::Https(p) | Self::Socks5(p) => p.turn_relay.as_deref(),
			Self::Vless(v) => v.turn_relay.as_deref(),
		}
	}

	fn target(&self) -> Result<Option<(String, u16)>> {
		match self {
			Self::Direct => Ok(None),
			Self::Ssh(s) => Ok(Some((s.host.clone(), s.port))),
			Self::Http(p) | Self::Https(p) | Self::Socks5(p) => authority(&p.address).map(Some),
			Self::Vless(v) => authority(&v.address).map(Some),
		}
	}

	pub(crate) fn first_hop(&self) -> Result<Option<(String, u16)>> {
		if let Some(turn) = self.turn() {
			if turn.provider.is_some() {
				return Ok(None);
			}
			let (name, port) = turn.destination()?;
			return Ok(Some((turn.ip.map_or(name, |ip| ip.to_string()), port)));
		}
		if let Some(relay) = self.relay() {
			let (name, port) = authority(&relay.address)?;
			return Ok(Some((relay.ip.map_or(name, |ip| ip.to_string()), port)));
		}
		self.target()
	}

	pub(crate) fn udp(&self) -> bool {
		matches!(self, Self::Direct) || matches!(self, Self::Socks5(p) if p.https_relay.is_none())
	}
}

pub fn authority(addr: &str) -> Result<(String, u16)> {
	let a = addr
		.parse::<hyper::http::uri::Authority>()
		.context("invalid host:port")?;
	let host = a.host().trim_matches(['[', ']']);
	let port = a.port_u16().context("port required")?;
	ensure!(
		!addr.contains('@') && !host.is_empty() && port > 0,
		"invalid host:port"
	);
	Ok((host.to_owned(), port))
}

pub(crate) fn expand(v: &mut Value) -> Result<()> {
	match v {
		Value::String(s) => {
			static VAR: LazyLock<regex::Regex> =
				LazyLock::new(|| regex::Regex::new(r"\$\{([a-zA-Z_]\w*)\}").unwrap());
			let mut missing = None;
			let out = VAR.replace_all(s, |c: &regex::Captures| {
				std::env::var(&c[1]).unwrap_or_else(|_| {
					missing = Some(c[1].to_owned());
					String::new()
				})
			});
			if let Some(key) = missing {
				bail!("variable {key} is not set")
			}
			*s = out.into_owned();
		}
		Value::Mapping(m) => {
			for v in m.values_mut() {
				expand(v)?
			}
		}
		Value::Sequence(seq) => {
			for v in seq {
				expand(v)?
			}
		}
		_ => (),
	}
	Ok(())
}

fn expand_key_fields(value: &mut Value, fields: &[&str]) -> Result<()> {
	for field in fields {
		if let Some(text @ Value::String(_)) = value.get_mut(*field) {
			expand(text)?;
		}
	}
	Ok(())
}

fn field<'a>(mut cursor: &'a mut Value, path: &str) -> Result<&'a mut Value> {
	for part in path.split('.') {
		ensure!(!part.is_empty(), "invalid override path: {path}");
		if cursor.is_null() {
			*cursor = Value::Mapping(Default::default());
		}
		cursor = cursor
			.as_mapping_mut()
			.with_context(|| format!("invalid override path: {path}"))?
			.entry(part)
			.or_default();
	}
	Ok(cursor)
}

pub fn document(
	path: Option<&std::path::Path>,
	overrides: &[String],
	no_auth: bool,
) -> Result<Value> {
	read_document(path, overrides, no_auth, &[])
}

pub(crate) fn read_document(
	path: Option<&std::path::Path>,
	overrides: &[String],
	no_auth: bool,
	sections: &[&str],
) -> Result<Value> {
	let mut yaml: Value = if let Some(path) = path {
		let input = Zeroizing::new(
			std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?,
		);
		noyalib::from_str(&input)
			.map_err(|e| anyhow::anyhow!("invalid YAML at {:?}", e.location()))?
	} else {
		Value::Mapping(Default::default())
	};
	// Для retr update настройки входов не нужны, включая секреты из окружения службы.
	if !sections.is_empty() {
		ensure!(yaml.as_mapping().is_some(), "expected YAML mapping");
		let mut selected = Value::Mapping(Default::default());
		for &name in sections {
			if let Some(value) = yaml.remove(name) {
				selected.insert(name, value);
			}
		}
		yaml = selected;
	}
	expand(&mut yaml)?;
	let mut env = Zeroizing::new(Vec::new());
	for (name, value) in std::env::vars_os() {
		let Some(key) = name.to_str().and_then(|s| s.strip_prefix("RETR_")) else {
			continue;
		};
		if matches!(key, "CONFIG" | "INSTANCE")
			|| (!sections.is_empty()
				&& !sections
					.iter()
					.any(|name| key.split("__").next().unwrap().eq_ignore_ascii_case(name)))
		{
			continue;
		}
		let value = value
			.to_str()
			.with_context(|| format!("RETR_{key} must be UTF-8"))?;
		let path = key
			.split("__")
			.map(|part| {
				let part = part.to_ascii_lowercase();
				let mut pieces = part.split('_');
				let mut s = pieces.next().unwrap().to_owned();
				for item in pieces {
					let mut chars = item.chars();
					if let Some(c) = chars.next() {
						s.push(c.to_ascii_uppercase());
						s.push_str(chars.as_str());
					}
				}
				s
			})
			.collect::<Vec<_>>()
			.join(".");
		env.push(format!("{path}={value}"));
	}
	// Сравниваем только пути: в строках «секция=...» символ '=' идёт после '.'.
	env.sort_by(|a, b| a.split('=').next().cmp(&b.split('=').next()));
	for arg in env.iter().chain(overrides) {
		let (path, value) = arg.split_once('=').context("expected --set key=value")?;
		let cursor = field(&mut yaml, path)?;
		*cursor = if fields::literal(&path.split('.').collect::<Vec<_>>())
			|| (path.ends_with(".listen") && value.parse::<SocketAddr>().is_ok())
		{
			Value::String(value.into())
		} else {
			let mut parsed = noyalib::from_str(value)
				.map_err(|_| anyhow::anyhow!("invalid override value for {path}"))?;
			// Подставляем многострочные ключи только в разобранные значения, а не в синтаксис YAML.
			match (path, &mut parsed) {
				("upstreams", Value::Sequence(items)) => {
					for item in items {
						if let Some(relay) = item.get_mut("turnRelay") {
							expand(relay)?;
						}
						if let Some(auth) =
							item.get_mut("httpsRelay").and_then(|r| r.get_mut("auth"))
						{
							expand_key_fields(auth, &["password"])?;
						}
						if item.get("type").and_then(Value::as_str) == Some("ssh") {
							expand_key_fields(
								item,
								&[
									"privateKeyContent",
									"privateKeyPassphrase",
									"knownHostsContent",
									"serverHostKey",
								],
							)?;
						}
					}
				}
				(
					"mirror"
					| "mirror.sources"
					| "updates"
					| "management"
					| "management.hub"
					| "management.agent"
					| "management.agent.profiles"
					| "management.hub.clients"
					| "management.hub.readers"
					| "management.hub.services",
					_,
				) => expand(&mut parsed)?,
				("listeners", Value::Sequence(items)) => {
					for item in items {
						if let Some(relay) = item.get_mut("turnRelay") {
							expand(relay)?;
						}
						if item.get("type").and_then(Value::as_str) == Some("telegramWeb")
							&& let Some(keys) = item.get_mut("keys")
						{
							expand(keys)?;
						}
						if item.get("type").and_then(Value::as_str) == Some("turnServer") {
							expand_key_fields(item, &["privateKeyContent", "publicKey"])?;
						}
						if let Some(auth) = item.get_mut("auth") {
							expand_key_fields(auth, &["password"])?;
						}
						if item.get("type").and_then(Value::as_str) == Some("mirror")
							&& let Some(sources) = item.get_mut("sources")
						{
							expand(sources)?;
						}
						if item.get("type").and_then(Value::as_str) == Some("ssh") {
							expand_key_fields(item, &["hostKeyContent", "authorizedKeysContent"])?;
						}
					}
				}
				("server", _) => {
					expand_key_fields(&mut parsed, &["hostKeyContent", "authorizedKeysContent"])?
				}
				_ => (),
			}
			parsed
		};
	}
	if no_auth {
		let mirror = if yaml.get("mirror").is_some_and(Value::is_mapping) {
			yaml.get_mut("mirror")
		} else {
			yaml.get_mut("listeners")
				.and_then(Value::as_sequence_mut)
				.and_then(|list| {
					list.iter_mut()
						.find(|l| l.get("type").and_then(Value::as_str) == Some("mirror"))
				})
		}
		.context("--no-auth requires mirror")?;
		*field(mirror, "auth.enabled")? = Value::Bool(false);
	}
	Ok(yaml)
}
pub(crate) fn decode(yaml: &Value) -> Result<Config> {
	let mut cfg: Config = noyalib::from_value(yaml).context("invalid config")?;
	if let Some(smart) = &mut cfg.smart_dns {
		smart.prepare()?;
	}
	Ok(cfg)
}

pub fn parse(yaml: &Value) -> Result<Config> {
	let mut cfg = decode(yaml)?;
	cfg.validate()?;
	cfg.fingerprints();
	Ok(cfg)
}

fn overlapping_ips(a: SocketAddr, b: SocketAddr) -> Result<bool> {
	let a = a.ip().to_canonical();
	let b = b.ip().to_canonical();
	if a.is_ipv4() == b.is_ipv4() {
		return Ok(a == b || a.is_unspecified() || b.is_unspecified());
	}
	let v6 = if a.is_ipv6() { a } else { b };
	if !v6.is_unspecified() {
		return Ok(false);
	}
	// Системный IPV6_V6ONLY определяет, занимает ли [::] ещё и IPv4.
	let socket = tokio::net::TcpSocket::new_v6()?;
	Ok(!socket2::SockRef::from(&socket).only_v6()?)
}

impl Config {
	pub(crate) fn check_meetings(&self) -> Result<()> {
		for listener in &self.listeners {
			if let Input::TurnUdp(local) = &listener.kind {
				local.turn_relay.available()?;
			}
		}
		for upstream in &self.upstreams {
			if let Some(relay) = upstream.turn() {
				relay.available()?;
			}
		}
		Ok(())
	}

	fn configured_addresses(&self) -> Vec<SocketAddr> {
		let mut addresses: Vec<_> = self.listeners.iter().map(|b| b.kind.listen()).collect();
		addresses.extend(self.management.hub.as_ref().map(|h| h.listen));
		addresses.extend(self.metrics.as_ref().map(|l| l.listen));
		addresses.extend(self.dashboard.as_ref().map(|l| l.listen));
		if let Some(m) = &self.mirror {
			addresses.push(m.listen);
			addresses.extend(m.additional_ports());
		}
		if let Some(smart) = &self.smart_dns {
			addresses.extend(smart.listeners());
		}
		addresses
	}

	pub(crate) fn local_listeners(&self) -> Vec<SocketAddr> {
		// После проверки общая группа занимает один сокет независимо от числа входов.
		let mut addresses = self.configured_addresses();
		let mut seen = std::collections::HashSet::new();
		addresses.retain(|a| seen.insert(*a));
		addresses
	}

	pub(crate) fn sni_groups(&self) -> Result<SniGroups> {
		let mut owners = BTreeMap::new();
		for addr in self.configured_addresses() {
			*owners.entry(addr).or_insert(0usize) += 1;
		}
		let mut groups = SniGroups::new();
		// Имя остаётся обязательным для TLS и после отключения всех соседей.
		for binding in &self.listeners {
			let addr = binding.kind.listen();
			if let Some(host) = binding.kind.domain() {
				groups
					.entry(addr)
					.or_default()
					.insert(binding.route.name.clone(), vec![host.to_owned()]);
			} else if owners[&addr] > 1 && matches!(&binding.kind, Input::Http(_)) {
				bail!("HTTPS proxy on shared {addr} requires TLS and tls.domain");
			}
		}
		if let (Some(m), Some(route)) = (&self.mirror, &self.mirror_route)
			&& !matches!(m.tls, Tls::Off)
		{
			let url = url::Url::parse(&m.public_url)?;
			if let Some(host) = url.host_str().and_then(fields::normalize_domain) {
				let names = std::iter::once(host)
					.chain(m.hostnames().map(str::to_owned))
					.collect();
				groups
					.entry(m.listen)
					.or_default()
					.insert(route.name.clone(), names);
			}
		}
		let mut listeners = std::collections::HashMap::<u16, Vec<SocketAddr>>::new();
		for (addr, count) in owners {
			ensure!(addr.port() != 0, "listener port must be nonzero");
			let peers = listeners.entry(addr.port()).or_default();
			for &other in peers.iter() {
				ensure!(
					!overlapping_ips(addr, other)?,
					"listener {addr} conflicts with {other}"
				);
			}
			peers.push(addr);
			if count == 1 && !groups.contains_key(&addr) {
				continue;
			}
			let routes = groups.entry(addr).or_default();
			if let (Some(s), Some(route)) = (&self.smart_dns, &self.dns_route)
				&& (s.shared_addr() == Some(addr) || s.doh_addr() == Some(addr))
			{
				// У SNI-прокси с обычным DNS может не быть своего домена.
				let names = if s.domain.is_empty() {
					Vec::new()
				} else {
					vec![s.domain.clone()]
				};
				routes.insert(route.name.clone(), names);
			}
			// Не допускаем совпадения с DoT, plain DNS, дополнительным портом
			// зеркала или служебным входом, даже когда SNI уже делят несколько служб.
			ensure!(
				routes.len() == count,
				"listener {addr} cannot share the SNI port"
			);
			let mut names = std::collections::HashSet::new();
			for name in routes.values().flatten() {
				ensure!(names.insert(name), "duplicate SNI name {name} on {addr}");
			}
		}
		Ok(groups)
	}

	pub fn validate(&self) -> Result<()> {
		self.sni_groups()?;
		let mut domains = std::collections::HashSet::new();
		for (_, tls, _) in self.tls_settings() {
			if let Tls::Auto { domain, .. } = tls {
				ensure!(
					domains.insert(domain.trim_end_matches('.').to_ascii_lowercase()),
					"listeners need separate ACME domains"
				);
			}
		}
		self.validate_entries()
	}

	// Отключённые входы тоже проверяем, но конфликты между входами
	// разрешаем только на основании активной конфигурации.
	pub(crate) fn validate_entries(&self) -> Result<()> {
		self.dns.validate()?;
		self.management.validate(self)?;
		self.updates.validate(&self.names)?;
		if let Some(bot) = &self.telegram {
			bot.validate()?;
		}
		for binding in &self.listeners {
			match &binding.kind {
				Input::Socks(l, _) | Input::Mixed(l) => {
					proxy_auth(l, matches!(&binding.kind, Input::Socks(_, true)))?;
					ensure!(
						l.site.is_none() && matches!(l.tls, Tls::Off),
						"site or tls on {} listener is unsupported",
						binding.kind.label()
					);
					ensure!(
						!l.udp || binding.route.via.iter().any(|&i| self.upstreams[i].udp()),
						"SOCKS5 UDP requires a direct or SOCKS5 upstream without httpsRelay on its route"
					);
				}
				Input::Http(l) => {
					proxy_auth(l, false)?;
					ensure!(!l.udp, "UDP requires a socks5 or mixed listener");
					if let Some(site) = &l.site {
						ensure!(
							l.auth.is_some() && !matches!(l.tls, Tls::Off),
							"http.site requires TLS and proxy authentication"
						);
						site.validate()?;
					}
				}
				Input::Vless(v) => v.validate()?,
				Input::TelegramWeb(w) => w.site.validate()?,
				Input::Ssh(s) => s.validate()?,
				Input::TurnUdp(t) => t.validate()?,
				Input::TurnServer(t) => t.validate()?,
				Input::Tunnel(t) => {
					authority(&t.target)?;
				}
			}
		}
		if let Some(l) = &self.metrics {
			proxy_auth(l, false)?;
			ensure!(
				!l.udp && l.site.is_none(),
				"metrics does not support UDP or site"
			);
		}
		if let Some(d) = &self.dashboard {
			d.validate()?;
		}
		for (_, tls, http) in self.tls_settings() {
			if let Tls::Manual { domain, .. } = tls {
				ensure!(
					http || domain.is_empty(),
					"manual tls.domain is only supported for HTTPS proxies"
				);
			}
		}
		if let Some(m) = &self.mirror {
			let u = url::Url::parse(&m.public_url)?;
			ensure!(
				u.origin().ascii_serialization() == m.public_url
					&& u.host().is_some()
					&& (u.scheme() == "https"
						|| (u.scheme() == "http" && matches!(m.tls, Tls::Off))),
				"mirror.publicUrl must be the canonical origin (no trailing slash)"
			);
			if let Tls::Auto { domain, .. } = &m.tls {
				ensure!(
					u.host_str() == Some(domain),
					"TLS domain must match mirror.publicUrl"
				);
			}
			ensure!(
				!m.auth.enabled || !m.auth.password.trim().is_empty(),
				"mirror password required"
			);
			m.sources.validate()?;
			m.validate_repositories()?;
		}
		if let Some(smart) = &self.smart_dns {
			smart.validate()?;
		}
		let reverse = self.validate_upstreams()?;
		if let Some(c) = &self.cache {
			c.validate()?;
			ensure!(!c.enabled || self.mirror.is_some(), "cache requires mirror");
		}
		ensure!(
			!self.local_listeners().is_empty() || reverse || self.management.controlled(),
			"no listeners configured"
		);
		Ok(())
	}

	pub(crate) fn validate_upstreams(&self) -> Result<bool> {
		let mut reverse = false;
		for out in &self.upstreams {
			if let Some(turn) = out.turn() {
				ensure!(
					out.relay().is_none(),
					"choose either httpsRelay or turnRelay"
				);
				turn.validate()?;
			}
			if let Some(relay) = out.relay() {
				let (host, port) = out.target()?.context("missing httpsRelay destination")?;
				relay.validate(&host, port)?;
			}
			match out {
				Upstream::Vless(v) => v.validate()?,
				Upstream::Ssh(s) => {
					// Проверяем исходные лимиты и порты до отключения пробросов в doctor.
					s.validate_options()?;
					reverse |= !s.reverse.is_empty();
				}
				Upstream::Http(p) | Upstream::Https(p) | Upstream::Socks5(p) => {
					authority(&p.address)?;
					ensure!(
						p.ca_file.is_none() || matches!(out, Upstream::Https(_)),
						"caFile requires a TLS upstream"
					);
					if let Some(a) = &p.auth {
						a.validate()?;
					}
				}
				_ => {}
			}
		}
		Ok(reverse)
	}
	fn tls_settings(&self) -> impl Iterator<Item = (&str, &Tls, bool)> {
		self.listeners
			.iter()
			.filter_map(|b| {
				b.kind
					.tls()
					.map(|t| (b.route.name.as_str(), t, matches!(b.kind, Input::Http(_))))
			})
			.chain(
				[
					self.management.hub.as_ref().map(|v| ("hub", &v.tls)),
					self.metrics.as_ref().map(|v| ("metrics", &v.tls)),
					self.dashboard.as_ref().map(|v| ("dashboard", &v.tls)),
					self.mirror.as_ref().map(|v| ("mirror", &v.tls)),
					self.smart_dns.as_ref().map(|v| ("SmartDNS", &v.tls)),
				]
				.into_iter()
				.flatten()
				.map(|(name, tls)| (name, tls, false)),
			)
			.filter(|(_, t, _)| !matches!(t, Tls::Off))
	}
	pub fn certificates(&self) -> Vec<(String, Tls)> {
		self.tls_settings()
			.map(|(n, t, _)| (n.to_owned(), t.clone()))
			.collect()
	}
	pub fn routes(&self) -> impl Iterator<Item = &Route> {
		self.listeners
			.iter()
			.filter(|b| !b.route.via.is_empty())
			.map(|b| &b.route)
			.chain(self.mirror_route.iter())
			.chain(self.dns_route.iter())
	}
}
fn proxy_auth(l: &Listener, anonymous: bool) -> Result<()> {
	ensure!(
		anonymous || l.auth.is_some() || l.listen.ip().is_loopback(),
		"non-loopback proxy or metrics listener requires authentication"
	);
	if let Some(a) = &l.auth {
		a.validate()?;
	}
	Ok(())
}
impl Login {
	pub(crate) fn validate(&self) -> Result<()> {
		ensure!(
			!self.username.contains(':')
				&& !self.username.trim().is_empty()
				&& !self.password.trim().is_empty()
				&& self.username.len() <= 255
				&& self.password.len() <= 255,
			"invalid credentials"
		);
		Ok(())
	}
}
