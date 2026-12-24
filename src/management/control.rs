use super::{MAX_ENTRIES, identifier, valid_domain};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Role {
	#[default]
	Monitor,
	Diagnostics,
	Control,
	Admin,
}

impl Role {
	pub fn as_str(self) -> &'static str {
		match self {
			Self::Monitor => "monitor",
			Self::Diagnostics => "diagnostics",
			Self::Control => "control",
			Self::Admin => "admin",
		}
	}
	pub fn allows(self, operation: &Operation) -> bool {
		self >= match operation {
			Operation::Doctor | Operation::Route { .. } => Self::Diagnostics,
			Operation::Reconnect { .. } | Operation::Listener { .. } => Self::Control,
			Operation::Apply { .. }
			| Operation::Keep { .. }
			| Operation::Undo { .. }
			| Operation::Restore => Self::Admin,
		}
	}
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Operation {
	Doctor,
	Route { domain: String },
	Reconnect { upstream: String },
	Listener { name: String, enabled: bool },
	Apply { profile: String },
	Keep { trial: u64 },
	Undo { trial: u64 },
	Restore,
}

impl Operation {
	fn valid(&self) -> bool {
		match self {
			Self::Route { domain } => domain.len() <= 1024 && valid_domain(domain),
			Self::Listener { name, .. } | Self::Reconnect { upstream: name } => {
				identifier(name, 64)
			}
			Self::Apply { profile } => identifier(profile, 32),
			Self::Keep { trial } | Self::Undo { trial } => *trial > 0,
			_ => true,
		}
	}
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Switch {
	pub name: String,
	pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RemoteTrial {
	pub id: u64,
	pub remaining_secs: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Capabilities {
	pub role: Role,
	pub revision: u64,
	pub listeners: Vec<Switch>,
	pub ssh: Vec<String>,
	pub profiles: Vec<String>,
	pub trial: Option<RemoteTrial>,
	pub temporary: bool,
}

impl Capabilities {
	pub fn allows(&self, op: &Operation) -> bool {
		if !self.role.allows(op) || !op.valid() {
			return false;
		}
		match op {
			Operation::Doctor | Operation::Route { .. } => true,
			Operation::Keep { trial } | Operation::Undo { trial } => self
				.trial
				.as_ref()
				.is_some_and(|t| t.id == *trial && t.remaining_secs > 0),
			_ if self.trial.is_some() => false,
			Operation::Reconnect { upstream } => self.ssh.contains(upstream),
			Operation::Listener { name, enabled } => self
				.listeners
				.iter()
				.any(|l| l.name == *name && l.enabled != *enabled),
			Operation::Apply { profile } => self.profiles.contains(profile),
			Operation::Restore => self.temporary,
		}
	}

	pub fn valid(&self) -> bool {
		fn names<'a>(list: impl Iterator<Item = &'a String>, limit: usize) -> bool {
			let mut used = HashSet::new();
			for name in list {
				if !identifier(name, limit) || !used.insert(name) || used.len() > MAX_ENTRIES {
					return false;
				}
			}
			true
		}
		self.revision > 0
			&& self.role != Role::Monitor
			&& names(self.listeners.iter().map(|l| &l.name), 64)
			&& names(self.ssh.iter(), 64)
			&& names(self.profiles.iter(), 32)
			&& self
				.trial
				.as_ref()
				.is_none_or(|t| t.id > 0 && t.remaining_secs <= 86400)
	}
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Job {
	pub id: String,
	pub boot_id: String,
	pub revision: u64,
	pub operation: Operation,
}
fn uuid(id: &str) -> bool {
	id.len() == 36 && uuid::Uuid::try_parse_ascii(id.as_bytes()).is_ok()
}
impl Job {
	pub fn valid(&self) -> bool {
		uuid(&self.id) && uuid(&self.boot_id) && self.revision > 0 && self.operation.valid()
	}
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Receipt {
	pub id: String,
	pub boot_id: String,
	pub ok: bool,
	pub message: String,
}
impl Receipt {
	pub fn valid(&self) -> bool {
		uuid(&self.id)
			&& uuid(&self.boot_id)
			&& (1..=1500).contains(&self.message.len())
			&& !self.message.chars().any(|c| c.is_control() && c != '\n')
	}
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct ControlPoll {
	pub boot_id: String,
	pub capabilities: Capabilities,
	pub receipt: Option<Receipt>,
}
impl ControlPoll {
	pub fn valid(&self) -> bool {
		uuid(&self.boot_id)
			&& self.capabilities.valid()
			&& self.receipt.as_ref().is_none_or(Receipt::valid)
	}
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
	Queued,
	Sent,
	Succeeded,
	Failed,
	Expired,
}

#[derive(Clone, Debug)]
pub(crate) struct JobStatus {
	pub id: String,
	pub operation: Operation,
	pub phase: Phase,
	pub message: Option<String>,
}
#[derive(Clone, Debug)]
pub(crate) struct RemoteState {
	pub boot_id: String,
	pub capabilities: Capabilities,
	pub latest: Option<JobStatus>,
}
