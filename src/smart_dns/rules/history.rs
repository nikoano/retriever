use super::{Config, Entry, Origin, Route};
use crate::{language::t, tr};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub(super) struct Dates {
	pub(super) attempted: Option<SystemTime>,
	pub(super) success: Option<SystemTime>,
	pub(super) observed: Option<SystemTime>,
	pub(super) modified: Option<SystemTime>,
}

#[derive(Default)]
enum Outcome {
	#[default]
	Cached,
	Success,
	Failed,
	Skipped,
}

#[derive(Default)]
struct Record {
	dates: Dates,
	digest: Option<[u8; 32]>,
	active: Option<[u8; 32]>,
	cached_at: Option<SystemTime>,
	outcome: Outcome,
}

impl Record {
	fn success(&mut self, digest: [u8; 32], modified: Option<SystemTime>, now: SystemTime) {
		if self.digest.is_some_and(|old| old != digest) {
			self.dates.observed = Some(now);
		}
		self.digest = Some(digest);
		self.dates.success = Some(now);
		self.dates.modified = modified.filter(|date| *date >= UNIX_EPOCH);
		self.outcome = Outcome::Success;
	}

	fn describe(&self, entry: Entry) -> String {
		let mut line = format!(
			"{} · {} · {}",
			entry.route,
			entry.origin,
			match self.outcome {
				Outcome::Failed => t("ошибка", "failed", "失败"),
				Outcome::Cached => t("из кеша", "cached", "来自缓存"),
				Outcome::Success => "OK",
				Outcome::Skipped => t(
					"не проверен, вышло время",
					"not checked, timed out",
					"未检查，已超时"
				),
			}
		);
		if let Some(cached) = self.cached_at {
			line.push_str(&tr!(
				" · активный кеш {}",
				" · active cache {}",
				" · 当前缓存 {}",
				age(Some(cached))
			));
		}
		line.push_str(&tr!(
			"\nПопытка {} · успех {} · изменение {}",
			"\nAttempt {} · success {} · change {}",
			"\n尝试 {} · 成功 {} · 变更 {}",
			age(self.dates.attempted),
			age(self.dates.success),
			age(self.dates.observed)
		));
		if let Some(modified) = self.dates.modified {
			let kind = if matches!(entry.origin, Origin::File(_)) {
				"mtime"
			} else {
				"Last-Modified"
			};
			line.push_str(&format!(" · {kind} {}", age(Some(modified))));
		}
		if self.digest != self.active {
			line.push_str(t(" · не применено", " · not applied", " · 未应用"));
		}
		line
	}
}

pub(crate) fn age(time: Option<SystemTime>) -> String {
	let Some(s) = time
		.and_then(|date| date.elapsed().ok())
		.map(|duration| duration.as_secs())
	else {
		return "—".into();
	};
	match s {
		0..60 => tr!("{s} с назад", "{s}s ago", "{s} 秒前"),
		60..3600 => tr!("{} мин назад", "{}m ago", "{} 分钟前", s / 60),
		3600..86400 => tr!(
			"{} ч {} мин назад",
			"{}h {}m ago",
			"{} 小时 {} 分钟前",
			s / 3600,
			s % 3600 / 60
		),
		_ => tr!(
			"{} д {} ч назад",
			"{}d {}h ago",
			"{} 天 {} 小时前",
			s / 86400,
			s % 86400 / 3600
		),
	}
}

// Нумерация совпадает с конфигурацией. В отчёте нет локальных путей и URL.
pub(super) struct History(Mutex<Vec<(Entry, Record)>>);

impl History {
	pub(super) fn new(cfg: &Config) -> Self {
		let mut records = Vec::new();
		for (route, group) in [(Route::Direct, &cfg.direct), (Route::Proxy, &cfg.proxy)] {
			for origin in (1..=group.files.len())
				.map(Origin::File)
				.chain((1..=group.sources.len()).map(Origin::Source))
			{
				records.push((Entry { route, origin }, Record::default()));
			}
		}
		Self(Mutex::new(records))
	}

	fn update(&self, key: Entry, apply: impl FnOnce(&mut Record)) {
		let mut rows = self.0.lock().unwrap();
		let (_, row) = rows
			.iter_mut()
			.find(|(entry, _)| *entry == key)
			.expect("configured source");
		apply(row);
	}

	pub(super) fn checked(
		&self,
		entry: Entry,
		started: SystemTime,
		valid: Option<(&[u8], Option<SystemTime>)>,
	) {
		let checked = valid.map(|(data, modified)| (Sha256::digest(data).into(), modified));
		self.update(entry, |record| {
			record.dates.attempted = Some(started);
			if let Some((digest, modified)) = checked {
				record.success(digest, modified, SystemTime::now());
			} else {
				record.outcome = Outcome::Failed;
			}
		});
	}

	pub(super) fn skipped(&self, entry: Entry) {
		self.update(entry, |record| record.outcome = Outcome::Skipped);
	}

	pub(super) fn restore(
		&self,
		entry: Entry,
		data: &[u8],
		dates: Dates,
		saved: Option<SystemTime>,
	) {
		let digest = Sha256::digest(data).into();
		self.update(entry, |record| {
			record.digest = Some(digest);
			record.dates = dates;
			record.outcome = Outcome::Cached;
			record.cached_at = saved;
		});
	}

	pub(super) fn remote_dates(&self) -> Vec<Dates> {
		self.0
			.lock()
			.unwrap()
			.iter()
			.filter_map(|(entry, state)| {
				matches!(entry.origin, Origin::Source(_)).then_some(state.dates)
			})
			.collect()
	}

	pub(super) fn publish(&self, cached: bool) {
		for (_, record) in &mut *self.0.lock().unwrap() {
			record.active = record.digest;
			if !cached {
				record.cached_at = None;
			}
		}
	}

	pub(super) fn statuses(&self) -> Vec<String> {
		self.0
			.lock()
			.unwrap()
			.iter()
			.map(|(entry, state)| state.describe(*entry))
			.collect()
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::time::Duration;

	#[test]
	fn byte_changes_are_distinct_from_file_and_http_timestamps() {
		let mut record = Record::default();
		let now = SystemTime::now();
		let older = now - Duration::from_secs(3600);
		let first = now - Duration::from_secs(600);
		let changed = now - Duration::from_secs(300);
		record.success([1; 32], Some(older), first);
		assert_eq!(record.dates.observed, None);
		record.success([1; 32], Some(first), changed);
		assert_eq!(record.dates.observed, None);
		record.success([2; 32], Some(first), changed);
		assert_eq!(record.dates.observed, Some(changed));
		record.success([2; 32], None, now);
		assert_eq!(record.dates.observed, Some(changed));
		assert_eq!(record.dates.success, Some(now));
		assert_eq!(record.dates.modified, None);
	}
}
