use std::{
	net::IpAddr,
	time::{Duration, SystemTime},
};
use tokio::sync::mpsc;

const SAMPLE: Duration = Duration::from_secs(5);
const SETTLE: Duration = Duration::from_secs(2);
const GAP: Duration = Duration::from_secs(15);

#[derive(Default)]
pub(crate) struct Monitor {
	events: Option<mpsc::Receiver<()>>,
}

impl Monitor {
	pub(crate) fn reset(&mut self) {
		self.events = None;
	}

	pub(crate) async fn changed(&mut self) {
		loop {
			let events = self.events.get_or_insert_with(|| {
				let (tx, rx) = mpsc::channel(1);
				tokio::spawn(watch(tx));
				rx
			});
			if events.recv().await.is_some() {
				return;
			}
			self.reset();
		}
	}
}

// Проверка не зависит от времени выполнения команд в контроллере.
async fn watch(tx: mpsc::Sender<()>) {
	let mut detector = Detector::default();
	while !tx.is_closed() {
		let addresses = tokio::task::spawn_blocking(retriever_core::engine::network_signature)
			.await
			.ok()
			.and_then(Result::ok);
		if detector.observe(SystemTime::now(), addresses) {
			let _ = tx.try_send(());
		}
		let delay = if detector.pending > 0 { SETTLE } else { SAMPLE };
		tokio::select! {
			_ = tx.closed() => return,
			_ = tokio::time::sleep(delay) => (),
		}
	}
}

#[derive(Default)]
struct Detector {
	last: Option<SystemTime>,
	addresses: Option<Vec<IpAddr>>,
	pending: u8,
}

impl Detector {
	fn observe(&mut self, now: SystemTime, addresses: Option<Vec<IpAddr>>) -> bool {
		// В Linux время Instant останавливается на время сна.
		let gap = self
			.last
			.replace(now)
			.is_some_and(|last| now.duration_since(last).is_ok_and(|elapsed| elapsed >= GAP));
		let changed = addresses.is_some_and(|current| {
			let changed = self.addresses.as_ref().is_some_and(|old| old != &current);
			self.addresses = Some(current);
			changed
		});
		if self.addresses.as_ref().is_some_and(Vec::is_empty) {
			// После отключения дождёмся адреса, даже если DHCP вернёт прежний.
			self.pending = 0;
			return false;
		}
		if (gap || changed) && self.pending < 5 {
			self.pending += 1;
			return false;
		}
		std::mem::take(&mut self.pending) > 0
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::{net::Ipv4Addr, time::UNIX_EPOCH};

	fn sample(detector: &mut Detector, seconds: u64, addresses: &[u8]) -> bool {
		detector.observe(
			UNIX_EPOCH + Duration::from_secs(seconds),
			Some(
				addresses
					.iter()
					.map(|&last| Ipv4Addr::new(192, 0, 2, last).into())
					.collect(),
			),
		)
	}

	#[test]
	fn wake_with_unchanged_addresses_is_one_event() {
		let mut d = Detector::default();
		assert!(!sample(&mut d, 0, &[1]));
		assert!(!sample(&mut d, 5, &[1]));
		assert!(!sample(&mut d, 300, &[1]));
		assert!(sample(&mut d, 302, &[1]));
		assert!(!sample(&mut d, 307, &[1]));
		assert!(!sample(&mut d, 312, &[1]));
	}

	#[test]
	fn wait_for_connectivity_and_coalesce_a_burst_of_interface_changes() {
		let mut d = Detector::default();
		assert!(!sample(&mut d, 0, &[1]));
		assert!(!sample(&mut d, 300, &[]));
		assert!(!sample(&mut d, 305, &[]));
		assert!(!sample(&mut d, 310, &[1]));
		assert!(!sample(&mut d, 312, &[1, 2]));
		assert!(!sample(&mut d, 314, &[2]));
		assert!(sample(&mut d, 316, &[2]));
		assert!(!sample(&mut d, 321, &[2]));
		assert!(!sample(&mut d, 326, &[]));
		assert!(!sample(&mut d, 331, &[2]));
		assert!(sample(&mut d, 333, &[2]));
	}

	#[test]
	fn a_failed_read_or_backwards_clock_jump_is_not_a_network_change() {
		let mut d = Detector::default();
		assert!(!sample(&mut d, 60, &[1]));
		assert!(!d.observe(UNIX_EPOCH + Duration::from_secs(65), None));
		assert!(!sample(&mut d, 70, &[1]));
		assert!(!sample(&mut d, 2, &[1]));
		assert!(!sample(&mut d, 7, &[1]));
	}
}
