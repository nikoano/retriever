use crate::metrics::Metrics;
use serde::{Deserialize, Serialize};
use std::{
	collections::VecDeque,
	sync::Mutex,
	time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const WINDOWS: [(u64, u64); 3] = [(300, 1), (3600, 15), (86400, 300)];

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Sample {
	pub at_ms: u64,
	pub rx_per_sec: u64,
	pub tx_per_sec: u64,
	pub active: u64,
	pub cpu_percent: Option<f64>,
	pub rss_bytes: Option<u64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Series {
	pub range_secs: u64,
	pub step_secs: u64,
	pub samples: Vec<Sample>,
}

pub(super) fn window_for(range_secs: u64) -> usize {
	WINDOWS
		.iter()
		.position(|&(length, _)| range_secs <= length)
		.unwrap_or(WINDOWS.len() - 1)
}

// Агент передаёт готовые замеры с переменным интервалом. Для каждого шага
// сохраняем последний замер. Отсутствие отчётов не означает нулевой трафик.
#[derive(Default)]
pub(crate) struct RemoteHistory {
	windows: [VecDeque<Sample>; WINDOWS.len()],
}

impl RemoteHistory {
	pub(crate) fn insert(&mut self, point: Sample) {
		for (window, (duration, step)) in self.windows.iter_mut().zip(WINDOWS) {
			if window.back().is_some_and(|p| point.at_ms < p.at_ms) {
				window.clear();
			}
			let step_ms = step * 1000;
			if let Some(last) = window.back_mut()
				&& last.at_ms / step_ms == point.at_ms / step_ms
			{
				*last = point;
			} else {
				if window.len() >= duration.div_ceil(step) as usize {
					window.pop_front();
				}
				window.push_back(point);
			}
			while window
				.front()
				.is_some_and(|p| point.at_ms.saturating_sub(p.at_ms) >= duration * 1000)
			{
				window.pop_front();
			}
		}
	}
	pub(crate) fn samples(&self, range_secs: u64) -> Vec<Sample> {
		let window = &self.windows[window_for(range_secs)];
		let Some(last) = window.back() else {
			return Vec::new();
		};
		let range_ms = range_secs.saturating_mul(1000);
		window
			.iter()
			.filter(|p| last.at_ms.saturating_sub(p.at_ms) < range_ms)
			.copied()
			.collect()
	}

	pub(super) fn step(range_secs: u64) -> u64 {
		WINDOWS[window_for(range_secs)].1
	}
}

struct Reading {
	time: Instant,
	rx: u64,
	tx: u64,
	cpu: Option<i64>,
}

impl Reading {
	fn read(m: &Metrics) -> (Self, u64) {
		let (_, active, _, rx, tx, _, _) = m.totals();
		(
			Self {
				time: Instant::now(),
				rx,
				tx,
				cpu: cpu_time(),
			},
			active,
		)
	}
}

// Для часового и суточного графиков суммируем байты, а не мгновенные скорости.
#[derive(Default)]
struct Bucket {
	latest: Sample,
	dt: f64,
	rx: u64,
	tx: u64,
	cpu: Option<i64>,
}

impl Bucket {
	fn add(&mut self, point: Sample, delta: &Delta) {
		self.latest = point;
		self.rx = self.rx.saturating_add(delta.rx);
		self.tx = self.tx.saturating_add(delta.tx);
		self.cpu = match (self.cpu, delta.cpu) {
			(None, value) if self.dt == 0. => value,
			(Some(a), Some(b)) => Some(a + b),
			_ => None,
		};
		self.dt += delta.dt;
		if self.dt > 0. {
			self.latest.rx_per_sec = (self.rx as f64 / self.dt).round() as u64;
			self.latest.tx_per_sec = (self.tx as f64 / self.dt).round() as u64;
			self.latest.cpu_percent = self
				.cpu
				.map(|us| (us as f64 / (100. * self.dt)).round() / 100.);
		}
	}
}

struct Delta {
	dt: f64,
	rx: u64,
	tx: u64,
	cpu: Option<i64>,
}

#[derive(Default)]
struct History {
	previous: Option<Reading>,
	last: Sample,
	windows: [VecDeque<Bucket>; 3],
}

impl History {
	fn insert(
		&mut self,
		reading: Reading,
		at_ms: u64,
		active: u64,
		rss_bytes: Option<u64>,
		history: Duration,
	) {
		let point = Sample {
			at_ms,
			active,
			rss_bytes,
			..Sample::default()
		};
		let Some(before) = self.previous.replace(reading) else {
			self.last = point;
			return;
		};
		let current = self.previous.as_ref().unwrap();
		let delta = Delta {
			dt: current
				.time
				.saturating_duration_since(before.time)
				.as_secs_f64(),
			rx: current.rx.saturating_sub(before.rx),
			tx: current.tx.saturating_sub(before.tx),
			cpu: current
				.cpu
				.zip(before.cpu)
				.map(|(new, old)| new.saturating_sub(old).max(0)),
		};
		let mut speed = Bucket::default();
		speed.add(point, &delta);
		self.last = speed.latest;
		for (window, (duration, step)) in self.windows.iter_mut().zip(WINDOWS) {
			let len = history.as_secs().min(duration);
			if len == 0 || at_ms < window.back().map_or(0, |v| v.latest.at_ms) {
				window.clear();
			}
			if len == 0 {
				continue;
			}
			if window
				.back()
				.is_none_or(|point| point.latest.at_ms / (step * 1000) != at_ms / (step * 1000))
			{
				window.push_back(Bucket::default());
			}
			window.back_mut().unwrap().add(point, &delta);
			while window
				.front()
				.is_some_and(|p| at_ms.saturating_sub(p.latest.at_ms) >= len * 1000)
				|| window.len() > len.div_ceil(step) as usize
			{
				window.pop_front();
			}
		}
	}

	fn series(&self, window: usize, history: Duration) -> Series {
		let (range, step) = WINDOWS[window];
		let range_secs = range.min(history.as_secs());
		let samples = self.windows[window]
			.iter()
			.filter(|bucket| {
				self.last.at_ms.saturating_sub(bucket.latest.at_ms) < range_secs * 1000
			})
			.map(|bucket| bucket.latest)
			.collect();
		Series {
			range_secs,
			step_secs: step,
			samples,
		}
	}
}

#[derive(Default)]
pub struct Storage(Mutex<History>);

impl Storage {
	pub(crate) fn sample(&self, metrics: &Metrics, rss: Option<u64>, duration: Duration) {
		let mut history = self.0.lock().unwrap();
		let (reading, active) = Reading::read(metrics);
		let at_ms = SystemTime::now()
			.duration_since(UNIX_EPOCH)
			.unwrap_or_default()
			.as_millis() as u64;
		history.insert(reading, at_ms, active, rss, duration);
	}

	pub(super) fn get(&self, window: usize, duration: Duration) -> (Sample, Series) {
		let history = self.0.lock().unwrap();
		(history.last, history.series(window, duration))
	}
	pub fn current(&self) -> Sample {
		self.0.lock().unwrap().last
	}

	pub fn samples(&self, seconds: u64) -> Vec<Sample> {
		self.get(window_for(seconds), Duration::from_secs(seconds))
			.1
			.samples
	}
}

#[cfg(unix)]
fn cpu_time() -> Option<i64> {
	use nix::sys::{
		resource::{UsageWho, getrusage},
		time::TimeValLike,
	};
	let usage = getrusage(UsageWho::RUSAGE_SELF).ok()?;
	Some(usage.system_time().num_microseconds() + usage.user_time().num_microseconds())
}

#[cfg(windows)]
fn cpu_time() -> Option<i64> {
	use windows_sys::Win32::{
		Foundation::FILETIME,
		System::Threading::{GetCurrentProcess, GetProcessTimes},
	};
	let [mut start, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
	// Псевдодескриптор текущего процесса не закрывается. FILETIME измеряется в 100 нс.
	let ok = unsafe {
		GetProcessTimes(
			GetCurrentProcess(),
			&mut start,
			&mut end,
			&mut kernel,
			&mut user,
		)
	};
	let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
	(ok != 0).then(|| (ticks(kernel).saturating_add(ticks(user)) / 10) as i64)
}

#[cfg(windows)]
pub(crate) fn rss() -> Option<u64> {
	use windows_sys::Win32::System::{
		ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
		Threading::GetCurrentProcess,
	};
	let mut counters = PROCESS_MEMORY_COUNTERS::default();
	let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
	// Система заполняет только предоставленную структуру. Читаем её при успешном вызове.
	let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) };
	(ok != 0).then_some(counters.WorkingSetSize as u64)
}

#[cfg(target_os = "macos")]
pub(crate) fn rss() -> Option<u64> {
	use nix::libc::{PROC_PIDTASKINFO, proc_pidinfo, proc_taskinfo};
	let mut task = std::mem::MaybeUninit::<proc_taskinfo>::uninit();
	let size = size_of::<proc_taskinfo>() as i32;
	// proc_pidinfo возвращает фактический размер записи. Неполную запись читать нельзя.
	unsafe {
		let n = proc_pidinfo(
			std::process::id() as i32,
			PROC_PIDTASKINFO,
			0,
			task.as_mut_ptr().cast(),
			size,
		);
		(n == size).then(|| task.assume_init().pti_resident_size)
	}
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(crate) fn rss() -> Option<u64> {
	let status = std::fs::read_to_string("/proc/self/status").ok()?;
	status.lines().find_map(|line| {
		line.strip_prefix("VmRSS:")?
			.split_whitespace()
			.next()?
			.parse::<u64>()
			.ok()?
			.checked_mul(1024)
	})
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn remote_history_coalesces_bursts_expires_points_and_resets_on_clock_reversal() {
		let mut history = RemoteHistory::default();
		let point = |at_ms| Sample {
			at_ms,
			tx_per_sec: at_ms,
			..Default::default()
		};
		assert!(history.samples(86400).is_empty());
		for at_ms in [10, 100, 999, 1_000, 20_000, 79_999] {
			history.insert(point(at_ms));
		}
		assert!(history.samples(0).is_empty());
		let values = |range| {
			history
				.samples(range)
				.iter()
				.map(|p| p.tx_per_sec)
				.collect::<Vec<_>>()
		};
		assert_eq!(values(60), [20_000, 79_999]);
		assert_eq!(values(300), [999, 1_000, 20_000, 79_999]);
		assert_eq!(values(3600), [1_000, 20_000, 79_999]);
		assert_eq!(values(86400), [79_999]);
		for tick in 80..=86_500 {
			history.insert(point(tick * 1000));
		}
		for (length, step) in WINDOWS {
			assert_eq!(
				history.samples(length).len(),
				length.div_ceil(step) as usize
			);
		}
		history.insert(point(200_000_000));
		for window in &history.windows {
			assert_eq!(window.len(), 1);
		}
		history.insert(point(1));
		for window in &history.windows {
			assert_eq!(window.len(), 1);
			assert_eq!(window[0].at_ms, 1);
		}
	}

	#[test]
	fn desktop_history_without_an_http_listener() -> anyhow::Result<()> {
		let mut cfg = crate::config::parse(&noyalib::from_str(crate::config::SAMPLE)?)?;
		assert!(!cfg.desktop_metrics);
		assert!(cfg.dashboard.is_none());
		cfg.desktop_metrics = true;
		let net = crate::net::Network::configured(&mut cfg, true)?;
		assert!(net.metrics.enabled);
		let history = Storage::default();
		history.sample(&net.metrics, rss(), super::super::day());
		let p = history.current();
		assert_eq!((p.rx_per_sec, p.tx_per_sec, p.active), (0, 0, 0));
		assert!(p.cpu_percent.is_none());
		assert!(p.rss_bytes.is_some_and(|rss| rss > 0));
		assert!(cpu_time().is_some());
		Ok(())
	}

	#[test]
	fn bounded_windows_and_weighted_rates() {
		let mut history = History::default();
		let start = Instant::now();
		let mut insert = |n: u64, duration: Duration| {
			history.insert(
				Reading {
					time: start + Duration::from_secs(n),
					rx: n * 2000,
					tx: n * 600,
					cpu: Some(n as i64 * 250000),
				},
				n * 1000,
				n,
				Some(n),
				duration,
			)
		};
		for i in 0..=2 * 86400 {
			insert(i, super::super::day())
		}
		for (index, (seconds, step)) in WINDOWS.into_iter().enumerate() {
			let series = history.series(index, super::super::day());
			assert_eq!(series.samples.len() as u64, seconds / step);
			for p in series.samples {
				assert_eq!(p.rx_per_sec, 2000);
				assert_eq!(p.tx_per_sec, 600);
				assert_eq!(p.cpu_percent, Some(25.0));
			}
		}
		let storage = Storage(Mutex::new(history));
		for (seconds, expected) in [(0, 0), (60, 60), (300, 300), (3600, 240), (86400, 288)] {
			let samples = storage.samples(seconds);
			assert_eq!(samples.len(), expected);
			assert!(
				samples
					.iter()
					.all(|p| storage.current().at_ms - p.at_ms < seconds * 1000)
			);
		}
		let mut history = storage.0.into_inner().unwrap();
		history.insert(
			Reading {
				time: start + Duration::from_secs(2 * 86400 + 1),
				rx: 0,
				tx: 0,
				cpu: None,
			},
			(2 * 86400 + 1) * 1000,
			0,
			None,
			Duration::ZERO,
		);
		assert!(history.windows.iter().all(VecDeque::is_empty));
		assert_eq!(history.last.rx_per_sec, 0);
		assert_eq!(history.last.cpu_percent, None);
	}

	#[test]
	fn monotonic_clock_and_interval_weighting() {
		let mut history = History::default();
		let t = Instant::now();
		for (elapsed, rx) in [(0, 0), (1, 40), (4, 80)] {
			history.insert(
				Reading {
					time: t + Duration::from_secs(elapsed),
					rx,
					tx: 0,
					cpu: None,
				},
				elapsed * 1000,
				5,
				None,
				super::super::day(),
			);
		}
		assert_eq!(
			history.series(1, super::super::day()).samples[0].rx_per_sec,
			20
		);
		history.insert(
			Reading {
				time: t + Duration::from_secs(5),
				rx: 90,
				tx: 0,
				cpu: None,
			},
			2000,
			5,
			None,
			super::super::day(),
		);
		assert_eq!(
			history.series(1, super::super::day()).samples[0].rx_per_sec,
			10
		);
	}
}
