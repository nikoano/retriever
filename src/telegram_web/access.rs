use super::{Registry, capability, format_secret, token};
use crate::tr;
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
use tokio_util::sync::CancellationToken;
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
		tr!(
			"Сеансы {} · IP {} · ↑ {} Б · ↓ {} Б · Последний доступ {used}",
			"Sessions {} · IPs {} · ↑ {} B · ↓ {} B · Last access {used}",
			"会话 {} · IP {} · ↑ {} B · ↓ {} B · 上次访问 {used}",
			self.sessions,
			self.ips,
			self.upload,
			self.download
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
	copies: Mutex<Vec<(Weak<Mutex<Registry>>, usize)>>,
}

pub(super) struct Credential {
	name: String,
	id: String,
	pub bridge: String,
	pub secret: Zeroizing<[u8; 16]>,
	account: Arc<Account>,
	traffic: Arc<Traffic>,
	pub(super) revoked: CancellationToken,
}

impl Credential {
	pub fn enabled(&self) -> bool {
		!self.account.blocked.load(Relaxed)
	}
	pub fn traffic(&self) -> &Arc<Traffic> {
		&self.traffic
	}
}

// При временной смене конфигурации и откате запрет остаётся в памяти
// экземпляра. Новое значение secret независимо от старого, даже при том же имени.
#[derive(Default)]
pub(crate) struct Memory {
	accounts: HashMap<[u8; 32], Arc<Account>>,
	traffic: HashMap<(String, [u8; 32]), Arc<Traffic>>,
}

impl Memory {
	pub(crate) fn open(&mut self, access: &WebAccess) -> Result<Arc<Mutex<Registry>>> {
		let mut state = Registry {
			#[cfg(target_os = "linux")]
			local_id: access.local_id(),
			..Registry::default()
		};
		let mut accounts = Vec::new();
		for seed in &access.keys {
			// В ссылке WEB нет локального адреса и имени входа. У двух копий
			// ссылки общий отзыв, но трафик суммируется отдельно по входам.
			let hash: [u8; 32] = Sha256::new()
				.chain_update(access.domain.as_bytes())
				.chain_update(seed.secret)
				.finalize()
				.into();
			let account = self.accounts.entry(hash).or_default().clone();
			accounts.push(account.clone());
			state.keys.push(Credential {
				name: seed.name.clone(),
				id: token()?,
				bridge: capability(&access.domain, &seed.secret),
				secret: Zeroizing::new(seed.secret),
				account,
				traffic: self
					.traffic
					.entry((access.name.clone(), hash))
					.or_default()
					.clone(),
				revoked: CancellationToken::new(),
			});
		}
		let state = Arc::new(Mutex::new(state));
		for (index, account) in accounts.into_iter().enumerate() {
			let mut copies = account.copies.lock().unwrap();
			copies.retain(|(registry, _)| registry.strong_count() != 0);
			copies.push((Arc::downgrade(&state), index));
		}
		Ok(state)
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

	fn set_enabled(origin: &Arc<Mutex<Self>>, id: &str, enabled: bool) -> Result<WebKey> {
		let account = origin
			.lock()
			.unwrap()
			.keys
			.iter()
			.find(|k| k.id == id)
			.context("stale Telegram WEB key")?
			.account
			.clone();
		// Входы могут пересекаться сразу по нескольким ссылкам. Всегда берём их
		// блокировки в одном порядке и перепроверяем id уже после захвата всех.
		let copies = account.copies.lock().unwrap();
		let mut live: Vec<_> = copies
			.iter()
			.filter_map(|(state, i)| state.upgrade().map(|s| (s, *i)))
			.collect();
		live.sort_unstable_by_key(|(s, _)| Arc::as_ptr(s));
		let at = live
			.iter()
			.position(|(s, _)| Arc::ptr_eq(s, origin))
			.context("stale Telegram WEB input")?;
		let mut states: Vec<_> = live.iter().map(|(s, _)| s.lock().unwrap()).collect();
		let index = live[at].1;
		let key = &states[at].keys[index];
		ensure!(key.id == id, "stale Telegram WEB key");
		ensure!(key.enabled() != enabled, "Telegram WEB access unchanged");
		let next_ids = (0..live.len())
			.map(|_| token())
			.collect::<Result<Vec<_>>>()?;
		account.blocked.store(!enabled, Relaxed);
		for ((state, (_, index)), next_id) in states.iter_mut().zip(&live).zip(next_ids) {
			state.toggle(*index, next_id, enabled);
		}
		Ok(states[at].view(index))
	}

	fn toggle(&mut self, index: usize, next_id: String, enabled: bool) {
		let key = &mut self.keys[index];
		key.id = next_id;
		if enabled {
			key.revoked = CancellationToken::new();
		} else {
			key.revoked.cancel();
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
	}
}

impl WebAccess {
	// Адрес доступен и после правки списка ключей. Полный отпечаток
	// проверяем до операции, чтобы черновик не подменял действующий вход.
	#[cfg(target_os = "linux")]
	fn local_id(&self) -> [u8; 32] {
		Sha256::new()
			.chain_update(self.listen.to_string())
			.chain_update([0])
			.chain_update(&self.domain)
			.finalize()
			.into()
	}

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
			return local::connect(self.local_id()).is_ok();
		}
		self.active().is_some()
	}

	pub fn list(&self) -> Result<Vec<WebKey>> {
		if let Some(state) = self.active() {
			return Ok(state.lock().unwrap().list());
		}
		#[cfg(target_os = "linux")]
		if self.local
			&& let Ok(client) = local::connect(self.local_id())
		{
			let rows = local::request(client, self.fingerprint(), None)?;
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
			return Registry::set_enabled(&state, id, enabled);
		}
		#[cfg(target_os = "linux")]
		if self.local {
			return local::request(
				local::connect(self.local_id())?,
				self.fingerprint(),
				Some((id, enabled)),
			)?
			.pop()
			.context("stale Telegram WEB key");
		}
		anyhow::bail!("Telegram WEB listener offline")
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::telegram_web::{ActiveSession, Carrier, Limits, Session};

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
		state.lock().unwrap().keys[0].traffic().received(1024);
		let id = state.lock().unwrap().list().remove(0).id;
		Registry::set_enabled(&state, &id, false)?;
		assert!(Registry::set_enabled(&state, &id, true).is_err());
		web.keys[0].name = "renamed".into();
		web.listen = "0.0.0.0:8443".parse()?;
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

	#[tokio::test]
	async fn revocation_reaches_every_copy_and_only_its_own_instance() -> Result<()> {
		let mut web = WebAccess {
			name: "first".into(),
			domain: "proxy.example.com".into(),
			listen: "127.0.0.1:443".parse()?,
			#[cfg(target_os = "linux")]
			local: false,
			keys: vec![
				KeyConfig {
					name: "phone".into(),
					secret: [1; 16],
				},
				KeyConfig {
					name: "laptop".into(),
					secret: [2; 16],
				},
			],
		};
		let mut memory = Memory::default();
		let first = memory.open(&web)?;
		let other_instance = Memory::default().open(&web)?;
		web.name = "second".into();
		web.keys[0].name = "alias".into();
		web.keys.reverse();
		web.listen = "127.0.0.1:9443".parse()?;
		let second = memory.open(&web)?;
		web.domain = "other.example.com".into();
		let other_domain = memory.open(&web)?;

		let net = crate::net::Network::new(vec![], false, false, false, &Default::default())?;
		let mut old = Vec::new();
		for (state, index) in [(&first, 0), (&second, 1)] {
			let mut registry = state.lock().unwrap();
			let now = tokio::time::Instant::now();
			registry.pending.insert("waiting".into(), (now, index));
			registry.pending.insert("other".into(), (now, 1 - index));
			let key = &registry.keys[index];
			let session = Arc::new(Session::new(
				net.clone(),
				*key.secret,
				Carrier::Https,
				Limits::default(),
				key.traffic().clone(),
			));
			old.push((key.id.clone(), key.revoked.clone(), session.clone()));
			registry
				.exchanged
				.insert("hello".into(), (now, "session".into()));
			registry.sessions.insert(
				"session".into(),
				ActiveSession {
					last: now,
					index,
					peer: "127.0.0.1".parse()?,
					session,
				},
			);
		}
		first.lock().unwrap().keys[0].traffic().received(100);
		let blocked = Registry::set_enabled(&first, &old[0].0, false)?;
		assert_eq!(blocked.download, 100);
		assert_eq!(second.lock().unwrap().view(1).download, 0);
		assert!(other_instance.lock().unwrap().view(0).enabled);
		assert!(other_domain.lock().unwrap().view(1).enabled);
		for ((state, index), (previous, revoked, session)) in
			[(&first, 0), (&second, 1)].into_iter().zip(&old)
		{
			assert!(revoked.is_cancelled() && session.closed.is_cancelled());
			assert!(Registry::set_enabled(state, previous, true).is_err());
			let registry = state.lock().unwrap();
			assert!(!registry.keys[index].enabled());
			assert!(registry.keys[1 - index].enabled());
			assert!(registry.pending.contains_key("other"));
			assert!(!registry.pending.contains_key("waiting"));
			assert!(registry.sessions.is_empty() && registry.exchanged.is_empty());
		}
		let second_id = second.lock().unwrap().view(1).id;
		Registry::set_enabled(&second, &second_id, true)?;
		assert!(first.lock().unwrap().view(0).enabled);
		assert!(Registry::set_enabled(&first, &blocked.id, false).is_err());
		assert!(old.iter().all(|(_, revoked, _)| revoked.is_cancelled()));
		assert!(!first.lock().unwrap().keys[0].revoked.is_cancelled());
		Ok(())
	}
}
