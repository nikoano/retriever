use super::{Registry, capability, format_secret, token};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
	collections::{HashMap, HashSet},
	sync::{
		Arc, LazyLock, Mutex, Weak,
		atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
	},
	time::{SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

#[cfg(target_os = "linux")]
mod local;

#[derive(Clone, Deserialize, Hash)]
#[serde(deny_unknown_fields)]
pub(super) struct KeyConfig {
	name: String,
	#[serde(deserialize_with = "super::dd_secret")]
	secret: [u8; 16],
}

impl Drop for KeyConfig {
	fn drop(&mut self) {
		zeroize::Zeroize::zeroize(&mut self.secret);
	}
}

fn check_name(name: &str) -> Result<()> {
	ensure!(
		!name.is_empty()
			&& name.trim() == name
			&& name.chars().count() <= 48
			&& !name.chars().any(char::is_control),
		"invalid Telegram WEB access name"
	);
	Ok(())
}

pub(super) fn validate(keys: &[KeyConfig]) -> Result<()> {
	ensure!(!keys.is_empty(), "telegramWeb.keys must not be empty");
	let mut names = HashSet::new();
	let mut secrets = HashSet::new();
	for key in keys {
		check_name(&key.name)?;
		ensure!(
			names.insert(&key.name) && secrets.insert(key.secret),
			"duplicate telegramWeb key name or secret"
		);
	}
	Ok(())
}

#[derive(Clone)]
pub struct WebAccess {
	pub name: String,
	pub domain: String,
	pub(super) listen: std::net::SocketAddr,
	#[cfg(target_os = "linux")]
	pub(super) local: bool,
	pub(super) keys: Vec<KeyConfig>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WebKey {
	/// Версия записи для защиты от устаревших кнопок. Не даёт права подключения.
	pub id: String,
	pub name: String,
	pub enabled: bool,
	pub sessions: usize,
	pub ips: usize,
	pub upload: u64,
	pub download: u64,
	pub last_used: Option<u64>,
}

impl WebKey {
	pub fn summary(&self) -> String {
		let used = self
			.last_used
			.and_then(|s| time::OffsetDateTime::from_unix_timestamp(s as i64).ok())
			.map(|d| format!("{} {:02}:{:02} UTC", d.date(), d.hour(), d.minute()))
			.unwrap_or_else(|| "—".into());
		format!(
			"Сеансы {} · IP {} · ↑ {} Б · ↓ {} Б · Последний доступ {used}",
			self.sessions, self.ips, self.upload, self.download
		)
	}
}

#[derive(Default)]
pub(super) struct Traffic {
	upload: AtomicU64,
	download: AtomicU64,
	last: AtomicU64,
}

impl Traffic {
	pub(super) fn sent(&self, len: usize) {
		self.upload.fetch_add(len as u64, Relaxed);
	}
	pub(super) fn received(&self, len: usize) {
		self.download.fetch_add(len as u64, Relaxed);
	}
	pub(super) fn touch(&self) {
		self.last.store(
			SystemTime::now()
				.duration_since(UNIX_EPOCH)
				.unwrap_or_default()
				.as_secs(),
			Relaxed,
		);
	}
}

#[derive(Default)]
struct Account {
	blocked: AtomicBool,
	traffic: Arc<Traffic>,
}

pub(super) struct Credential {
	name: String,
	id: String,
	pub bridge: String,
	pub secret: Zeroizing<[u8; 16]>,
	account: Arc<Account>,
}

impl Credential {
	pub fn enabled(&self) -> bool {
		!self.account.blocked.load(Relaxed)
	}
	pub fn traffic(&self) -> &Arc<Traffic> {
		&self.account.traffic
	}
}

// При временной смене конфигурации и откате запрет остаётся в памяти
// экземпляра. Новое значение secret независимо от старого, даже при том же имени.
#[derive(Default)]
pub(crate) struct Memory {
	accounts: HashMap<[u8; 32], Arc<Account>>,
}

impl Memory {
	pub(crate) fn open(&mut self, access: &WebAccess) -> Result<Arc<Mutex<Registry>>> {
		let mut state = Registry::default();
		for seed in &access.keys {
			let hash = Sha256::new()
				.chain_update(access.listen.to_string())
				.chain_update([0])
				.chain_update(access.domain.as_bytes())
				.chain_update(seed.secret)
				.finalize();
			let account = self.accounts.entry(hash.into()).or_default().clone();
			state.keys.push(Credential {
				name: seed.name.clone(),
				id: token()?,
				bridge: capability(&access.domain, &seed.secret),
				secret: Zeroizing::new(seed.secret),
				account,
			});
		}
		Ok(Arc::new(Mutex::new(state)))
	}
}

type Active = HashMap<[u8; 32], Weak<Mutex<Registry>>>;
static ACTIVE: LazyLock<Mutex<Active>> = LazyLock::new(Default::default);

impl Registry {
	fn view(&self, index: usize) -> WebKey {
		let key = &self.keys[index];
		let mut ips = HashSet::new();
		let mut sessions = 0;
		for s in self.sessions.values().filter(|s| s.index == index) {
			sessions += 1;
			ips.insert(s.peer);
		}
		let counts = key.traffic();
		let last = counts.last.load(Relaxed);
		WebKey {
			name: key.name.clone(),
			id: key.id.clone(),
			enabled: key.enabled(),
			sessions,
			ips: ips.len(),
			upload: counts.upload.load(Relaxed),
			download: counts.download.load(Relaxed),
			last_used: (last != 0).then_some(last),
		}
	}

	fn list(&mut self) -> Vec<WebKey> {
		self.expire();
		(0..self.keys.len()).map(|i| self.view(i)).collect()
	}

	fn set_enabled(&mut self, id: &str, enabled: bool) -> Result<WebKey> {
		let index = self
			.keys
			.iter()
			.position(|k| k.id == id)
			.context("stale Telegram WEB key")?;
		let key = &mut self.keys[index];
		ensure!(key.enabled() != enabled, "Telegram WEB access unchanged");
		key.id = token()?;
		key.account.blocked.store(!enabled, Relaxed);
		if !enabled {
			self.pending.retain(|_, (_, i)| *i != index);
			self.sessions.retain(|_, s| {
				if s.index != index {
					return true;
				}
				s.session.close();
				false
			});
			self.exchanged
				.retain(|_, (_, id)| self.sessions.contains_key(id));
		}
		Ok(self.view(index))
	}
}

impl WebAccess {
	pub(super) fn fingerprint(&self) -> [u8; 32] {
		let mut digest = Sha256::new();
		for value in [self.listen.to_string().as_str(), &self.name, &self.domain] {
			digest.update(value);
			digest.update([0]);
		}
		for k in &self.keys {
			digest.update(k.name.as_bytes());
			digest.update([0]);
			digest.update(k.secret);
		}
		digest.finalize().into()
	}

	pub(super) fn register(
		fingerprint: [u8; 32],
		state: &Arc<Mutex<Registry>>,
		net: &crate::net::Network,
	) {
		let mut active = ACTIVE.lock().unwrap();
		active.retain(|_, state| state.strong_count() > 0);
		active.insert(fingerprint, Arc::downgrade(state));
		drop(active);
		#[cfg(target_os = "linux")]
		local::listen(fingerprint, state.clone(), net);
		#[cfg(not(target_os = "linux"))]
		let _ = net;
	}

	fn active(&self) -> Option<Arc<Mutex<Registry>>> {
		ACTIVE
			.lock()
			.unwrap()
			.get(&self.fingerprint())
			.and_then(Weak::upgrade)
	}

	#[cfg(target_os = "linux")]
	pub fn local(mut self) -> Self {
		self.local = true;
		self
	}

	pub fn online(&self) -> bool {
		#[cfg(target_os = "linux")]
		if self.local {
			return local::connect(self.fingerprint()).is_ok();
		}
		self.active().is_some()
	}

	pub fn list(&self) -> Result<Vec<WebKey>> {
		if let Some(state) = self.active() {
			return Ok(state.lock().unwrap().list());
		}
		#[cfg(target_os = "linux")]
		if self.local
			&& let Ok(client) = local::connect(self.fingerprint())
		{
			let rows = local::request(client, None)?;
			ensure!(
				rows.iter()
					.map(|k| &k.name)
					.eq(self.keys.iter().map(|k| &k.name)),
				"unexpected Telegram WEB key list"
			);
			return Ok(rows);
		}
		Ok(self
			.keys
			.iter()
			.enumerate()
			.map(|(i, k)| WebKey {
				name: k.name.clone(),
				id: format!("draft-{i}"),
				enabled: true,
				sessions: 0,
				ips: 0,
				upload: 0,
				download: 0,
				last_used: None,
			})
			.collect())
	}

	pub fn link(&self, id: &str) -> Result<Zeroizing<String>> {
		let key = self
			.list()?
			.into_iter()
			.find(|k| k.id == id && k.enabled)
			.context("stale or disabled Telegram WEB key")?;
		let seed = self
			.keys
			.iter()
			.find(|k| k.name == key.name)
			.context("unknown Telegram WEB key")?;
		Ok(Zeroizing::new(format!(
			"tg://webproxy?server={}&secret={}",
			self.domain,
			format_secret(&seed.secret).as_str()
		)))
	}

	pub fn set_enabled(&self, id: &str, enabled: bool) -> Result<WebKey> {
		if let Some(state) = self.active() {
			return state.lock().unwrap().set_enabled(id, enabled);
		}
		#[cfg(target_os = "linux")]
		if self.local {
			return local::request(local::connect(self.fingerprint())?, Some((id, enabled)))?
				.pop()
				.context("stale Telegram WEB key");
		}
		anyhow::bail!("Telegram WEB listener offline")
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn profile_switch_preserves_revocation_until_restart() -> Result<()> {
		let mut web = WebAccess {
			name: "tg".into(),
			domain: "test.invalid".into(),
			listen: "127.0.0.1:4443".parse()?,
			#[cfg(target_os = "linux")]
			local: false,
			keys: vec![KeyConfig {
				name: "phone".into(),
				secret: [1; 16],
			}],
		};
		let mut memory = Memory::default();
		let state = memory.open(&web)?;
		let mut state = state.lock().unwrap();
		state.keys[0].traffic().received(1024);
		let id = state.list().remove(0).id;
		state.set_enabled(&id, false)?;
		assert!(state.set_enabled(&id, true).is_err());
		web.keys[0].name = "renamed".into();
		let reopened = memory.open(&web)?.lock().unwrap().view(0);
		assert!(!reopened.enabled);
		assert_eq!(reopened.download, 1024);
		assert_ne!(reopened.id, id);
		assert!(
			Memory::default()
				.open(&web)?
				.lock()
				.unwrap()
				.view(0)
				.enabled
		);
		web.keys[0].secret = [2; 16];
		let replaced = memory.open(&web)?.lock().unwrap().view(0);
		assert!(replaced.enabled);
		assert_eq!(replaced.download, 0);
		Ok(())
	}
}
