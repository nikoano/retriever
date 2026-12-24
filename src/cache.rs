use crate::proxy::Reply;
use anyhow::{Context, Result, ensure};
use axum::body::Body;
use base16ct::lower::encode_string;
use futures_util::StreamExt;
use hyper::{Response, header};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
	collections::{BTreeSet, HashMap},
	fs::{self, File},
	io::{ErrorKind, Write},
	path::PathBuf,
	sync::{Arc, Mutex, Weak},
	time::{Duration, SystemTime},
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

#[derive(Deserialize, Default, Hash)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Config {
	pub enabled: bool,
	directory: Option<PathBuf>,
	max_size: Option<String>,
	#[serde(with = "awhile::serde")]
	ttl: Option<Duration>,
}
fn size(s: &str) -> Result<u64> {
	let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
	let multiplier = match s[end..].trim().to_ascii_lowercase().as_str() {
		"b" | "" => 1,
		"kb" => 1000,
		"mb" => 1_000_000,
		"gb" => 1_000_000_000,
		"kib" => 1024,
		"mib" => 1024 * 1024,
		"gib" => 1024 * 1024 * 1024,
		_ => anyhow::bail!("invalid cache size suffix"),
	};
	s[..end]
		.parse::<u64>()?
		.checked_mul(multiplier)
		.context("cache size overflow")
}
impl Config {
	pub fn validate(&self) -> Result<()> {
		if self.enabled {
			ensure!(
				self.ttl.is_some() || self.max_size.is_some(),
				"cache requires ttl or maxSize"
			);
			ensure!(
				self.ttl != Some(Duration::ZERO)
					&& self.max_size.as_deref().map(size).transpose()? != Some(0),
				"cache limits must be positive"
			);
		}
		Ok(())
	}
}
struct Entry {
	bytes: u64,
	created: SystemTime,
	used: SystemTime,
}
#[derive(Default)]
struct Index {
	requests: HashMap<String, Weak<tokio::sync::Mutex<()>>>,
	files: HashMap<Arc<str>, Entry>,
	lru: BTreeSet<(SystemTime, Arc<str>)>,
	by_creation: BTreeSet<(SystemTime, Arc<str>)>,
	pending: HashMap<String, u64>,
	used: u64,
}
impl Index {
	fn track(&mut self, key: Arc<str>, entry: Entry, ttl: bool) {
		self.lru.insert((entry.used, key.clone()));
		if ttl {
			self.by_creation.insert((entry.created, key.clone()));
		}
		self.files.insert(key, entry);
	}

	fn forget(&mut self, name: &str) {
		if let Some((key, e)) = self.files.remove_entry(name) {
			self.used -= e.bytes;
			self.lru.remove(&(e.used, key.clone()));
			self.by_creation.remove(&(e.created, key));
		}
	}

	fn touch(&mut self, name: &str) -> Option<(Arc<str>, SystemTime)> {
		let (key, entry) = self.files.get_key_value(name)?;
		let key = key.clone();
		let now = SystemTime::now();
		self.lru.remove(&(entry.used, key.clone()));
		self.lru.insert((now, key.clone()));
		let created = entry.created;
		self.files.get_mut(name)?.used = now;
		Some((key, created))
	}
}
pub struct Cache {
	root: PathBuf,
	limit: u64,
	ttl: Option<Duration>,
	index: Mutex<Index>,
	_lock: File,
}
pub fn key(url: &str, accept: &str) -> String {
	encode_string(&Sha256::digest(format!("{url}\n{accept}")))
}
// Для неизменяемых объектов локальный TTL только сокращает срок, разрешённый источником.
fn age(headers: &header::HeaderMap, created: SystemTime) -> Option<u64> {
	let date = |key| httpdate::parse_http_date(headers.get(key)?.to_str().ok()?).ok();
	let elapsed = created.elapsed().unwrap_or_default().as_secs();
	let age = headers
		.get(header::AGE)
		.map_or(Some(0u64), |h| h.to_str().ok()?.parse().ok())?
		.saturating_add(elapsed)
		.max(
			date(header::DATE)
				.and_then(|d| d.elapsed().ok())
				.unwrap_or_default()
				.as_secs(),
		);
	for field in headers.get_all(header::CACHE_CONTROL) {
		for directive in field.to_str().ok()?.split(',') {
			if let Some((name, value)) = directive.trim().split_once('=')
				&& matches!(
					name.trim().to_ascii_lowercase().as_str(),
					"s-maxage" | "max-age"
				)
				&& age >= value.trim().trim_matches('"').parse::<u64>().ok()?
			{
				return None;
			}
		}
	}
	if headers.contains_key(header::EXPIRES) && date(header::EXPIRES)? <= SystemTime::now() {
		return None;
	}
	Some(age)
}

impl Cache {
	// Для произвольного файла с фиксированного источника нельзя считать URL неизменяемым.
	pub fn fixed_lifetime(&self, headers: &header::HeaderMap) -> bool {
		self.ttl.is_some()
			|| headers.contains_key(header::EXPIRES)
			|| headers
				.get_all(header::CACHE_CONTROL)
				.iter()
				.filter_map(|v| v.to_str().ok())
				.flat_map(|v| v.split(','))
				.filter_map(|d| d.split_once('='))
				.any(|(name, _)| {
					matches!(
						name.trim().to_ascii_lowercase().as_str(),
						"s-maxage" | "max-age"
					)
				})
	}
	// Начатые записи продолжаются, удаляем только уже опубликованные файлы этого кеша.
	pub async fn clear(self: &Arc<Self>) -> Result<usize> {
		let cache = self.clone();
		tokio::task::spawn_blocking(move || {
			let mut index = cache.index.lock().unwrap();
			let keys: Vec<_> = index.files.keys().cloned().collect();
			for key in &keys {
				cache.remove(&mut index, key)?;
			}
			Ok(keys.len())
		})
		.await?
	}

	pub fn stats(&self) -> (usize, u64, usize) {
		let index = self.index.lock().unwrap();
		(index.files.len(), index.used, index.pending.len())
	}

	pub fn open(cfg: Config) -> Result<Arc<Self>> {
		cfg.validate()?;
		let root = cfg
			.directory
			.unwrap_or_else(|| PathBuf::from("cache"))
			.join("retriever-v1");
		fs::create_dir_all(&root)?;
		let lock = File::options()
			.create(true)
			.append(true)
			.open(root.join(".lock"))?;
		fs2::FileExt::try_lock_exclusive(&lock).context("cache directory in use")?;
		let cache = Arc::new(Self {
			root,
			limit: cfg
				.max_size
				.as_deref()
				.map(size)
				.transpose()?
				.unwrap_or(u64::MAX),
			ttl: cfg.ttl,
			index: Mutex::default(),
			_lock: lock,
		});
		let mut index = cache.index.lock().unwrap();
		for entry in fs::read_dir(&cache.root)? {
			let file = entry?;
			if !file.file_type()?.is_file() {
				continue;
			}
			let k = file.file_name().to_string_lossy().to_string();
			if k.starts_with(".part-") {
				fs::remove_file(file.path())?;
				continue;
			}
			if k.len() != 64 || !k.bytes().all(|c| c.is_ascii_hexdigit()) {
				continue;
			}
			let meta = file.metadata()?;
			index.used += meta.len();
			index.track(
				k.into(),
				Entry {
					bytes: meta.len(),
					created: meta.modified()?,
					used: meta.accessed()?,
				},
				cache.ttl.is_some(),
			);
		}
		cache.clean(&mut index, 0)?;
		drop(index);
		if let Some(ttl) = cache.ttl {
			let weak = Arc::downgrade(&cache);
			tokio::spawn(async move {
				loop {
					tokio::time::sleep(ttl.clamp(Duration::from_secs(1), Duration::from_secs(60)))
						.await;
					let Some(c) = weak.upgrade() else { break };
					let result = tokio::task::spawn_blocking(move || {
						c.clean(&mut c.index.lock().unwrap(), 0)
					})
					.await;
					if !matches!(result, Ok(Ok(_))) {
						tracing::warn!("cache cleanup failed");
					}
				}
			});
		}
		Ok(cache)
	}
	fn expired(&self, e: &Entry) -> bool {
		self.ttl
			.is_some_and(|ttl| e.created.elapsed().unwrap_or_default() >= ttl)
	}
	fn remove(&self, index: &mut Index, key: &str) -> Result<()> {
		match fs::remove_file(self.root.join(key)) {
			Ok(()) => (),
			Err(err) if err.kind() == ErrorKind::NotFound => (),
			Err(err) => return Err(err.into()),
		}
		index.forget(key);
		Ok(())
	}
	fn clean(&self, i: &mut Index, add: u64) -> Result<bool> {
		if add > self.limit || i.pending.values().sum::<u64>() > self.limit - add {
			return Ok(false);
		}
		if add > 0 && i.used <= self.limit - add {
			return Ok(true);
		}
		// Время последнего чтения определяет LRU, но не продлевает TTL.
		while let Some((_, key)) = i.by_creation.first() {
			if !self.expired(&i.files[key]) {
				break;
			}
			self.remove(i, &key.clone())?;
		}
		while i.used > self.limit - add {
			let Some((_, key)) = i.lru.first() else {
				return Ok(false);
			};
			self.remove(i, &key.clone())?;
		}
		Ok(true)
	}
	pub async fn hit(self: &Arc<Self>, name: &str) -> Option<Reply> {
		let (key, created) = self.index.lock().unwrap().touch(name)?;
		let expired = self
			.ttl
			.is_some_and(|ttl| created.elapsed().unwrap_or_default() >= ttl);
		if !expired {
			match tokio::fs::File::open(self.root.join(name)).await {
				Ok(f) => {
					if let Some(reply) = Self::read(f, created).await {
						return Some(reply);
					}
				}
				Err(err) if err.kind() == ErrorKind::NotFound => (),
				Err(_) => return None,
			}
		}
		let cache = self.clone();
		let removed = tokio::task::spawn_blocking(move || {
			let mut i = cache.index.lock().unwrap();
			// За время чтения другой запрос мог уже записать свежую копию.
			if i.files
				.get_key_value(&key)
				.is_some_and(|(current, _)| Arc::ptr_eq(current, &key))
			{
				cache.remove(&mut i, &key)?;
			}
			Ok::<_, anyhow::Error>(())
		})
		.await;
		if !matches!(removed, Ok(Ok(()))) {
			tracing::warn!("could not discard invalid cache file");
		}
		None
	}
	async fn read(f: tokio::fs::File, created: SystemTime) -> Option<Reply> {
		use tokio::io::AsyncReadExt;
		let size = f.metadata().await.ok()?.len();
		let mut reader = tokio::io::BufReader::new(f);
		let mut line = String::new();
		let offset = (&mut reader)
			.take(1024 * 1024)
			.read_line(&mut line)
			.await
			.ok()?;
		if !line.ends_with('\n') {
			return None;
		}
		let pairs: Vec<(String, String)> = serde_json::from_str(&line).ok()?;
		let mut builder = Response::builder();
		for (k, v) in pairs {
			builder = builder.header(k, v);
		}
		let headers = builder.headers_mut()?;
		let length = headers
			.get(header::CONTENT_LENGTH)?
			.to_str()
			.ok()?
			.parse::<u64>()
			.ok()?;
		if length.checked_add(offset as u64)? != size {
			return None;
		}
		let current_age = age(headers, created)?;
		headers.insert(header::AGE, current_age.into());
		builder
			.body(Body::from_stream(
				tokio_util::io::ReaderStream::with_capacity(reader, 32 * 1024),
			))
			.ok()
	}
	// Второй клиент ждёт завершения записи, но медленный первый не блокирует его навсегда.
	pub async fn reserve(&self, key: &str) -> Option<tokio::sync::OwnedMutexGuard<()>> {
		let gate = {
			let mut i = self.index.lock().unwrap();
			if i.requests.len() >= 1024 {
				i.requests.retain(|_, g| g.strong_count() > 0);
			}
			let weak = i.requests.entry(key.to_owned()).or_default();
			weak.upgrade().unwrap_or_else(|| {
				let gate = Arc::new(tokio::sync::Mutex::new(()));
				*weak = Arc::downgrade(&gate);
				gate
			})
		};
		tokio::time::timeout(Duration::from_secs(30), gate.lock_owned())
			.await
			.ok()
	}
	pub fn wrap(
		self: &Arc<Self>,
		key: String,
		res: Reply,
		expected: Option<String>,
		guard: Option<tokio::sync::OwnedMutexGuard<()>>,
	) -> Reply {
		let Some((mut writer, mut pending, len)) = self.begin(key, &res) else {
			return res;
		};
		let (parts, body) = res.into_parts();
		let mut source = body.into_data_stream();
		let output = async_stream::stream! {
			let _guard = guard;
			let mut hash = Sha256::new();
			let mut total = 0;
			let mut good = true;
			while let Some(chunk) = source.next().await {
				let Ok(data) = chunk else { yield chunk; return };
				total += data.len() as u64;
				if good {
					if expected.is_some() {
						hash.update(&data);
					}
					good = total <= len && writer.write_all(&data).await.is_ok();
					// Hyper может больше не опрашивать поток после отправки Content-Length.
					if good && total == len && expected.as_ref().is_none_or(|d| d == &encode_string(&hash.clone().finalize()))
						&& writer.flush().await.is_ok() {
						pending.commit();
						good = false;
					}
				}
				yield Ok(data);
			}
		};
		Response::from_parts(parts, Body::from_stream(output))
	}
	fn begin(
		self: &Arc<Self>,
		key: String,
		res: &Reply,
	) -> Option<(tokio::fs::File, Pending, u64)> {
		let h = res.headers();
		age(h, SystemTime::now())?;
		if res.status() != 200
			|| h.contains_key(header::SET_COOKIE)
			|| h.contains_key(header::CONTENT_RANGE)
			|| h.contains_key(header::CONTENT_ENCODING)
		{
			return None;
		}
		for v in h.get_all(header::CACHE_CONTROL) {
			if v.to_str().ok()?.split(',').any(|p| {
				matches!(
					p.trim()
						.split('=')
						.next()
						.unwrap()
						.trim()
						.to_ascii_lowercase()
						.as_str(),
					"private" | "no-store" | "no-cache" | "must-revalidate"
				)
			}) {
				return None;
			}
		}
		if h.get_all(header::VARY).iter().any(|v| {
			v.to_str().unwrap_or("*").split(',').any(|k| {
				!matches!(
					k.trim().to_ascii_lowercase().as_str(),
					"accept" | "accept-encoding"
				)
			})
		}) {
			return None;
		}
		let len = h
			.get(header::CONTENT_LENGTH)?
			.to_str()
			.ok()?
			.parse::<u64>()
			.ok()?;
		let fields: Vec<_> = h
			.iter()
			.filter_map(|(k, v)| Some((k.as_str(), v.to_str().ok()?)))
			.collect();
		let mut meta = serde_json::to_vec(&fields).ok()?;
		meta.push(b'\n');
		let bytes = len.checked_add(meta.len() as u64)?;
		let mut i = self.index.lock().unwrap();
		if i.files.contains_key(key.as_str())
			|| i.pending.contains_key(&key)
			|| !self.clean(&mut i, bytes).ok()?
		{
			return None;
		}
		let mut tmp = tempfile::Builder::new()
			.prefix(".part-")
			.tempfile_in(&self.root)
			.ok()?;
		tmp.write_all(&meta).ok()?;
		let (file, path) = tmp.into_parts();
		i.pending.insert(key.clone(), bytes);
		i.used += bytes;
		Some((
			tokio::fs::File::from_std(file),
			Pending {
				key,
				path,
				cache: self.clone(),
				committed: false,
			},
			len,
		))
	}
}
// Бронь места снимается и при отмене передачи клиентом.
struct Pending {
	key: String,
	path: tempfile::TempPath,
	cache: Arc<Cache>,
	committed: bool,
}
impl Pending {
	fn commit(&mut self) {
		let mut i = self.cache.index.lock().unwrap();
		if fs::rename(&self.path, self.cache.root.join(&self.key)).is_ok() {
			let now = SystemTime::now();
			let bytes = i.pending.remove(&self.key).unwrap();
			self.committed = true;
			i.track(
				Arc::from(self.key.as_str()),
				Entry {
					bytes,
					created: now,
					used: now,
				},
				self.cache.ttl.is_some(),
			);
		}
	}
}
impl Drop for Pending {
	fn drop(&mut self) {
		// После публикации ключ уже может принадлежать следующей загрузке.
		if self.committed {
			return;
		}
		let mut i = self.cache.index.lock().unwrap();
		if let Some(bytes) = i.pending.remove(&self.key) {
			i.used -= bytes;
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn ttl_units_and_limits() -> Result<()> {
		for (value, seconds) in [
			("1m", 60),
			("1M", 2_630_016),
			("1y", 31_557_600),
			("7d", 604_800),
		] {
			let cfg: Config = noyalib::from_str(&format!("enabled: true\nttl: {value}"))?;
			assert_eq!(cfg.ttl, Some(Duration::from_secs(seconds)));
			cfg.validate()?;
		}
		for value in ["null", "0s"] {
			let cfg: Config = noyalib::from_str(&format!("enabled: true\nttl: {value}"))?;
			assert!(cfg.validate().is_err());
		}
		Ok(())
	}

	fn res(s: &'static str) -> Reply {
		Response::builder()
			.header("Content-Length", s.len())
			.body(Body::from(s))
			.unwrap()
	}
	async fn drain(response: Reply) {
		axum::body::to_bytes(response.into_body(), 1024)
			.await
			.unwrap();
	}
	#[tokio::test]
	async fn manual_clear_leaves_pending_writes_and_other_files_alone() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let c = Cache::open(Config {
			enabled: true,
			directory: Some(dir.path().into()),
			max_size: Some("1MiB".into()),
			ttl: None,
		})?;
		let preserved = c.root.join("unrelated");
		fs::write(&preserved, "unrelated")?;
		let first = key("first", "");
		let writing = key("writing", "");
		drain(c.wrap(first.clone(), res("a"), None, None)).await;
		let pending = c.wrap(writing.clone(), res("b"), None, None);
		assert_eq!(c.clear().await?, 1);
		assert_eq!(c.clear().await?, 0);
		assert!(c.hit(&first).await.is_none());
		drain(pending).await;
		assert!(c.hit(&writing).await.is_some());
		assert_eq!(fs::read_to_string(preserved)?, "unrelated");
		Ok(())
	}

	#[tokio::test]
	async fn atomic_lru() {
		let tmp = tempfile::tempdir().unwrap();
		let c = Cache::open(Config {
			enabled: true,
			directory: Some(tmp.path().into()),
			max_size: Some("60B".into()),
			ttl: None,
		})
		.unwrap();
		let a = key("a", "");
		let b = key("b", "");
		let third = key("third", "");
		let guard = c.reserve(&a).await.unwrap();
		let pending = c.wrap(a.clone(), res("a"), None, Some(guard));
		assert!(
			tokio::time::timeout(Duration::from_millis(5), c.reserve(&a))
				.await
				.is_err()
		);
		drain(c.wrap(a.clone(), res("b"), None, None)).await;
		assert!(c.hit(&a).await.is_none());
		drain(pending).await;
		assert!(
			tokio::time::timeout(Duration::from_secs(1), c.reserve(&a))
				.await
				.unwrap()
				.is_some()
		);
		drain(c.wrap(b.clone(), res("b"), None, None)).await;
		assert!(c.hit(&b).await.is_some());
		let bytes = axum::body::to_bytes(c.hit(&a).await.unwrap().into_body(), 1024)
			.await
			.unwrap();
		assert_eq!(bytes, "a");
		assert_eq!(c.index.lock().unwrap().lru.len(), 2);
		drain(c.wrap(third.clone(), res("c"), None, None)).await;
		assert!(c.hit(&b).await.is_none());
		assert!(c.hit(&a).await.is_some());
		assert!(c.hit(&third).await.is_some());
		assert_eq!(c.index.lock().unwrap().lru.len(), 2);
		drop(c.wrap(b.clone(), res("b"), None, None));
		assert!(c.index.lock().unwrap().pending.is_empty());
	}

	#[tokio::test]
	async fn integrity_and_limits() {
		let tmp = tempfile::tempdir().unwrap();
		let c = Cache::open(Config {
			enabled: true,
			directory: Some(tmp.path().into()),
			max_size: Some("100B".into()),
			ttl: Some(Duration::from_millis(50)),
		})
		.unwrap();
		let k = key("blob", "");
		assert_eq!(
			k,
			"bc103b4a84971ef6459b294a2b98568a2bfb72cded09d4acd1e16366a401f95b"
		);
		let mut response = res("incomplete");
		response
			.headers_mut()
			.insert("content-length", "27".parse().unwrap());
		drain(c.wrap(k.clone(), response, None, None)).await;
		assert!(c.hit(&k).await.is_none());
		drain(c.wrap(k.clone(), res("abc"), Some("wrong".to_owned()), None)).await;
		assert!(c.hit(&k).await.is_none());
		let expired = Response::builder()
			.header("Content-Length", 1)
			.header("Cache-Control", "public")
			.header("Cache-Control", "max-age=0")
			.body(Body::from("a"))
			.unwrap();
		drain(c.wrap(k.clone(), expired, None, None)).await;
		assert!(c.hit(&k).await.is_none());
		let mut private = res("secret");
		private
			.headers_mut()
			.insert("cache-control", "no-store".parse().unwrap());
		drain(c.wrap(k.clone(), private, None, None)).await;
		assert!(c.hit(&k).await.is_none());
		let digest = "2689367b205c16ce32ed4200942b8b8b1e262dfc70d9bc9fbc77c49699a4f1df";
		drain(c.wrap(k.clone(), res("ok"), Some(digest.into()), None)).await;
		assert!(c.hit(&k).await.is_some());
		tokio::time::sleep(Duration::from_millis(60)).await;
		assert!(c.hit(&k).await.is_none());
	}

	#[tokio::test]
	async fn broken_files_can_be_replaced() -> Result<()> {
		let tmp = tempfile::tempdir()?;
		let c = Cache::open(Config {
			enabled: true,
			directory: Some(tmp.path().into()),
			max_size: Some("100B".into()),
			ttl: None,
		})?;
		let k = key("object", "");
		let file = c.root.join(&k);
		for problem in ["missing", "short", "junk", "wrong header"] {
			drain(c.wrap(k.clone(), res("fixture"), None, None)).await;
			assert!(file.is_file());
			match problem {
				"missing" => fs::remove_file(&file)?,
				"short" => File::options()
					.write(true)
					.open(&file)?
					.set_len(file.metadata()?.len() - 1)?,
				"junk" => fs::write(&file, b"broken\n")?,
				_ => fs::write(&file, b"[[\"content-length\",\"6\"]]\nfixture")?,
			}
			assert!(c.hit(&k).await.is_none(), "{problem}");
			assert!(!file.exists(), "{problem}");
			let index = c.index.lock().unwrap();
			assert_eq!(index.used, 0, "{problem}");
			assert!(index.lru.is_empty());
			assert!(index.by_creation.is_empty());
		}
		drain(c.wrap(k.clone(), res("restored"), None, None)).await;
		let body = c.hit(&k).await.unwrap().into_body();
		assert_eq!(axum::body::to_bytes(body, 1024).await?, "restored");
		Ok(())
	}

	#[tokio::test]
	async fn lru_recovers_after_external_cleanup() -> Result<()> {
		let tmp = tempfile::tempdir()?;
		let c = Cache::open(Config {
			enabled: true,
			directory: Some(tmp.path().into()),
			max_size: Some("50B".into()),
			ttl: None,
		})?;
		let a = key("a", "");
		let b = key("b", "");
		drain(c.wrap(a.clone(), res("fixture"), None, None)).await;
		fs::remove_file(c.root.join(&a))?;
		drain(c.wrap(b.clone(), res("fixture"), None, None)).await;
		assert!(c.hit(&b).await.is_some());
		assert!(c.hit(&a).await.is_none());
		Ok(())
	}

	#[tokio::test]
	async fn truncated_entry_rejected_after_restart() -> Result<()> {
		let tmp = tempfile::tempdir()?;
		let cfg = || Config {
			enabled: true,
			directory: Some(tmp.path().into()),
			max_size: Some("50B".into()),
			ttl: None,
		};
		let a = key("a", "");
		let c = Cache::open(cfg())?;
		drain(c.wrap(a.clone(), res("fixture"), None, None)).await;
		let file = c.root.join(&a);
		drop(c);
		File::options()
			.write(true)
			.open(&file)?
			.set_len(file.metadata()?.len() - 1)?;
		let reopened = Cache::open(cfg())?;
		assert!(reopened.hit(&a).await.is_none());
		assert_eq!(reopened.index.lock().unwrap().used, 0);
		Ok(())
	}

	#[tokio::test]
	async fn old_stream_cannot_cancel_replacement() -> Result<()> {
		let tmp = tempfile::tempdir()?;
		let c = Cache::open(Config {
			enabled: true,
			directory: Some(tmp.path().into()),
			max_size: Some("50B".into()),
			ttl: None,
		})?;
		let k = key("object", "");
		let mut first = c
			.wrap(k.clone(), res("first"), None, None)
			.into_body()
			.into_data_stream();
		assert_eq!(first.next().await.unwrap()?, "first");
		fs::remove_file(c.root.join(&k))?;
		assert!(c.hit(&k).await.is_none());
		let second = c.wrap(k.clone(), res("second"), None, None);
		drop(first);
		assert!(c.index.lock().unwrap().pending.contains_key(&k));
		drain(second).await;
		let body = c.hit(&k).await.unwrap().into_body();
		assert_eq!(axum::body::to_bytes(body, 1024).await?, "second");
		Ok(())
	}

	#[tokio::test]
	#[ignore = "local disk benchmark"]
	async fn full_cache_eviction() -> Result<()> {
		let d = tempfile::tempdir()?;
		let root = d.path().join("retriever-v1");
		fs::create_dir(&root)?;
		let raw = b"[[\"content-length\",\"1\"]]\na";
		for n in 0..4096 {
			fs::write(root.join(key(&n.to_string(), "")), raw)?;
		}
		let cfg = Config {
			enabled: true,
			directory: Some(d.path().into()),
			max_size: Some(format!("{}B", raw.len() * 4096)),
			ttl: None,
		};
		let c = Cache::open(cfg)?;
		let t = std::time::Instant::now();
		for n in 4096..4352 {
			let resp = Response::builder()
				.header("Content-Length", 1)
				.body(Body::from("a"))?;
			let out = c.wrap(key(&n.to_string(), ""), resp, None, None);
			assert_eq!(
				axum::body::to_bytes(out.into_body(), 32).await?.as_ref(),
				b"a"
			);
		}
		println!("256 evictions, 4096 entries, {:?}", t.elapsed());
		assert_eq!(c.index.lock().unwrap().files.len(), 4096);
		Ok(())
	}
}
