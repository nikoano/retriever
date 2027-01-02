use crate::config::fields::{Kind, SOURCE_ADDRESS, SSH_KEYS, kind};
use crate::language::t;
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
		"agent" if SSH_KEYS.iter().any(|key| has(key)) => Some(t(
			"Для agent: true сначала удалите privateKey, privateKeyContent и privateKeyPassphrase.",
			"To set agent: true, first remove privateKey, privateKeyContent and privateKeyPassphrase.",
			"要设置 agent: true，请先删除 privateKey、privateKeyContent 和 privateKeyPassphrase。",
		)),
		"privateKey" | "privateKeyContent" | "privateKeyPassphrase"
			if node.get("agent").and_then(Value::as_bool) == Some(true) =>
		{
			Some(t(
				"Для работы с закрытым ключом сначала отключите agent.",
				"Disable agent before using a private key.",
				"请先禁用 agent，再使用私钥。",
			))
		}
		"privateKey" if has("privateKeyContent") => Some(t(
			"Сначала удалите privateKeyContent.",
			"Remove privateKeyContent first.",
			"请先删除 privateKeyContent。",
		)),
		"privateKeyContent" if has("privateKey") => Some(t(
			"Сначала удалите privateKey.",
			"Remove privateKey first.",
			"请先删除 privateKey。",
		)),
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
