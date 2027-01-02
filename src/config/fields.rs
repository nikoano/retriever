pub use crate::smart_dns::rules::normalize as normalize_domain;
pub use crate::telegram_web::{
	MAX_STREAMS as TELEGRAM_WEB_MAX_STREAMS, telegram_web_limits, valid_telegram_web_secret,
};

// Пути массивов используют тип элемента (listeners, upstreams) или # вместо индекса.
pub(crate) const FORMATS: &str = "helm fixed oci maven gradle npm pypi cargo nuget gems go composer debian ubuntu alpine rpm github";
pub(crate) const WRITABLE: &[&str] = &[
	"oci", "maven", "gradle", "npm", "pypi", "nuget", "cargo", "gems",
];
pub(crate) const SSH_KEYS: &[&str] = &["privateKey", "privateKeyContent", "privateKeyPassphrase"];
pub(crate) const SOURCE_ADDRESS: &[&str] = &["host", "port"];

pub fn secret(path: &[&str]) -> bool {
	matches!(
		path,
		[
			..,
			"password"
				| "privateKeyContent"
				| "meetingLink"
				| "privateKeyPassphrase"
				| "hostKeyContent"
				| "uuid"
				| "secret"
				| "token"
		] | [.., "reality", "privateKey"]
	)
}

pub(crate) fn literal(path: &[&str]) -> bool {
	secret(path)
		|| ssh_text(path)
		|| matches!(
			path,
			[
				..,
				"shortId" | "privateKey" | "publicKey" | "username" | "authorizedKeysContent"
			]
		)
}

pub fn has(path: &[&str], name: &str) -> bool {
	fields(path).split_whitespace().any(|key| key == name)
}

pub fn upstream_field(protocol: &str, key: &str, agent: bool) -> bool {
	if protocol == "ssh" && agent && SSH_KEYS.contains(&key) {
		return false;
	}
	let key = match key {
		"username" | "password" if protocol != "ssh" => "auth",
		_ => key,
	};
	has(&["upstreams", protocol], key)
}

pub fn fields(path: &[&str]) -> &'static str {
	if let ["management", "agent", "profiles", _, subpath @ ..] = path {
		return match subpath {
			[] => {
				"listeners upstreams socks http vless mirror smartDns server tunnels dns metrics dashboard cache shutdownTimeout"
			}
			["management" | "telegram", ..] => "",
			_ => fields(subpath),
		};
	}
	match path {
		[] => {
			"listeners upstreams socks http vless mirror smartDns telegram server tunnels dns metrics dashboard cache shutdownTimeout management updates"
		}
		["updates"] => "enabled transport via mirror auth",
		["updates", "mirror"] => "",
		["management"] => "hub agent",
		["management", "hub"] => "listen tls clients services readers",
		["management", "hub", "services", "#"] => "name type url",
		["management", "hub", "readers", "#"] => "name token services",
		["management", "hub", "clients", "#"] => "name token",
		["management", "agent"] => {
			"url token via interval idleInterval wakeSsh caFile role pollInterval rollbackTimeout profiles allowControl"
		}
		["listeners", kind] => match *kind {
			"socks5" | "mixed" => "name type listen via auth udp",
			"http" | "https" => "name type listen via auth tls site",
			"vless" => "name type listen via uuid tls flow reality",
			"telegramWeb" => "name type listen via domain keys tls site carrier limits",
			"tunnel" => "name type listen via target",
			"turnServer" => "name type listen target protocol privateKeyContent publicKey",
			"turnUdp" => "name type listen turnRelay",
			"ssh" => {
				"name type listen username hostKey hostKeyContent authorizedKeys authorizedKeysContent allowReverse gatewayPorts"
			}
			"mirror" => "name type listen via publicUrl auth tls sources",
			"smartDns" => {
				"name type via domain publicIp publicIpv6 tls dot doh plain access sni rules"
			}
			_ => "name type",
		},
		["upstreams", kind] => match *kind {
			"ssh" => {
				"name type host port username agent privateKey privateKeyContent privateKeyPassphrase knownHosts knownHostsContent serverHostKey pool reverse httpsRelay turnRelay"
			}
			"socks5" | "http" => "name type address auth httpsRelay turnRelay",
			"https" => "name type address auth caFile httpsRelay turnRelay",
			"vless" => "name type address uuid serverName caFile flow reality httpsRelay turnRelay",
			_ => "name type",
		},
		[.., "turnRelay"] => {
			"provider meetingLink address transport ip auth caFile peer privateKeyContent publicKey"
		}
		["upstreams", _, "httpsRelay"] => "address ip auth caFile",
		[.., "socks"] => "listen auth udp via name",
		[.., "http"] => "listen auth tls site via name",
		[.., "telegramWeb", "keys", "#"] => "name secret",
		[.., "telegramWeb", "limits"] => {
			"maxSessions maxPendingBootstraps maxStreams maxOpensPerSecond"
		}
		[.., "site"] => "theme directory",
		[.., "dashboard"] => "listen auth tls refreshInterval history",
		[.., "socks", "auth"] | ["listeners", "socks5", "auth"] => "username password enabled",
		[.., "metrics"] => "listen auth tls",
		[.., "vless"] => "listen uuid tls flow reality via name",
		["upstreams", "vless", "reality"] => "publicKey shortId",
		[.., "vless", "reality"] => "serverName target privateKey shortId",
		[.., "mirror"] => "listen publicUrl auth tls sources via name",
		[.., "mirror", "auth"] => "enabled password",
		[.., "mirror", "sources", _, _, "auth"] => "mode username password token",
		[.., "mirror", "sources", "oci", _] => "url host port auth push allowedIps ca tokenUrl",
		[.., "mirror", "sources", "pypi", _] => "url host port auth push allowedIps ca uploadUrl",
		[.., "mirror", "sources", format, _] if WRITABLE.contains(format) => {
			"url host port auth push allowedIps ca"
		}
		[.., "mirror", "sources", _, _] => "url host port auth allowedIps ca",
		[.., "auth"] => "username password",
		[.., "tls"] => "mode domain directory staging cert key",
		[.., "mirror", "sources"] => FORMATS,
		[.., "cache"] => "enabled directory maxSize ttl",
		[.., "telegram"] => {
			"token admins instanceName serverIp transport via notifications doctorUrl rollbackTimeout"
		}
		[.., "dns"] => "mode servers additional exclude",
		[.., "smartDns"] => {
			"domain publicIp publicIpv6 tls dot doh plain access sni rules via name"
		}
		[.., "doh" | "dot"] => "enabled listen",
		[.., "plain"] => "enabled listen access",
		[.., "sni"] => "listen access",
		[.., "access"] => "allow deny",
		[.., "rules"] => "default direct proxy geoIp refreshInterval directory",
		[.., "direct" | "proxy"] => "profiles domains files sources cidrs countries",
		[.., "geoIp"] => "file url refreshInterval",
		[.., "server"] => {
			"listen username hostKey hostKeyContent authorizedKeys authorizedKeysContent allowReverse gatewayPorts name"
		}
		[.., "tunnels", "#"] => "listen target via name",
		[.., "reverse", "#"] => "listen target",
		[.., "pool"] => {
			"minConnections maxConnections targetChannelsPerConnection maxChannelsPerConnection maxConcurrentHandshakes maxQueue idleTimeout timeout"
		}
		_ => "",
	}
}

pub(crate) fn ssh_text(path: &[&str]) -> bool {
	matches!(
		path,
		[
			"upstreams",
			"ssh",
			"privateKey"
				| "privateKeyContent"
				| "privateKeyPassphrase"
				| "knownHosts"
				| "knownHostsContent"
				| "serverHostKey"
		]
	)
}

pub fn local_protocols() -> &'static [&'static str] {
	static TYPES: std::sync::LazyLock<Vec<&str>> = std::sync::LazyLock::new(|| {
		choices(&["listeners", "#", "type"])
			.iter()
			.copied()
			.filter(|ty| matches!(*ty, "socks5" | "http" | "mixed"))
			.collect()
	});
	&TYPES
}

pub fn proxy_protocols() -> &'static [&'static str] {
	static TYPES: std::sync::LazyLock<Vec<&str>> = std::sync::LazyLock::new(|| {
		choices(&["upstreams", "#", "type"])
			.iter()
			.copied()
			.filter(|ty| has(&["upstreams", ty], "address"))
			.collect()
	});
	&TYPES
}

pub fn choices(path: &[&str]) -> &'static [&'static str] {
	if let ["management", "agent", "profiles", _, subpath @ ..] = path {
		return choices(subpath);
	}
	match path {
		["management", "hub", "services", "#", "type"] => &["mirror", "proxy"],
		["management", "agent", "role"] => &["monitor", "diagnostics", "control", "admin"],
		["listeners", _, "type"] => &[
			"socks5",
			"http",
			"mixed",
			"https",
			"vless",
			"tunnel",
			"ssh",
			"mirror",
			"smartDns",
			"turnServer",
			"turnUdp",
			"telegramWeb",
		],
		["upstreams", _, "type"] => &["direct", "ssh", "socks5", "http", "https", "vless"],
		[.., "telegramWeb", "carrier"] => &["https", "https-lanes"],
		[.., "site", "theme"] => &[
			"aggregates",
			"timber",
			"ceramics",
			"native-plants",
			"architectural-photo",
		],
		[.., "flow"] => &["xtls-rprx-vision"],
		[.., "mirror", "sources", _, _, "auth", "mode"] => &["anonymous", "service", "passthrough"],
		[.., "telegramWeb", "tls", "mode"] => &["auto", "manual"],
		[.., "tls", "mode"] => &["manual", "auto", "off"],
		[.., "dns", "mode"] => &["auto", "doh", "system"],
		[.., "turnRelay", "provider"] => &["vk", "telemost"],
		[.., "turnRelay", "transport"] => &["udp", "tcp", "tls"],
		["listeners", "turnServer", "protocol"] => &["udp", "tcp", "socks5"],
		["updates", "transport"] => &["auto", "upstreams", "direct"],
		[.., "telegram", "transport"] => &["upstreams", "direct"],
		[.., "rules", "default"] => &["direct", "proxy"],
		_ => &[],
	}
}

#[derive(Copy, Clone, PartialEq, Eq)]
pub(crate) enum Kind {
	Object,
	NamedSources,
	List,
	Boolean,
	Integer,
	String,
}

pub(crate) fn kind(path: &[&str]) -> Kind {
	if matches!(path, [.., "mirror", "sources", _]) {
		return Kind::NamedSources;
	}
	if !fields(path).is_empty() {
		return Kind::Object;
	}
	if matches!(
		path,
		["management", "hub", "clients" | "readers" | "services"]
			| ["management", "hub", "readers", "#", "services"]
	) {
		return Kind::List;
	}
	if matches!(path, ["management", "agent", "wakeSsh" | "allowControl"]) {
		return Kind::Boolean;
	}
	match path {
		[
			..,
			"listeners" | "keys" | "via" | "tunnels" | "upstreams" | "reverse" | "admins"
			| "servers" | "additional" | "exclude" | "allow" | "deny" | "profiles" | "domains"
			| "files" | "sources" | "cidrs" | "countries" | "allowedIps",
		] => Kind::List,
		[
			..,
			"udp" | "enabled" | "push" | "notifications" | "allowReverse" | "gatewayPorts"
			| "staging" | "agent",
		] => Kind::Boolean,
		[
			..,
			"port"
			| "minConnections"
			| "maxConnections"
			| "targetChannelsPerConnection"
			| "maxChannelsPerConnection"
			| "maxConcurrentHandshakes"
			| "maxQueue"
			| "maxSessions"
			| "maxPendingBootstraps"
			| "maxStreams"
			| "maxOpensPerSecond",
		] => Kind::Integer,
		_ => Kind::String,
	}
}
