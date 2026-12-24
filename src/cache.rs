use crate::proxy::Reply;
use anyhow::{Context, Result, ensure};
use axum::body::Body;
use base16ct::lower::encode_string;
use futures_util::StreamExt;
use hyper::{Response, header};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
	collections::HashMap,
	fs::{self, File},
	io::Write,
	path::PathBuf,
	sync::{Arc, Mutex, Weak},
	time::{Duration, SystemTime},
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

#[derive(Deserialize, Default)]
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
	files: HashMap<String, Entry>,
	pending: HashMap<String, u64>,
	used: u64,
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
			index.files.insert(
				k,
				Entry {
					bytes: meta.len(),
					created: meta.modified()?,
					used: meta.accessed()?,
				},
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
					if c.clean(&mut c.index.lock().unwrap(), 0).is_err() {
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
	fn clean(&self, i: &mut Index, add: u64) -> Result<bool> {
		if add > self.limit || i.pending.values().sum::<u64>() > self.limit - add {
			return Ok(false);
		}
		if add > 0 && i.used <= self.limit - add {
			return Ok(true);
		}
		let mut entries: Vec<_> = i
			.files
			.iter()
			.map(|(k, e)| (!self.expired(e), e.used, k.clone()))
			.collect();
		entries.sort_unstable();
		for (live, _, k) in entries {
			if live && i.used <= self.limit - add {
				break;
			}
			fs::remove_file(self.root.join(&k))?;
			i.used -= i.files.remove(&k).unwrap().bytes;
		}
		Ok(i.used <= self.limit - add)
	}
	pub async fn hit(&self, key: &str) -> Option<Reply> {
		let now = SystemTime::now();
		let (f, created) = {
			let mut i = self.index.lock().unwrap();
			let e = i.files.get_mut(key)?;
			if self.expired(e) {
				fs::remove_file(self.root.join(key)).ok()?;
				i.used -= i.files.remove(key)?.bytes;
				return None;
			}
			e.used = now;
			(File::open(self.root.join(key)).ok()?, e.created)
		};
		use tokio::io::AsyncReadExt;
		let mut reader = tokio::io::BufReader::new(tokio::fs::File::from_std(f));
		let mut line = String::new();
		(&mut reader)
			.take(1024 * 1024)
			.read_line(&mut line)
			.await
			.ok()?;
		let pairs: Vec<(String, String)> = serde_json::from_str(&line).ok()?;
		let mut builder = Response::builder();
		for (k, v) in pairs {
			builder = builder.header(k, v);
		}
		let headers = builder.headers_mut()?;
		let Some(current_age) = age(headers, created) else {
			let mut i = self.index.lock().unwrap();
			if i.files.get(key).is_some_and(|e| e.created == created)
				&& fs::remove_file(self.root.join(key)).is_ok()
			{
				i.used -= i.files.remove(key)?.bytes;
			}
			return None;
		};
		headers.insert(header::AGE, current_age.into());
		builder
			.body(Body::from_stream(tokio_util::io::ReaderStream::new(reader)))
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
		if i.files.contains_key(&key)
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
}
impl Pending {
	fn commit(&mut self) {
		let mut i = self.cache.index.lock().unwrap();
		if fs::rename(&self.path, self.cache.root.join(&self.key)).is_ok() {
			let now = SystemTime::now();
			let bytes = i.pending.remove(&self.key).unwrap();
			i.files.insert(
				self.key.clone(),
				Entry {
					bytes,
					created: now,
					used: now,
				},
			);
		}
	}
}
impl Drop for Pending {
	fn drop(&mut self) {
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
		drain(c.wrap(third.clone(), res("c"), None, None)).await;
		assert!(c.hit(&b).await.is_none());
		assert!(c.hit(&a).await.is_some());
		assert!(c.hit(&third).await.is_some());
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
}
