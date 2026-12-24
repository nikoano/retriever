use crate::config::fields::{Kind, SOURCE_ADDRESS, SSH_KEYS, kind};
use noyalib::Value;

pub(super) fn profile_path<'a>(path: &'a [&'a str]) -> &'a [&'a str] {
	match path {
		["management", "agent", "profiles", _, nested @ ..] => nested,
		_ => path,
	}
}

pub(super) fn ssh_conflict(node: &Value, key: &str) -> Option<&'static str> {
	let has = |field: &str| node.get(field).is_some();
	match key {
		"agent" if SSH_KEYS.iter().any(|key| has(key)) => Some(
			"Для agent: true сначала удалите privateKey, privateKeyContent и privateKeyPassphrase.",
		),
		"privateKey" | "privateKeyContent" | "privateKeyPassphrase"
			if node.get("agent").and_then(Value::as_bool) == Some(true) =>
		{
			Some("Для работы с закрытым ключом сначала отключите agent.")
		}
		"privateKey" if has("privateKeyContent") => Some("Сначала удалите privateKeyContent."),
		"privateKeyContent" if has("privateKey") => Some("Сначала удалите privateKey."),
		_ => None,
	}
}

pub(super) fn available(path: &[&str], node: &Value, key: &str) -> bool {
	match profile_path(path) {
		[.., "turnRelay"] => match key {
			"provider" | "meetingLink" => ["address", "ip", "transport", "caFile", "auth"]
				.iter()
				.all(|other| node.get(*other).is_none()),
			"address" | "ip" | "transport" | "caFile" | "auth" => {
				node.get("provider").is_none() && node.get("meetingLink").is_none()
			}
			_ => true,
		},
		["upstreams", _] if matches!(key, "httpsRelay" | "turnRelay") => {
			["turnRelay", "httpsRelay", "flow", "reality"]
				.iter()
				.all(|other| node.get(*other).is_none())
		}
		["upstreams", "ssh"] => ssh_conflict(node, key).is_none(),
		["upstreams", "vless"] => match key {
			"flow" | "reality" => {
				node.get("httpsRelay").is_none() && node.get("turnRelay").is_none()
			}
			_ => true,
		},
		[.., "mirror", "sources", _, _] if SOURCE_ADDRESS.contains(&key) => {
			!SOURCE_ADDRESS.iter().any(|k| node.get(*k).is_some())
		}
		_ => true,
	}
}

pub(super) fn empty(path: &[&str]) -> Value {
	match profile_path(path) {
		["upstreams", "ssh", "agent"] => Value::Bool(false),
		["management", "agent", "profiles"] => Value::Mapping(Default::default()),
		[.., "mirror", "sources", "helm" | "fixed", _] => Value::Null,
		_ => match kind(path) {
			Kind::Object | Kind::NamedSources => Value::Mapping(Default::default()),
			Kind::List => Value::Sequence(Vec::new()),
			_ => Value::Null,
		},
	}
}
