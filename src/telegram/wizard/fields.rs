use noyalib::Value;

pub(super) fn fields(path: &[&str]) -> &'static str {
	match path {
		[] => {
			"socks http vless upstreams mirror smartDns telegram server tunnels dns metrics cache shutdownTimeout"
		}
		[.., "socks"] => "listen auth udp",
		[.., "http"] => "listen auth tls site",
		[.., "site"] => "theme directory",
		[.., "metrics"] => "listen auth tls",
		[.., "vless"] => "listen uuid tls flow reality",
		[.., "vless", "reality"] => "serverName target privateKey shortId",
		[.., "upstreams", "#", "reality"] => "publicKey shortId",
		[.., "mirror"] => "listen publicUrl auth tls sources",
		[.., "mirror", "auth"] => "enabled password",
		[.., "auth"] => "username password",
		[.., "tls"] => "mode domain directory staging cert key",
		[.., "mirror", "sources"] => "helm fixed",
		[.., "cache"] => "enabled directory maxSize ttl",
		[.., "telegram"] => {
			"token admins instanceName serverIp transport notifications doctorUrl rollbackTimeout"
		}
		[.., "dns"] => "mode servers additional exclude",
		[.., "smartDns"] => "domain publicIp publicIpv6 tls dot doh plain access sni rules",
		[.., "doh" | "dot"] => "enabled listen",
		[.., "plain"] => "enabled listen access",
		[.., "sni"] => "listen access",
		[.., "access"] => "allow deny",
		[.., "rules"] => "default direct proxy geoIp refreshInterval directory",
		[.., "direct" | "proxy"] => "profiles domains files sources cidrs countries",
		[.., "geoIp"] => "file url refreshInterval",
		[.., "server"] => {
			"listen username hostKey hostKeyContent authorizedKeys authorizedKeysContent allowReverse gatewayPorts"
		}
		[.., "tunnels" | "reverse", "#"] => "listen target",
		[.., "upstreams", "#"] => {
			"type address auth uuid serverName caFile flow reality host port username privateKey privateKeyContent knownHosts knownHostsContent serverHostKey pool reverse"
		}
		[.., "pool"] => {
			"minConnections maxConnections targetChannelsPerConnection maxChannelsPerConnection maxConcurrentHandshakes maxQueue idleTimeout timeout"
		}
		_ => "",
	}
}

pub(super) fn choices(path: &[&str]) -> &'static str {
	match path {
		[.., "upstreams", "#", "type"] => "direct ssh socks5 http https vless",
		[.., "site", "theme"] => "aggregates timber ceramics native-plants architectural-photo",
		[.., "flow"] => "xtls-rprx-vision",
		[.., "tls", "mode"] => "manual auto off",
		[.., "dns", "mode"] => "auto doh system",
		[.., "telegram", "transport"] => "upstreams direct",
		[.., "rules", "default"] => "direct proxy",
		_ => "",
	}
}

pub(super) fn empty(path: &[&str]) -> Value {
	if !fields(path).is_empty() {
		return Value::Mapping(Default::default());
	}
	match path {
		[.., "helm" | "fixed"] => Value::Mapping(Default::default()),
		[
			..,
			"tunnels" | "upstreams" | "reverse" | "admins" | "servers" | "additional" | "exclude"
			| "allow" | "deny" | "profiles" | "domains" | "files" | "sources" | "cidrs"
			| "countries",
		] => Value::Sequence(Vec::new()),
		_ => Value::Null,
	}
}

pub(super) fn boolean(path: &[&str]) -> bool {
	matches!(
		path,
		[
			..,
			"udp" | "enabled" | "notifications" | "allowReverse" | "gatewayPorts" | "staging"
		]
	)
}

pub(super) fn number(path: &[&str]) -> bool {
	matches!(
		path,
		[
			..,
			"port"
				| "minConnections"
				| "maxConnections"
				| "targetChannelsPerConnection"
				| "maxChannelsPerConnection"
				| "maxConcurrentHandshakes"
				| "maxQueue"
		]
	)
}
