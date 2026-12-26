use crate::{cache, packages, ssh};
use anyhow::{Context, Result, bail, ensure};
use noyalib::Value;
use serde::Deserialize;
use std::{net::SocketAddr, path::PathBuf, sync::LazyLock};
use zeroize::Zeroizing;

pub const SAMPLE: &str = "socks:\n  listen: 127.0.0.1:1080\nupstreams:\n  - type: direct\n";

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
	pub telegram: Option<crate::telegram::Config>,
	pub dns: crate::net::Dns,
	#[serde(rename = "smartDns")]
	pub smart_dns: Option<crate::smart_dns::Config>,
	#[serde(rename = "shutdownTimeout", with = "awhile::serde")]
	pub shutdown_timeout: Option<std::time::Duration>,
	pub socks: Option<Listener>,
	pub http: Option<Listener>,
	pub vless: Option<crate::vless::Server>,
	pub mirror: Option<Mirror>,
	pub metrics: Option<Listener>,
	pub server: Option<ssh::Server>,
	pub tunnels: Vec<Tunnel>,
	pub upstreams: Vec<Upstream>,
	pub cache: Option<cache::Config>,
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tunnel {
	pub listen: SocketAddr,
	pub target: String,
}
#[derive(Clone, Deserialize)]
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
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Login {
	pub username: String,
	pub password: String,
}
#[derive(Clone, Deserialize, Default)]
#[serde(tag = "mode", rename_all = "lowercase", deny_unknown_fields)]
pub enum Tls {
	#[default]
	Off,
	Manual {
		cert: PathBuf,
		key: PathBuf,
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
fn acme_dir() -> PathBuf {
	"acme".into()
}

#[derive(Deserialize)]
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
#[derive(Deserialize)]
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

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Upstream {
	Direct,
	Ssh(Box<ssh::Ssh>),
	Socks5(Proxy),
	Http(Proxy),
	Https(Proxy),
	Vless(crate::vless::Client),
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proxy {
	#[serde(rename = "caFile")]
	pub ca_file: Option<PathBuf>,
	pub address: String,
	pub auth: Option<Login>,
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

fn expand(v: &mut Value) -> Result<()> {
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
	let mut yaml: Value = if let Some(path) = path {
		let input = Zeroizing::new(
			std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?,
		);
		noyalib::from_str(&input)
			.map_err(|e| anyhow::anyhow!("invalid YAML at {:?}", e.location()))?
	} else {
		Value::Mapping(Default::default())
	};
	expand(&mut yaml)?;
	let mut env = Zeroizing::new(
		std::env::vars()
			.filter_map(|(k, v)| {
				k.strip_prefix("RETR_").and_then(|key| {
					if matches!(key, "CONFIG" | "INSTANCE") {
						return None;
					}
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
					Some(format!("{path}={v}"))
				})
			})
			.collect::<Vec<_>>(),
	);
	env.sort();
	for arg in env.iter().chain(overrides) {
		let (path, value) = arg.split_once('=').context("expected --set key=value")?;
		let cursor = field(&mut yaml, path)?;
		*cursor = if matches!(
			path.rsplit('.').next(),
			Some(
				"uuid"
					| "shortId"
					| "privateKey"
					| "publicKey"
					| "password"
					| "token"
					| "username"
					| "hostKeyContent"
					| "authorizedKeysContent"
			)
		) || (path.ends_with(".listen") && value.parse::<SocketAddr>().is_ok())
		{
			Value::String(value.into())
		} else {
			let mut parsed = noyalib::from_str(value)
				.map_err(|_| anyhow::anyhow!("invalid override value for {path}"))?;
			// Подставляем многострочные ключи только в разобранные значения, а не в синтаксис YAML.
			match (path, &mut parsed) {
				("upstreams", Value::Sequence(items)) => {
					for item in items {
						if item.get("type").and_then(Value::as_str) == Some("ssh") {
							expand_key_fields(
								item,
								&["privateKeyContent", "knownHostsContent", "serverHostKey"],
							)?;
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
		ensure!(
			yaml.get("mirror").is_some_and(Value::is_mapping),
			"--no-auth requires mirror"
		);
		*field(&mut yaml, "mirror.auth.enabled")? = Value::Bool(false);
	}
	Ok(yaml)
}
pub fn parse(yaml: &Value) -> Result<Config> {
	let mut cfg: Config = noyalib::from_value(yaml).context("invalid config")?;
	if let Some(smart) = &mut cfg.smart_dns {
		smart.prepare()?;
	}
	cfg.validate()?;
	Ok(cfg)
}
impl Config {
	pub fn validate(&self) -> Result<()> {
		self.dns.validate()?;
		if let Some(bot) = &self.telegram {
			bot.validate()?;
		}
		let mut listeners = std::collections::HashSet::new();
		let mut listen = |addr: SocketAddr| {
			ensure!(addr.port() != 0, "listener port must be nonzero");
			ensure!(listeners.insert(addr), "duplicate listener {addr}");
			Ok::<(), anyhow::Error>(())
		};
		for l in [&self.http, &self.socks, &self.metrics]
			.into_iter()
			.flatten()
		{
			listen(l.listen)?;
			ensure!(
				l.auth.is_some() || l.listen.ip().is_loopback(),
				"non-loopback proxy or metrics listener requires authentication"
			);
			if let Some(a) = &l.auth {
				a.validate()?;
			}
		}
		ensure!(
			![&self.http, &self.metrics]
				.into_iter()
				.flatten()
				.any(|l| l.udp),
			"UDP is only available on the SOCKS5 listener"
		);
		ensure!(
			[&self.socks, &self.metrics]
				.into_iter()
				.flatten()
				.all(|l| l.site.is_none()),
			"site is only available on the HTTPS proxy"
		);
		if let Some(l) = &self.http
			&& let Some(site) = &l.site
		{
			ensure!(
				l.auth.is_some() && !matches!(l.tls, Tls::Off),
				"http.site requires TLS and proxy authentication"
			);
			site.validate()?;
		}
		if let Some(v) = &self.vless {
			listen(v.listen)?;
			v.validate()?;
			if let Tls::Auto { domain, .. } = &v.tls {
				for other in [
					self.http.as_ref().map(|l| &l.tls),
					self.mirror.as_ref().map(|l| &l.tls),
					self.metrics.as_ref().map(|l| &l.tls),
					self.smart_dns.as_ref().map(|l| &l.tls),
				]
				.into_iter()
				.flatten()
				{
					if let Tls::Auto { domain: other, .. } = other {
						ensure!(
							!domain
								.trim_end_matches('.')
								.eq_ignore_ascii_case(other.trim_end_matches('.')),
							"VLESS needs a separate ACME domain"
						);
					}
				}
			}
		}
		if let Some(l) = &self.socks {
			ensure!(
				!l.udp
					|| self
						.upstreams
						.iter()
						.any(|u| matches!(u, Upstream::Direct | Upstream::Socks5(_))),
				"SOCKS5 UDP requires a direct or SOCKS5 upstream"
			);
			ensure!(
				matches!(l.tls, Tls::Off),
				"tls on SOCKS listener is unsupported"
			)
		}
		if let Some(Tls::Auto { domain, .. }) = self.metrics.as_ref().map(|l| &l.tls) {
			for other in [
				self.http.as_ref().map(|l| &l.tls),
				self.mirror.as_ref().map(|l| &l.tls),
			]
			.into_iter()
			.flatten()
			{
				if let Tls::Auto { domain: other, .. } = other {
					ensure!(
						!domain
							.trim_end_matches('.')
							.eq_ignore_ascii_case(other.trim_end_matches('.')),
						"metrics need a separate ACME domain"
					);
				}
			}
		}
		if let Some(m) = &self.mirror {
			listen(m.listen)?;
			let u = url::Url::parse(&m.public_url)?;
			ensure!(
				u.origin().ascii_serialization() == m.public_url
					&& u.host().is_some()
					&& (u.scheme() == "https"
						|| (u.scheme() == "http" && matches!(m.tls, Tls::Off))),
				"mirror.publicUrl must be the canonical origin (no trailing slash)"
			);
			if let Tls::Auto { domain, .. } = &m.tls {
				if let Some(Tls::Auto {
					domain: proxy_domain,
					..
				}) = self.http.as_ref().map(|http| &http.tls)
				{
					ensure!(
						!proxy_domain
							.trim_end_matches('.')
							.eq_ignore_ascii_case(domain.trim_end_matches('.')),
						"HTTP and mirror need separate ACME domains or a shared external TLS endpoint"
					);
				}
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
		}
		if let Some(smart) = &self.smart_dns {
			smart.validate(self)?;
			for addr in smart.listeners() {
				if !self
					.mirror
					.as_ref()
					.is_some_and(|m| m.listen == addr && smart.shares(m))
				{
					listen(addr)?;
				}
			}
		}
		if let Some(s) = &self.server {
			listen(s.listen)?;
			s.validate()?;
		}
		for t in &self.tunnels {
			listen(t.listen)?;
			authority(&t.target)?;
		}
		let mut reverse = false;
		for out in &self.upstreams {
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
		if let Some(c) = &self.cache {
			c.validate()?;
			ensure!(!c.enabled || self.mirror.is_some(), "cache requires mirror");
		}
		ensure!(!listeners.is_empty() || reverse, "no listeners configured");
		if self.socks.is_some()
			|| self.http.is_some()
			|| self.vless.is_some()
			|| self.mirror.is_some()
			|| self.smart_dns.is_some()
			|| !self.tunnels.is_empty()
		{
			ensure!(
				!self.upstreams.is_empty(),
				"set upstreams explicitly (use type: direct for direct access)"
			);
		}
		Ok(())
	}
}
impl Login {
	fn validate(&self) -> Result<()> {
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
