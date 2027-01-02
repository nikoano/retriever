use super::fields::{Kind, SOURCE_ADDRESS, SSH_KEYS, WRITABLE, choices, fields, kind, secret};
use serde_json::{Map, Value, json};

// Описываем исходный YAML до подстановки переменных. Файлы и доступность
// сети здесь не проверяются, за проверку рабочего конфига отвечает check.
pub fn schema() -> Value {
	let mut root = object(&[]);
	root["$schema"] = json!("https://json-schema.org/draft/2020-12/schema");
	root["title"] = json!(concat!("Retriever ", env!("CARGO_PKG_VERSION")));
	root["$defs"] = json!({
		"repository":object(&["mirror","sources","fixed","#"]),
		"publishable":object(&["mirror","sources","maven","#"]),
		"oci":object(&["mirror","sources","oci","#"]),
		"pypi":object(&["mirror","sources","pypi","#"])
	});
	root
}

fn child(path: &[&str], name: &str) -> Value {
	let mut key = path.to_vec();
	key.push(name);
	let path = key.as_slice();
	if path == ["management", "agent", "profiles"] {
		return json!({"type":"object","maxProperties":64,"propertyNames":{"pattern":"^[a-zA-Z0-9._-]{1,32}$"},"additionalProperties":{
			"allOf":[{"$ref":"#"},{"not":{"anyOf":[{"required":["management"]},{"required":["telegram"]}]}}]
		}});
	}
	let mut spec = match kind(path) {
		Kind::Object => object(path),
		Kind::NamedSources => {
			let definition = match name {
				"oci" | "pypi" => name,
				n if WRITABLE.contains(&n) => "publishable",
				_ => "repository",
			};
			let item = json!({"$ref":format!("#/$defs/{definition}")});
			let item = if matches!(name, "fixed" | "helm") {
				json!({"oneOf":[{"type":"string"},item]})
			} else {
				item
			};
			json!({"type":"object","propertyNames":{"pattern":"^[a-zA-Z0-9._-]{1,64}$"},"additionalProperties":item})
		}
		Kind::List => {
			let items = match path {
				["listeners" | "upstreams"] => {
					let branches = choices(&[name, "#", "type"])
						.iter()
						.map(|variant| object(&[name, variant]))
						.collect::<Vec<_>>();
					json!({"oneOf":branches})
				}
				[.., "admins"] => json!({"type":["integer","string"]}),
				[.., "tunnels" | "reverse" | "clients" | "keys"]
				| ["management", "hub", "services" | "readers"] => child(path, "#"),
				_ => json!({"type":"string"}),
			};
			json!({"type":"array","items":items})
		}
		Kind::Integer if name == "maxStreams" => {
			json!({"type":"integer","minimum":1,"maximum":crate::telegram_web::MAX_STREAMS})
		}
		Kind::Integer
			if matches!(
				name,
				"port" | "maxSessions" | "maxPendingBootstraps" | "maxOpensPerSecond"
			) =>
		{
			json!({"type":"integer","minimum":1,"maximum":65535})
		}
		Kind::Integer => json!({"type":"integer","minimum":0}),
		Kind::Boolean => json!({"type":"boolean"}),
		Kind::String => {
			let allowed = choices(path);
			if allowed.is_empty() {
				json!({"type":"string"})
			} else {
				json!({"type":"string","anyOf":[{"enum":allowed},{"pattern":r"^\$\{[a-zA-Z_][a-zA-Z0-9_]*\}$"}]})
			}
		}
	};
	if let [.., "telegramWeb", "keys"] = path {
		spec["minItems"] = json!(1);
	}
	if let [.., "telegramWeb", "keys", "#", "secret"] = path {
		spec["pattern"] = json!(r"^(dd[0-9a-fA-F]{32}|\$\{[a-zA-Z_][a-zA-Z0-9_]*\})$");
	}
	if path == ["upstreams", "ssh", "port"] {
		spec["default"] = json!(crate::ssh::ssh_port());
	}
	if secret(path) {
		spec["writeOnly"] = json!(true);
	}
	spec
}

fn exactly_one(keys: &[&str]) -> Value {
	Value::Array(keys.iter().map(|key| json!({"required":[key]})).collect())
}

fn object(path: &[&str]) -> Value {
	let properties = fields(path)
		.split_whitespace()
		.map(|k| (k.to_owned(), child(path, k)))
		.collect::<Map<_, _>>();
	let mut spec = json!({"type":"object","properties":properties,"additionalProperties":false});
	let mut required = Vec::new();
	if let [group @ ("listeners" | "upstreams"), variant] = path {
		spec["properties"]["type"] = json!({"const":variant});
		required.push("type");
		if *group == "listeners" {
			required.push("name");
		} else if *variant != "direct" {
			spec["allOf"] = json!([{"not":{"required":["turnRelay","httpsRelay"]}}]);
		}
	}
	match path {
		["upstreams", "ssh"] => {
			required.extend(["host", "username"]);
			let keys = SSH_KEYS
				.iter()
				.map(|k| json!({"required":[k]}))
				.collect::<Vec<_>>();
			spec["if"] = json!({"properties":{"agent":{"const":true}},"required":["agent"]});
			spec["then"] = json!({"not":{"anyOf":keys}});
			spec["else"] = json!({"oneOf":exactly_one(&["privateKey","privateKeyContent"])});
			spec["not"] = json!({"required":["serverHostKey"],"anyOf":[{"required":["knownHosts"]},{"required":["knownHostsContent"]}]});
		}
		["upstreams", "direct"] => {}
		["upstreams", "vless"] => {
			required.extend(["address", "uuid"]);
			spec["not"] = json!({"anyOf":[{"required":["httpsRelay"]},{"required":["turnRelay"]}],"allOf":[{"anyOf":[{"required":["flow"]},{"required":["reality"]}]}]});
		}
		["upstreams", _] | ["upstreams", _, "httpsRelay"] => required.push("address"),
		["upstreams", _, "httpsRelay", "auth"] | [.., "turnRelay", "auth"] => {
			required.extend(["username", "password"])
		}
		["listeners", "turnServer"] => required.extend([
			"listen",
			"target",
			"protocol",
			"privateKeyContent",
			"publicKey",
		]),
		["listeners", "turnUdp"] => required.extend(["listen", "turnRelay"]),
		[.., "turnRelay"] => {
			required.extend(["peer", "privateKeyContent", "publicKey"]);
			spec["oneOf"] = json!([
				{"required":["address","auth"],"not":{"anyOf":[{"required":["provider"]},{"required":["meetingLink"]}]}},
				{"required":["provider","meetingLink"],"not":{"anyOf":[{"required":["address"]},{"required":["ip"]},{"required":["transport"]},{"required":["auth"]},{"required":["caFile"]}]}}
			]);
			spec["if"] = json!({"required":["caFile"]});
			spec["then"] =
				json!({"required":["transport"],"properties":{"transport":{"const":"tls"}}});
		}
		["server"] | ["listeners", "ssh"] => {
			required.extend(["listen", "username"]);
			spec["allOf"] = json!([
				{"oneOf":exactly_one(&["hostKey","hostKeyContent"])},
				{"oneOf":exactly_one(&["authorizedKeys","authorizedKeysContent"])}
			]);
		}
		[.., "mirror"] => required.extend(["listen", "publicUrl"]),
		[.., "mirror", "sources", fmt, "#"] => {
			required.push("url");
			spec["oneOf"] = exactly_one(SOURCE_ADDRESS);
			if WRITABLE.contains(fmt) {
				spec["if"] = json!({"required":["push"],"properties":{"push":{"const":true}}});
				spec["then"] = json!({"required":["auth"],"properties":{"auth":{"properties":{"mode":{"const":"passthrough"}}}}});
			}
		}
		[.., "mirror", "sources", _, "#", "auth"] => {
			required.push("mode");
			spec["if"] = json!({"properties":{"mode":{"const":"service"}}});
			spec["then"] = json!({"oneOf":[
				{"required":["username","password"],"not":{"required":["token"]}},
				{"required":["token"],"not":{"anyOf":[{"required":["username"]},{"required":["password"]}]}}
			]});
			spec["else"] = json!({"maxProperties":1});
		}
		[.., "site"] => spec["oneOf"] = exactly_one(&["theme", "directory"]),
		[.., "tls"] => {
			required.push("mode");
			spec["if"] = json!({"properties":{"mode":{"const":"manual"}}});
			spec["then"] = json!({"required":["cert","key"]});
			if !matches!(path, [.., "http" | "https", "tls"]) {
				spec["then"]["not"] = json!({"required":["domain"]});
			}
		}
		[.., "vless"] => required.extend(["listen", "uuid"]),
		[.., "tunnels" | "reverse", "#"] | ["listeners", "tunnel"] => {
			required.extend(["listen", "target"])
		}
		[.., "telegramWeb", "keys", "#"] => required.extend(["name", "secret"]),
		["listeners", "telegramWeb"] => {
			required.extend(["listen", "domain", "tls", "keys", "site"]);
		}
		["listeners", "https"] => required.extend(["listen", "tls"]),
		["socks" | "http" | "metrics" | "dashboard"]
		| ["listeners", "socks5" | "http" | "mixed"] => required.push("listen"),
		["management"] => spec["minProperties"] = json!(1),
		["management", "hub"] => {
			required.push("listen");
			spec["anyOf"] = json!([
				{"required":["clients"],"properties":{"clients":{"minItems":1}}},
				{"required":["readers"],"properties":{"readers":{"minItems":1}}}
			]);
			for list in ["clients", "readers"] {
				spec["properties"][list]["maxItems"] = json!(crate::management::MAX_CLIENTS);
			}
			spec["properties"]["services"]["maxItems"] = json!(crate::catalog::MAX_SERVICES);
		}
		["management", "hub", "services", "#"] => required.extend(["name", "type", "url"]),
		["management", "hub", "readers", "#"] => {
			required.extend(["name", "token", "services"]);
			spec["properties"]["services"]["maxItems"] = json!(crate::catalog::MAX_SERVICES);
			spec["properties"]["services"]["uniqueItems"] = json!(true);
		}
		["management", "hub", "clients", "#"] => required.extend(["name", "token"]),
		["management", "agent"] => {
			required.extend(["url", "token"]);
			spec["if"] = json!({"required":["role"],"properties":{"role":{"enum":["diagnostics","control","admin"]}}});
			spec["then"] = json!({"properties":{"allowControl":{"const":true}}});
			spec["else"] = json!({"properties":{"allowControl":{"const":false}}});
			spec["dependentSchemas"] =
				json!({"profiles":{"required":["role"],"properties":{"role":{"const":"admin"}}}});
		}
		["updates", "auth"] => required.extend(["username", "password"]),
		["updates"] => {
			spec["dependentRequired"] = json!({"auth":["mirror"]});
			spec["properties"]["via"]["minItems"] = json!(1);
			spec["properties"]["via"]["uniqueItems"] = json!(true);
			spec["not"] = json!({"required":["transport","via"],"properties":{"transport":{"const":"direct"}}});
		}
		["telegram"] => required.extend(["token", "admins"]),
		["cache"] => {
			spec["if"] = json!({"required":["enabled"],"properties":{"enabled":{"const":true}}});
			spec["then"] = json!({"anyOf":[{"required":["ttl"]},{"required":["maxSize"]}]});
		}
		_ => {}
	}
	if !required.is_empty() {
		spec["required"] = json!(required);
	}
	spec
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn schema_uses_the_same_fields_as_the_wizards() {
		let doc = schema();
		let web = doc["properties"]["listeners"]["items"]["oneOf"]
			.as_array()
			.unwrap()
			.iter()
			.find(|i| i["properties"]["type"]["const"] == "telegramWeb")
			.unwrap();
		assert!(web["properties"].get("secret").is_none());
		assert_eq!(
			web["properties"]["keys"]["items"]["properties"]["secret"]["writeOnly"],
			true
		);
		assert_eq!(web["properties"]["keys"]["minItems"], 1);
		assert_eq!(
			web["properties"]["tls"]["properties"]["mode"]["anyOf"][0]["enum"],
			json!(["auto", "manual"])
		);
		let entries = doc["properties"]["upstreams"]["items"]["oneOf"]
			.as_array()
			.unwrap();
		assert_eq!(entries.len(), choices(&["upstreams", "#", "type"]).len());
		let ssh = entries
			.iter()
			.find(|e| e["properties"]["type"]["const"] == "ssh")
			.unwrap();
		assert_eq!(ssh["properties"]["agent"]["type"], "boolean");
		assert_eq!(ssh["properties"]["port"]["type"], "integer");
		assert_eq!(ssh["properties"]["port"]["default"], 2222);
		assert_eq!(ssh["properties"]["privateKeyPassphrase"]["writeOnly"], true);
		for entry in entries {
			let p = &entry["properties"];
			if p["type"]["const"] == "direct" {
				assert!(p.get("httpsRelay").is_none());
				assert!(p.get("turnRelay").is_none());
				continue;
			}
			let turn = &p["turnRelay"]["properties"];
			assert!(turn.get("credentials").is_none());
			assert_eq!(turn["meetingLink"]["writeOnly"], true);
			assert_eq!(turn["privateKeyContent"]["writeOnly"], true);
			let relay = &p["httpsRelay"];
			assert_eq!(relay["required"], json!(["address"]));
			assert_eq!(relay["additionalProperties"], false);
			assert_eq!(relay["properties"]["ip"]["type"], "string");
			let auth = &relay["properties"]["auth"];
			assert_eq!(auth["required"], json!(["username", "password"]));
			assert_eq!(auth["properties"]["password"]["writeOnly"], true);
		}
		assert_eq!(
			doc["$defs"]["oci"]["properties"]["auth"]["properties"]["token"]["writeOnly"],
			true
		);
		assert_eq!(
			doc["properties"]["mirror"]["properties"]["sources"]["properties"]["oci"]["additionalProperties"]
				["$ref"],
			"#/$defs/oci"
		);
	}
}
