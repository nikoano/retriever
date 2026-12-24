// Управление не получает доступ к пользовательскому потоку данных.
// Запросы начинают Agent и читатели каталога. Hub не открывает обратные подключения.
mod agent;
pub mod catalog;
mod control;
mod diagnostics;
mod remote;
pub(crate) use agent::Agent;
pub(crate) use control::*;
pub(crate) use diagnostics::valid_domain;
pub(crate) use remote::{Overlay, supervise};
pub(crate) const CONTROL_PATH: &str = "/v1/control";
mod hub;
#[cfg(test)]
mod tests;

use crate::{
	config::{self, Prepared, Tls},
	dashboard::{Certificate, Sample},
	metrics::Snapshot,
	net,
};
pub(crate) use agent::Reporter;
use anyhow::{Context, Result, ensure};
pub use hub::Hub;
pub(crate) use hub::Instance;
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, net::SocketAddr, path::PathBuf, time::Duration};
use tokio_rustls::TlsConnector;
use url::Url;

pub(crate) const MAX_CLIENTS: usize = 256;
const MAX_BODY: usize = 128 * 1024;
const MAX_ENTRIES: usize = 256;
const MAX_PERIOD: u64 = 86400;
const REPORT_PATH: &str = "/v1/report";

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
	pub hub: Option<HubConfig>,
	pub agent: Option<AgentConfig>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HubConfig {
	pub listen: SocketAddr,
	#[serde(default)]
	pub tls: Tls,
	#[serde(default)]
	clients: Vec<Client>,
	#[serde(default)]
	services: Vec<catalog::Service>,
	#[serde(default)]
	readers: Vec<catalog::Reader>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Client {
	name: String,
	token: String,
}

fn minute() -> Duration {
	Duration::from_secs(60)
}
fn ten_minutes() -> Duration {
	Duration::from_secs(600)
}
fn poll_interval() -> Duration {
	Duration::from_secs(15)
}
fn rollback_timeout() -> Duration {
	Duration::from_secs(300)
}

fn yes() -> bool {
	true
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AgentConfig {
	url: String,
	token: String,
	via: Option<Vec<String>>,
	ca_file: Option<PathBuf>,
	#[serde(default = "minute", with = "awhile::serde")]
	interval: Duration,
	#[serde(default = "ten_minutes", with = "awhile::serde")]
	idle_interval: Duration,
	#[serde(default = "yes")]
	wake_ssh: bool,
	#[serde(default)]
	allow_control: Option<bool>,
	#[serde(default)]
	pub(crate) role: Role,
	#[serde(default = "poll_interval", with = "awhile::serde")]
	poll_interval: Duration,
	#[serde(default)]
	profiles: std::collections::BTreeMap<String, noyalib::Value>,
	#[serde(default = "rollback_timeout", with = "awhile::serde")]
	rollback_timeout: Duration,
	#[serde(skip)]
	connector: Prepared<TlsConnector>,
	#[serde(skip)]
	protected: Prepared<HashSet<String>>,
}

fn valid_token(token: &str) -> bool {
	(16..=256).contains(&token.len())
		&& token
			.bytes()
			.all(|b| b.is_ascii_alphanumeric() || b"-._~+/=".contains(&b))
}

fn identifier(name: &str, limit: usize) -> bool {
	(1..=limit).contains(&name.len())
		&& name
			.bytes()
			.all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

impl AgentConfig {
	pub(crate) fn endpoint(&self) -> Result<Url> {
		Ok(Url::parse(&self.url)?)
	}

	// Если управление само не открывает SSH, сохраняем вход, способный разбудить пул.
	fn protected_listeners(&self, cfg: &config::Config) -> Result<HashSet<String>> {
		let via = config::resolve(&cfg.names, self.via.as_deref())?;
		ensure!(
			!via.is_empty(),
			"management.agent needs an upstream, use type: direct for direct access"
		);
		let mut protected = HashSet::new();
		if self.role >= Role::Control && !self.wake_ssh {
			for index in via {
				let config::Upstream::Ssh(ssh) = &cfg.upstreams[index] else {
					continue;
				};
				if ssh.pool.min_connections > 0 || !ssh.reverse.is_empty() {
					continue;
				}
				let mut routes = cfg.routes().filter(|r| r.via.contains(&index));
				let first = routes.next().ok_or_else(|| {
					anyhow::anyhow!(
						"passive SSH control requires a listener using that SSH upstream"
					)
				})?;
				if routes.next().is_none() {
					protected.insert(first.name.clone());
				}
			}
		}
		Ok(protected)
	}
}

impl Config {
	pub(crate) fn check_profiles(&self) -> Result<()> {
		if let Some(agent) = &self.agent {
			for (name, profile) in &agent.profiles {
				let mut cfg = config::parse(profile)?;
				crate::prepare(&mut cfg)
					.with_context(|| format!("management.agent.profiles.{name}"))?;
			}
		}
		Ok(())
	}

	pub(crate) fn controlled(&self) -> bool {
		self.agent
			.as_ref()
			.is_some_and(|agent| agent.role != Role::Monitor)
	}

	pub(crate) fn validate(&self, cfg: &config::Config) -> Result<()> {
		if let Some(hub) = &self.hub {
			ensure!(
				hub.listen.ip().is_loopback() || !matches!(hub.tls, Tls::Off),
				"management.hub requires TLS outside loopback"
			);
			ensure!(
				hub.clients.len() <= MAX_CLIENTS
					&& (!hub.clients.is_empty() || !hub.readers.is_empty()),
				"management.hub needs clients or readers, at most {MAX_CLIENTS} each"
			);
			let mut names = HashSet::new();
			let mut tokens = HashSet::new();
			for client in &hub.clients {
				ensure!(
					identifier(&client.name, 32)
						&& !matches!(client.name.as_str(), "." | "..")
						&& !client.name.eq_ignore_ascii_case("local")
						&& names.insert(client.name.to_ascii_lowercase()),
					"invalid, duplicate or reserved management client name"
				);
				ensure!(
					valid_token(&client.token) && tokens.insert(&client.token),
					"management clients need unique bearer tokens (16–256 characters)"
				);
			}
			hub.validate_readers(&mut tokens)?;
			if let Some(board) = &cfg.dashboard {
				ensure!(
					board.listen.ip().is_loopback() || board.password_required(),
					"a public dashboard with a management hub requires a password"
				);
			}
		}
		if let Some(agent) = &self.agent {
			let url = agent.endpoint()?;
			ensure!(
				url.scheme() == "https"
					&& url.host().is_some()
					&& url.port() != Some(0)
					&& url.origin().ascii_serialization()
						== agent.url.strip_suffix('/').unwrap_or(&agent.url),
				"management.agent.url must be an HTTPS origin without path or credentials"
			);
			ensure!(
				valid_token(&agent.token),
				"management.agent needs a bearer token (16–256 characters)"
			);
			ensure!(
				agent
					.allow_control
					.is_none_or(|enabled| enabled == (agent.role != Role::Monitor)),
				"allowControl must match the explicit management.agent.role"
			);
			ensure!(
				agent.poll_interval.subsec_nanos() == 0
					&& (2..=60).contains(&agent.poll_interval.as_secs()),
				"management.agent.pollInterval must be 2..60 whole seconds"
			);
			ensure!(
				agent.rollback_timeout.subsec_nanos() == 0
					&& (30..=3600).contains(&agent.rollback_timeout.as_secs())
					&& agent.rollback_timeout >= agent.poll_interval * 3,
				"management.agent.rollbackTimeout must be 30s..1h and at least three polls"
			);
			ensure!(
				agent.profiles.len() <= 64
					&& (agent.profiles.is_empty() || agent.role == Role::Admin),
				"management.agent.profiles requires admin and at most 64 local profiles"
			);
			for (name, profile) in &agent.profiles {
				ensure!(
					identifier(name, 32)
						&& profile.is_mapping()
						&& profile.get("management").is_none()
						&& profile.get("telegram").is_none(),
					"local profiles require a short name and cannot override management or telegram"
				);
				let mut alternate = config::parse(profile)?;
				if let Some(hub) = &self.hub {
					alternate.management.hub = Some(hub.clone());
					alternate
						.validate()
						.with_context(|| format!("management.agent.profiles.{name}"))?;
				}
				agent.protected_listeners(&alternate)?;
			}
			ensure!(
				agent.interval.subsec_nanos() == 0
					&& agent.idle_interval.subsec_nanos() == 0
					&& agent.interval.as_secs() >= 1
					&& agent.interval <= agent.idle_interval
					&& agent.idle_interval.as_secs() <= MAX_PERIOD,
				"management needs whole seconds, 1s <= interval <= idleInterval <= 24h"
			);
			let _ = agent.protected.set(agent.protected_listeners(cfg)?);
			let _ = agent
				.connector
				.set(net::client_tls(agent.ca_file.as_deref())?);
		}
		Ok(())
	}
}

// Формат сообщений намеренно не содержит документа конфигурации, URL, логов и ключей.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Report {
	pub version: String,
	pub os: String,
	pub arch: String,
	pub uptime_secs: u64,
	pub temporary: bool,
	#[serde(default)]
	pub partial: bool,
	pub current: Sample,
	pub metrics: Snapshot,
	pub certificates: Vec<Certificate>,
	pub(crate) boot_id: String,
	pub(crate) sequence: u64,
	pub(crate) interval_secs: u64,
	pub(crate) idle: bool,
	pub(crate) passive: bool,
	pub(crate) stopped: bool,
}

impl Report {
	// Сначала ограничиваем количество строк, затем объём всего документа.
	// При большой нагрузке сводка важнее списка отдельных SSH-сессий.
	fn encode(mut self) -> Result<Vec<u8>> {
		fn trim<T>(items: &mut Vec<T>) -> bool {
			let large = items.len() > MAX_ENTRIES;
			items.truncate(MAX_ENTRIES);
			large
		}
		self.partial |= trim(&mut self.metrics.listeners);
		self.partial |= trim(&mut self.metrics.upstreams);
		self.partial |= trim(&mut self.certificates);
		for entry in &mut self.metrics.listeners {
			self.partial |= trim(&mut entry.via);
		}
		for exit in &mut self.metrics.upstreams {
			if let Some(ssh) = &mut exit.ssh {
				self.partial |= trim(&mut ssh.sessions);
			}
		}
		ensure!(self.valid(), "invalid report fields");
		let mut data = serde_json::to_vec(&self)?;
		if data.len() > MAX_BODY {
			self.partial = true;
			for exit in &mut self.metrics.upstreams {
				if let Some(ssh) = &mut exit.ssh {
					ssh.sessions.clear();
				}
			}
			for entry in &mut self.metrics.listeners {
				entry.via.clear();
			}
			data = serde_json::to_vec(&self)?;
		}
		if data.len() > MAX_BODY {
			self.metrics.listeners.clear();
			self.metrics.upstreams.clear();
			self.certificates.clear();
			data = serde_json::to_vec(&self)?;
		}
		ensure!(data.len() <= MAX_BODY, "report too large");
		Ok(data)
	}

	fn valid(&self) -> bool {
		let m = &self.metrics;
		identifier(&self.version, 32)
			&& identifier(&self.os, 32)
			&& identifier(&self.arch, 32)
			&& uuid::Uuid::try_parse(&self.boot_id).is_ok()
			&& self.sequence != 0
			&& (1..=MAX_PERIOD).contains(&self.interval_secs)
			&& self
				.current
				.cpu_percent
				.is_none_or(|n| n.is_finite() && (0.0..=1_000_000.).contains(&n))
			&& m.listeners.len() <= MAX_ENTRIES
			&& m.upstreams.len() <= MAX_ENTRIES
			&& m.listeners.iter().all(|l| {
				valid_listener(&l.name)
					&& label(&l.kind, 64)
					&& l.listen.parse::<SocketAddr>().is_ok()
					&& l.via.len() <= MAX_ENTRIES
					&& l.via.iter().all(|name| identifier(name, 64))
			})
			&& m.upstreams.iter().all(|e| {
				identifier(&e.name, 64)
					&& label(&e.kind, 64)
					&& matches!(e.status.as_str(), "idle" | "ok" | "error" | "backoff")
					&& e.ssh
						.as_ref()
						.is_none_or(|s| s.sessions.len() <= MAX_ENTRIES)
			})
			&& self.certificates.len() <= MAX_ENTRIES
			&& self.certificates.iter().all(|c| {
				valid_listener(&c.listener)
					&& c.expires.as_ref().is_none_or(|date| {
						date.len() == 10 && date.bytes().all(|c| c.is_ascii_digit() || c == b'-')
					})
			})
	}
}
fn valid_listener(s: &str) -> bool {
	s.len() <= 100 && s.split(':').all(|name| identifier(name, 64))
}
fn label(s: &str, limit: usize) -> bool {
	(1..=limit).contains(&s.len())
		&& s.bytes()
			.all(|b| b.is_ascii_alphanumeric() || b"+/._- ()".contains(&b))
}

#[cfg(test)]
impl Default for Report {
	fn default() -> Self {
		Self {
			version: env!("CARGO_PKG_VERSION").into(),
			os: "linux".into(),
			arch: "x86_64".into(),
			uptime_secs: 1,
			temporary: false,
			partial: false,
			current: Default::default(),
			metrics: Default::default(),
			certificates: vec![],
			boot_id: uuid::Uuid::new_v4().to_string(),
			sequence: 1,
			interval_secs: 60,
			idle: false,
			passive: false,
			stopped: false,
		}
	}
}
