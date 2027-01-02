use super::*;
use sha2::{Digest, Sha256};
use std::{
	collections::HashSet,
	hash::{Hash, Hasher},
};

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Raw {
	updates: crate::updates::Config,
	telegram: Option<crate::telegram::Config>,
	management: Option<crate::management::Config>,
	#[serde(with = "awhile::serde")]
	shutdown_timeout: Option<std::time::Duration>,
	dns: Option<crate::net::Dns>,
	upstreams: Vec<Value>,
	listeners: Vec<Value>,
	socks: Option<Value>,
	http: Option<Value>,
	vless: Option<Value>,
	server: Option<Value>,
	mirror: Option<Value>,
	smart_dns: Option<Value>,
	tunnels: Vec<Value>,
	metrics: Option<Listener>,
	dashboard: Option<crate::dashboard::Config>,
	cache: Option<cache::Config>,
}

type ShortForm = (&'static str, &'static str, fn(&mut Raw) -> Option<Value>);

const SHORT_FORMS: [ShortForm; 6] = [
	("socks", "socks5", |r| r.socks.take()),
	("http", "http", |r| r.http.take()),
	("vless", "vless", |r| r.vless.take()),
	("server", "ssh", |r| r.server.take()),
	("mirror", "mirror", |r| r.mirror.take()),
	("smartDns", "smartDns", |r| r.smart_dns.take()),
];

pub type Fingerprint = [u8; 32];

#[derive(Clone)]
pub struct Route {
	pub role: Role,
	pub name: String,
	pub via: Vec<usize>,
	pub hash: Fingerprint,
}

#[derive(Copy, Clone, PartialEq, Eq, Hash)]
pub enum Role {
	Proxy,
	Mirror,
	Smart,
}

pub struct Binding {
	pub route: Route,
	pub kind: Input,
}
#[derive(Hash)]
pub enum Input {
	Socks(Listener, bool),
	Mixed(Listener),
	Http(Listener),
	Vless(Box<crate::vless::Server>),
	TelegramWeb(Box<crate::telegram_web::Config>),
	Tunnel(Tunnel),
	TurnServer(Box<crate::turn::Server>),
	TurnUdp(Box<crate::turn::Local>),
	Ssh(Box<ssh::Server>),
}

impl Input {
	pub fn listen(&self) -> SocketAddr {
		match self {
			Self::Socks(l, _) | Self::Mixed(l) | Self::Http(l) => l.listen,
			Self::Vless(v) => v.listen,
			Self::TelegramWeb(w) => w.listen,
			Self::Tunnel(t) => t.listen,
			Self::TurnServer(t) => t.listen,
			Self::TurnUdp(t) => t.listen,
			Self::Ssh(s) => s.listen,
		}
	}
	pub fn label(&self) -> &'static str {
		match self {
			Self::Socks(..) => "socks5",
			Self::Mixed(_) => "mixed",
			Self::Http(l) if !matches!(l.tls, Tls::Off) => "https",
			Self::Http(_) => "http",
			Self::Vless(v) => v.label(),
			Self::TelegramWeb(_) => "telegramWeb",
			Self::Tunnel(_) => "tunnel",
			Self::TurnServer(_) => "turnServer",
			Self::TurnUdp(_) => "turnUdp",
			Self::Ssh(_) => "ssh",
		}
	}
	pub(crate) fn domain(&self) -> Option<&str> {
		match self {
			Self::TelegramWeb(w) => Some(&w.domain),
			Self::Http(l) => match &l.tls {
				Tls::Auto { domain, .. } | Tls::Manual { domain, .. } if !domain.is_empty() => {
					Some(domain)
				}
				_ => None,
			},
			_ => None,
		}
	}
	pub fn tls(&self) -> Option<&Tls> {
		match self {
			Self::Http(l) => Some(&l.tls),
			Self::Vless(v) => Some(&v.tls),
			Self::TelegramWeb(w) => Some(&w.tls),
			_ => None,
		}
	}
}

fn ident(item: &mut Value, default: Option<String>) -> Result<String> {
	let name = match item.remove("name") {
		Some(Value::String(name)) => name,
		None => default.context("listener name required")?,
		_ => bail!("name must be a string"),
	};
	ensure!(
		!name.is_empty()
			&& name.len() <= 64
			&& name
				.bytes()
				.all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.' | b'_')),
		"invalid name (use 1-64 letters, numbers, dot, dash or underscore)"
	);
	Ok(name)
}

// Сравниваем настройки только внутри одного процесса, после применения значений
// по умолчанию. Сериализовать YAML с ключами и паролями для этого не нужно.
#[derive(Default)]
struct Identity(Sha256);

impl Hasher for Identity {
	fn write(&mut self, bytes: &[u8]) {
		self.0.update(bytes.len().to_le_bytes());
		self.0.update(bytes);
	}

	fn finish(&self) -> u64 {
		u64::from_le_bytes(self.0.clone().finalize()[..8].try_into().unwrap())
	}
}

impl Identity {
	fn of(settings: impl Hash) -> Self {
		let mut identity = Self::default();
		settings.hash(&mut identity);
		identity
	}

	fn fingerprint(self) -> Fingerprint {
		self.0.finalize().into()
	}

	// Путь не меняется при ротации секрета или замене каталога сайта.
	#[cfg(unix)]
	fn file(&mut self, path: Option<&std::path::Path>) {
		use std::os::unix::fs::MetadataExt;
		path.and_then(|p| p.metadata().ok())
			.map(|m| (m.dev(), m.ino(), m.size(), m.ctime(), m.ctime_nsec()))
			.hash(self);
	}

	#[cfg(windows)]
	fn file(&mut self, path: Option<&std::path::Path>) {
		use std::os::windows::fs::MetadataExt;
		path.and_then(|p| p.metadata().ok())
			.map(|m| {
				(
					m.file_size(),
					m.creation_time(),
					m.last_write_time(),
					m.file_attributes(),
				)
			})
			.hash(self);
	}

	fn tls(&mut self, tls: &Tls) {
		if let Tls::Manual { cert, key, .. } = tls {
			self.file(Some(cert));
			self.file(Some(key));
		}
	}
}

impl Upstream {
	fn fingerprint(&self, name: &str, dns: Fingerprint) -> Fingerprint {
		let mut hash = Identity::of((dns, name, self));
		if let Some(turn) = self.turn() {
			hash.file(turn.ca_file.as_deref());
		}
		if let Some(relay) = self.relay() {
			hash.file(relay.ca_file.as_deref());
		}
		match self {
			Self::Ssh(s) => {
				hash.file(s.private_key.as_deref());
				if s.server_host_key.is_none() && s.known_hosts_content.is_none() {
					let default = std::env::home_dir()
						.filter(|dir| dir.is_absolute())
						.map(|dir| dir.join(".ssh/known_hosts"));
					hash.file(s.known_hosts.as_deref().or(default.as_deref()));
				}
			}
			Self::Https(p) => hash.file(p.ca_file.as_deref()),
			Self::Vless(v) => hash.file(v.ca_file.as_deref()),
			Self::Direct | Self::Http(_) | Self::Socks5(_) => {}
		}
		hash.fingerprint()
	}
}

impl Config {
	pub(crate) fn dns_identity(&self) -> Fingerprint {
		Identity::of(&self.dns).fingerprint()
	}

	pub(crate) fn short_form_keys() -> impl Iterator<Item = &'static str> {
		SHORT_FORMS.iter().map(|(name, _, _)| *name)
	}

	pub(crate) fn tunnel_name(index: usize) -> String {
		format!("tunnel-{}", index + 1)
	}

	pub(super) fn fingerprints(&mut self) {
		let dns = self.dns_identity();
		self.identities = self
			.upstreams
			.iter()
			.zip(&self.names)
			.map(|(upstream, name)| upstream.fingerprint(name, dns))
			.collect();
		let assign = |route: &mut Route, mut hash: Identity| {
			(route.role, &route.name).hash(&mut hash);
			for &i in &route.via {
				self.identities[i].hash(&mut hash);
			}
			route.hash = hash.fingerprint();
		};
		for binding in &mut self.listeners {
			let mut hash = Identity::of(&binding.kind);
			if let Some(tls) = binding.kind.tls() {
				hash.tls(tls);
			}
			match &binding.kind {
				Input::Http(l) => hash.file(l.site.as_ref().and_then(|s| s.directory.as_deref())),
				Input::TelegramWeb(w) => hash.file(w.site.directory.as_deref()),
				Input::Ssh(s) => {
					hash.file(s.host_key.as_deref());
					hash.file(s.authorized_keys.as_deref());
				}
				Input::TurnUdp(t) => hash.file(t.turn_relay.ca_file.as_deref()),
				Input::Socks(..)
				| Input::Mixed(_)
				| Input::Vless(_)
				| Input::Tunnel(_)
				| Input::TurnServer(_) => {}
			}
			assign(&mut binding.route, hash);
		}
		if let (Some(m), Some(route)) = (&self.mirror, &mut self.mirror_route) {
			let mut hash = Identity::of((m, self.cache.as_ref().filter(|c| c.enabled)));
			hash.tls(&m.tls);
			for repo in m.sources.repositories.values() {
				hash.file(repo.ca.as_deref());
			}
			assign(route, hash);
		}
		if let (Some(s), Some(route)) = (&self.smart_dns, &mut self.dns_route) {
			let mut hash = Identity::of(s);
			hash.tls(&s.tls);
			assign(route, hash);
		}
	}
}

pub fn resolve(names: &[String], via: Option<&[String]>) -> Result<Vec<usize>> {
	let Some(via) = via else {
		return Ok((0..names.len()).collect());
	};
	ensure!(!via.is_empty(), "via cannot be empty");
	let mut seen = HashSet::new();
	via.iter()
		.map(|name| {
			ensure!(seen.insert(name), "duplicate upstream in via");
			names
				.iter()
				.position(|v| v == name)
				.context("unknown upstream in via")
		})
		.collect()
}

fn typed<T: serde::de::DeserializeOwned + 'static>(item: &Value) -> Result<T> {
	noyalib::from_value(item).context("invalid settings")
}

impl TryFrom<Raw> for Config {
	type Error = anyhow::Error;
	fn try_from(mut raw: Raw) -> Result<Self> {
		if let Some(m) = &raw.management {
			ensure!(
				m.agent.is_some() || m.hub.is_some(),
				"management needs a hub or agent"
			);
		}
		let short = SHORT_FORMS.map(|(name, kind, take)| (name, kind, take(&mut raw)));
		let mut cfg = Config {
			updates: raw.updates,
			telegram: raw.telegram,
			management: raw.management.unwrap_or_default(),
			shutdown_timeout: raw.shutdown_timeout,
			metrics: raw.metrics,
			dashboard: raw.dashboard,
			cache: raw.cache,
			dns: raw.dns.unwrap_or_default(),
			..Default::default()
		};
		for (i, mut item) in raw.upstreams.into_iter().enumerate() {
			let name = ident(&mut item, Some((i + 1).to_string()))?;
			ensure!(!cfg.names.contains(&name), "duplicate upstream name");
			cfg.names.push(name);
			cfg.upstreams.push(typed(&item)?);
		}
		let mut names = HashSet::new();
		let mut add = |mut item: Value, legacy: Option<(&str, String)>| -> Result<()> {
			let shorthand = legacy.is_some();
			let (kind, default) = match legacy {
				Some((k, n)) => (k.to_owned(), Some(n)),
				None => (
					typed(&item.remove("type").context("missing listener type")?)?,
					None,
				),
			};
			let name = ident(&mut item, default)?;
			ensure!(names.insert(name.clone()), "duplicate listener name");
			let selection: Option<Vec<String>> =
				item.remove("via").as_ref().map(typed).transpose()?;
			let via = if matches!(kind.as_str(), "ssh" | "turnServer" | "turnUdp") {
				ensure!(selection.is_none(), "{kind} does not accept via");
				Vec::new()
			} else {
				ensure!(
					shorthand || selection.is_some() || cfg.names.len() <= 1,
					"listener with multiple upstreams requires via"
				);
				let via = resolve(&cfg.names, selection.as_deref())?;
				ensure!(
					!via.is_empty(),
					"set upstreams explicitly (use type: direct for direct access)"
				);
				via
			};
			let route = |role| Route {
				role,
				name,
				via,
				hash: [0; 32],
			};
			let kind = match kind.as_str() {
				"socks5" => {
					let mut anonymous = false;
					if let Some(auth) = item.get_mut("auth")
						&& let Some(enabled) = auth.remove("enabled")
						&& !typed::<bool>(&enabled)?
					{
						ensure!(
							auth.as_mapping().is_some_and(|m| m.is_empty()),
							"anonymous SOCKS5 must not contain credentials"
						);
						item.remove("auth");
						anonymous = true;
					}
					Input::Socks(typed(&item)?, anonymous)
				}
				"mixed" => Input::Mixed(typed(&item)?),
				"http" | "https" => {
					let mut l: Listener = typed(&item)?;
					if let Tls::Auto { domain, .. } = &mut l.tls
						&& !domain.is_empty()
					{
						*domain = fields::normalize_domain(domain)
							.context("invalid HTTP proxy tls.domain")?;
					}
					ensure!(
						kind != "https" || !matches!(l.tls, Tls::Off),
						"https listener requires TLS"
					);
					Input::Http(l)
				}
				"vless" => Input::Vless(typed(&item).context("invalid VLESS settings")?),
				"telegramWeb" => {
					let mut cfg: Box<crate::telegram_web::Config> = typed(&item)?;
					cfg.prepare()?;
					Input::TelegramWeb(cfg)
				}
				"tunnel" => Input::Tunnel(typed(&item)?),
				"turnServer" => Input::TurnServer(typed(&item)?),
				"turnUdp" => Input::TurnUdp(typed(&item)?),
				"ssh" => Input::Ssh(typed(&item)?),
				"mirror" => {
					ensure!(cfg.mirror.is_none(), "configure one mirror");
					cfg.mirror = Some(typed(&item)?);
					cfg.mirror_route = Some(route(Role::Mirror));
					return Ok(());
				}
				"smartDns" => {
					ensure!(cfg.smart_dns.is_none(), "configure one SmartDNS");
					cfg.smart_dns = Some(typed(&item)?);
					cfg.dns_route = Some(route(Role::Smart));
					return Ok(());
				}
				_ => bail!("invalid listener type"),
			};
			let route = route(Role::Proxy);
			cfg.listeners.push(Binding { route, kind });
			Ok(())
		};
		for (name, kind, v) in short {
			if let Some(item) = v {
				add(item, Some((kind, name.to_owned())))?
			}
		}
		for (i, item) in raw.tunnels.into_iter().enumerate() {
			add(item, Some(("tunnel", Self::tunnel_name(i))))?;
		}
		for item in raw.listeners {
			add(item, None)?;
		}
		Ok(cfg)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn https_relay_is_explicit_and_never_relaxes_transport_checks() -> Result<()> {
		let cfg = |exit: &str, relay: &str, udp| -> Result<_> {
			parse(&noyalib::from_str(&format!(
				"socks: {{listen: '127.0.0.1:8080', udp: {udp}}}\nupstreams: [{{type: {exit}, httpsRelay: {relay}}}]"
			))?)
		};
		let proxy = "socks5, address: 'upstream.invalid:1080'";
		let relay = "{address: 'edge.invalid:443', ip: 192.0.2.1, auth: {username: user, password: fixture}}";
		let route =
			|relay: &str| Ok::<_, anyhow::Error>(cfg(proxy, relay, false)?.listeners[0].route.hash);
		let original = route(relay)?;
		for (field, replacement) in [
			("edge.invalid", "new.invalid"),
			("192.0.2.1", "'2001:db8::1'"),
			("fixture", "rotated"),
		] {
			assert_ne!(original, route(&relay.replace(field, replacement))?);
		}
		let dir = tempfile::tempdir()?;
		let ca = dir.path().join("relay.pem");
		let pinned = format!(
			"{{address: 'edge.invalid:443', caFile: '{}'}}",
			ca.display()
		);
		let cert = rcgen::generate_simple_self_signed(vec!["edge.invalid".into()])?
			.cert
			.pem();
		std::fs::write(&ca, &cert)?;
		let first = route(&pinned)?;
		assert_eq!(first, route(&pinned)?);
		std::fs::write(&ca, format!("{cert}\n{cert}"))?;
		assert_ne!(first, route(&pinned)?);
		assert!(cfg(proxy, relay, true).is_err());
		assert!(cfg("direct", relay, false).is_err());
		let vless =
			"vless, address: 'upstream.invalid:443', uuid: 49ccf012-982f-477f-87cd-4735e12364f2";
		cfg(vless, relay, false)?;
		assert!(cfg(&format!("{vless}, flow: xtls-rprx-vision"), relay, false).is_err());
		for invalid in [
			"null",
			"{}",
			"{address: 'edge.invalid'}",
			"{address: 'https://edge.invalid:443'}",
			"{address: 'user:password@edge.invalid:443'}",
			"{address: 'edge.invalid:443', ip: null}",
			"{address: 'edge.invalid:443', ip: '::ffff:0.0.0.0'}",
			"{address: 'edge.invalid:443', ip: 'other.invalid'}",
			"{address: 'edge.invalid:443', auth: null}",
			"{address: 'edge.invalid:443', auth: {username: user}}",
			"{address: 'edge.invalid:443', auth: {username: 'a:b', password: test}}",
			"{address: 'edge.invalid:443', insecure: true}",
			"{address: 'edge.invalid:443', caFile: null}",
			"{address: 'edge.invalid:443', caFile: '/missing/ca.pem'}",
			"{address: '192.0.2.1:443', ip: 192.0.2.2}",
			"{address: 'UPSTREAM.invalid.:1080'}",
		] {
			assert!(cfg(proxy, invalid, false).is_err(), "{invalid}");
		}
		Ok(())
	}

	#[test]
	fn direct_and_disabled_tls_reject_unused_settings() -> Result<()> {
		let doc = "http: {listen: '127.0.0.1:8080', tls: {mode: off}}\nupstreams: [{name: local, type: direct}]";
		parse(&noyalib::from_str(doc)?)?;
		for (variant, key) in [
			("direct", "address"),
			("direct", "extra"),
			("off", "cert"),
			("off", "extra"),
		] {
			let invalid = doc.replace(variant, &format!("{variant}, {key}: unused"));
			assert!(
				parse(&noyalib::from_str(&invalid)?).is_err(),
				"{variant}.{key}"
			);
		}
		Ok(())
	}

	#[test]
	fn listener_overlap_uses_addresses_not_just_ports() -> Result<()> {
		let pair = |socks: &str, panel: &str| {
			parse(&noyalib::from_str(&format!(
				"upstreams: [{{type: direct}}]\nsocks: {{listen: '{socks}:1234', auth: {{enabled: false}}}}\ndashboard: {{listen: '{panel}:1234'}}"
			))?)
		};
		for (a, b) in [
			("0.0.0.0", "127.0.0.1"),
			("[::]", "[::1]"),
			("127.0.0.1", "[::ffff:127.0.0.1]"),
		] {
			assert!(pair(a, b).is_err(), "{a}, {b}");
			assert!(pair(b, a).is_err(), "{b}, {a}");
		}
		if let Ok(v6) = tokio::net::TcpSocket::new_v6() {
			let ipv6_only = socket2::SockRef::from(&v6).only_v6()?;
			assert_eq!(pair("[::]", "127.0.0.1").is_ok(), ipv6_only);
			assert_eq!(pair("0.0.0.0", "[::]").is_ok(), ipv6_only);
		}
		pair("127.0.0.1", "127.0.0.2")?;
		pair("0.0.0.0", "[::1]")?;
		Ok(())
	}

	const SHARED: &str = r#"
upstreams: [{type: direct}]
listeners:
  - name: chat
    type: telegramWeb
    listen: '127.0.0.1:9443'
    domain: Chat.Example.org.
    keys: [{name: demo, secret: dd000102030405060708090a0b0c0d0e0f}]
    tls: {mode: manual, cert: chat.pem, key: chat.key}
    site: {theme: ceramics}
  - name: work
    type: telegramWeb
    listen: '127.0.0.1:9443'
    domain: work.example.org
    keys: [{name: demo, secret: dd11111111111111111111111111111111}]
    tls: {mode: auto}
    site: {theme: timber}
  - name: edge
    type: https
    listen: '127.0.0.1:9443'
    tls: {mode: manual, cert: edge.pem, key: edge.key, domain: Bücher.Example.}
  - name: second
    type: http
    listen: '127.0.0.1:9443'
    tls: {mode: auto, domain: Other.Example.org.}
"#;

	const DNS_AND_MIRROR: &str = r#"
smartDns:
  name: resolver
  domain: DNS.Example.org.
  tls: {mode: manual, cert: dns.pem, key: dns.key}
  sni: {listen: '127.0.0.1:9443'}
  dot: {enabled: false}
  doh: {listen: '127.0.0.1:8443'}
  publicIp: 192.0.2.1
  rules: {proxy: {domains: [example.net]}}
mirror:
  name: packages
  listen: '127.0.0.1:8443'
  publicUrl: https://mirror.example.org
  auth: {password: test}
  tls: {mode: manual, cert: mirror.pem, key: mirror.key}
  sources:
    npm:
      home: {url: 'https://origin.example.com/', host: npm.example.org}
      other: {url: 'https://other.example.com/', port: 5443}
"#;

	fn config(yaml: &str) -> Result<Config> {
		parse(&noyalib::from_str(yaml)?)
	}

	#[test]
	fn shared_listeners_are_grouped_by_exact_socket_and_effective_names() -> Result<()> {
		let main: SocketAddr = "127.0.0.1:9443".parse()?;
		let doh: SocketAddr = "127.0.0.1:8443".parse()?;
		let cfg = config(SHARED)?;
		let groups = cfg.sni_groups()?;
		assert_eq!(cfg.local_listeners(), [main]);
		assert_eq!(groups.len(), 1);
		assert_eq!(groups[&main].len(), 4);
		assert_eq!(groups[&main]["chat"], ["chat.example.org"]);
		assert_eq!(groups[&main]["work"], ["work.example.org"]);
		assert_eq!(groups[&main]["edge"], ["xn--bcher-kva.example"]);
		assert_eq!(groups[&main]["second"], ["other.example.org"]);

		let cfg = config(&format!("{SHARED}{DNS_AND_MIRROR}"))?;
		let groups = cfg.sni_groups()?;
		assert_eq!(groups.len(), 2);
		assert_eq!(groups[&main]["resolver"], ["dns.example.org"]);
		assert_eq!(groups[&doh]["resolver"], ["dns.example.org"]);
		assert_eq!(
			groups[&doh]["packages"],
			["mirror.example.org", "npm.example.org"]
		);
		assert_eq!(
			cfg.local_listeners(),
			[main, doh, "127.0.0.1:5443".parse()?]
		);

		let plain = config(&format!(
			"{SHARED}
smartDns:
  plain: {{listen: '127.0.0.1:5353'}}
  sni: {{listen: '{main}'}}
  publicIp: 192.0.2.1
  rules: {{proxy: {{domains: [example.net]}}}}"
		))?;
		assert!(plain.sni_groups()?[&main]["smartDns"].is_empty());
		Ok(())
	}

	#[test]
	fn shared_port_rejects_duplicate_names_and_non_sni_owners() {
		let yaml = format!("{SHARED}{DNS_AND_MIRROR}");
		for (from, to) in [
			("Bücher.Example.", "chat.example.org"),
			("Chat.Example.org.", "xn--bcher-kva.example"),
			("Chat.Example.org.", "DNS.example.org"),
			("Other.Example.org.", "work.example.org"),
			("mirror.example.org", "dns.example.org"),
			("npm.example.org", "dns.example.org"),
			("mirror.example.org", "127.0.0.1"),
			(", domain: Bücher.Example.", ""),
			("auto, domain: Other.Example.org.", "off"),
			("port: 5443", "port: 9443"),
			("dot: {enabled: false}", "dot: {listen: '127.0.0.1:9443'}"),
			("9443'\n    domain: Chat", "8443'\n    domain: Npm"),
			(
				"127.0.0.1:9443'\n    domain: Chat",
				"0.0.0.0:9443'\n    domain: Chat",
			),
		] {
			assert!(config(&yaml.replace(from, to)).is_err(), "{from} → {to}");
		}
		for extra in ["metrics", "dashboard", "socks", "http"] {
			assert!(config(&format!("{yaml}\n{extra}: {{listen: '127.0.0.1:9443'}}")).is_err());
		}
	}

	#[test]
	fn manual_domain_only_applies_to_http_proxies() -> Result<()> {
		let proxy = "upstreams: [{type: direct}]
http:
  listen: '127.0.0.1:9443'
  tls: {mode: manual, cert: proxy.pem, key: proxy.key}";
		assert!(config(proxy)?.sni_groups()?.is_empty());
		let named = proxy.replace("proxy.key", "proxy.key, domain: proxy.example.org");
		let cfg = config(&named)?;
		assert!(
			matches!(&cfg.certificates()[0].1,Tls::Manual{domain,..} if domain=="proxy.example.org")
		);
		for bad in ["127.0.0.1", "'*.example.org'", "'bad value'", "''"] {
			assert!(
				config(&named.replace("proxy.example.org", bad)).is_err(),
				"{bad}"
			);
		}
		for service in ["dashboard", "metrics"] {
			assert!(config(&named.replace("http:", &format!("{service}:"))).is_err());
		}
		assert!(
			config(&SHARED.replace("key: chat.key", "key: chat.key, domain: chat.example.org"))
				.is_err()
		);
		Ok(())
	}

	#[test]
	fn fingerprints_follow_effective_settings_and_ordered_dependencies() -> Result<()> {
		let key = |dns: &str, pool: &str, password: &str, via: &str| -> Result<_> {
			let cfg = parse(&noyalib::from_str(&format!(
				r#"
{dns}
upstreams:
  - {{type: ssh, name: a, host: ssh.example.org, username: test, serverHostKey: fixture, privateKeyContent: fixture{pool}}}
  - {{type: direct, name: b}}
listeners:
  - {{type: socks5, name: proxy, listen: '127.0.0.1:1234', auth: {{username: admin, password: {password}}}, via: [{via}]}}
"#
			))?)?;
			Ok(cfg.listeners[0].route.hash)
		};
		let a = key("", "", "one", "a,b")?;
		assert_eq!(
			a,
			key(
				"dns: {mode: auto}",
				", port: 22, pool: {idleTimeout: 5m}",
				"one",
				"a,b"
			)?
		);
		assert_ne!(a, key("", "-rotated", "one", "a,b")?);
		assert_ne!(a, key("", ", port: 2222", "one", "a,b")?);
		assert_ne!(a, key("", "", "two", "a,b")?);
		assert_ne!(a, key("", "", "one", "b,a")?);
		assert_ne!(a, key("dns: {mode: system}", "", "one", "a,b")?);
		assert_eq!(
			key("", "", "one", "b")?,
			key("", ", port: 2222", "one", "b")?
		);
		Ok(())
	}

	#[test]
	fn smart_dns_fingerprint_uses_normalized_acme_domain() -> Result<()> {
		let key = |domain, extra| -> Result<_> {
			let cfg = parse(&noyalib::from_str(&format!(
				"upstreams: [{{type: direct}}]\nsmartDns: {{domain: {domain}, tls: {{mode: auto{extra}}}}}"
			))?)?;
			Ok(cfg.dns_route.unwrap().hash)
		};
		let a = key("DNS.EXAMPLE.", "")?;
		assert_eq!(a, key("dns.example", ", domain: dns.example")?);
		assert_ne!(a, key("other.example", "")?);
		Ok(())
	}

	#[test]
	fn mirror_reuses_sorted_sources_and_tracks_only_enabled_cache() -> Result<()> {
		let key = |sources, cache| -> Result<_> {
			let cfg = parse(&noyalib::from_str(&format!(
				r#"
upstreams: [{{type: direct}}]
mirror:
  listen: 127.0.0.1:8080
  publicUrl: http://127.0.0.1:8080
  auth: {{enabled: false}}
  sources: {{fixed: {{{sources}}}}}
{cache}
"#
			))?)?;
			Ok(cfg.mirror_route.unwrap().hash)
		};
		let a = "first: 'https://a.example', second: 'https://b.example'";
		let b = "second: 'https://b.example', first: 'https://a.example'";
		assert_eq!(key(a, "")?, key(b, "cache: {enabled: false}")?);
		assert_ne!(key(a, "")?, key(a, "cache: {enabled: true, ttl: 1h}")?);
		Ok(())
	}

	#[test]
	fn rotating_a_file_at_the_same_path_updates_the_route() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let file = dir.path().join("ca.pem");
		let doc = format!(
			"upstreams: [{{type: https, address: test:443, caFile: '{}'}}]\nsocks: {{listen: '127.0.0.1:1234'}}",
			file.display()
		);
		let key =
			|| Ok::<_, anyhow::Error>(parse(&noyalib::from_str(&doc)?)?.listeners[0].route.hash);
		std::fs::write(&file, "first")?;
		let first = key()?;
		assert_eq!(first, key()?);
		std::fs::write(&file, "second")?;
		assert_ne!(first, key()?);
		Ok(())
	}
}
