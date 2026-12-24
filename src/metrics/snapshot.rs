use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
	pub totals: TrafficView,
	pub listeners: Vec<ListenerView>,
	pub upstreams: Vec<ExitView>,
	pub dns: DnsView,
	pub cache: Option<CacheView>,
	pub udp: UdpView,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrafficView {
	pub total: u64,
	pub active: u64,
	pub errors: u64,
	pub rx: u64,
	pub tx: u64,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListenerView {
	pub name: String,
	pub kind: String,
	pub listen: String,
	pub via: Vec<String>,
	pub traffic: TrafficView,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExitView {
	pub name: String,
	pub kind: String,
	pub status: String,
	pub traffic: TrafficView,
	pub ssh: Option<SshView>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub struct SshView {
	pub connections: u64,
	pub max_connections: u64,
	pub handshakes: u64,
	pub channels: u64,
	pub queued: u64,
	pub disconnects: u64,
	pub failures: u64,
	pub rtt_us: u64,
	pub open_us: u64,
	pub sessions: Vec<SessionView>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub struct SessionView {
	pub id: u64,
	pub channels: u64,
	pub rx: u64,
	pub tx: u64,
	pub rtt_us: u64,
	pub open_us: u64,
	pub age_secs: u64,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DnsView {
	pub requests: u64,
	pub proxied: u64,
	pub errors: u64,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CacheView {
	pub files: u64,
	pub bytes: u64,
	pub pending: u64,
	pub hits: u64,
	pub misses: u64,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub struct UdpView {
	pub active: u64,
	pub rx: u64,
	pub tx: u64,
	pub packets_in: u64,
	pub packets_out: u64,
}

impl Flow {
	fn view(&self, total: u64, errors: u64) -> TrafficView {
		TrafficView {
			total,
			active: self.active.load(Relaxed),
			errors,
			rx: self.read.load(Relaxed),
			tx: self.written.load(Relaxed),
		}
	}
}

impl Input {
	pub(super) fn view(&self) -> ListenerView {
		let t = &self.traffic;
		ListenerView {
			name: self.name.clone(),
			kind: self.kind.clone(),
			listen: self.listen.to_string(),
			via: self.via.clone(),
			traffic: t.flow.view(t.total.load(Relaxed), t.errors.load(Relaxed)),
		}
	}
}

impl Upstream {
	fn view(&self) -> TrafficView {
		let errors = self.errors.load(Relaxed) + self.udp[0].load(Relaxed);
		let total = errors + self.success.load(Relaxed) + self.udp[1].load(Relaxed);
		self.flow.view(total, errors)
	}

	fn status(&self, backoff: bool, ssh: Option<&SshView>) -> &'static str {
		if backoff {
			return "backoff";
		}
		let last = self.last_transport.load(Relaxed);
		if let Some(pool) = ssh {
			if pool.connections > 0 {
				return "ok";
			}
			if last == 2 || last == 0 && pool.failures > 0 {
				return "error";
			}
			return "idle";
		}
		match last {
			1 => "ok",
			2 => "error",
			_ => "idle",
		}
	}
}

impl Metrics {
	pub(crate) fn udp_totals(&self) -> UdpView {
		UdpView {
			active: self.shared.udp_active.load(Relaxed),
			rx: self.shared.udp_bytes[1].load(Relaxed),
			tx: self.shared.udp_bytes[0].load(Relaxed),
			packets_in: self.shared.udp_packets[1].load(Relaxed),
			packets_out: self.shared.udp_packets[0].load(Relaxed),
		}
	}
}

pub fn snapshot(net: &Network, cache: Option<&Cache>) -> Snapshot {
	let m = &net.metrics;
	let (total, active, errors, rx, tx, hits, misses) = m.totals();
	let (requests, proxied, failed) = m.dns_totals();
	Snapshot {
		totals: TrafficView {
			total,
			active,
			errors,
			rx,
			tx,
		},
		listeners: m.checkpoint().iter().map(|input| input.view()).collect(),
		upstreams: net
			.upstream_stats()
			.enumerate()
			.map(|(i, (kind, stats, pool))| {
				let ssh = pool.map(|p| p.snapshot());
				ExitView {
					name: net.upstream_name(i).to_owned(),
					kind: kind.to_owned(),
					status: stats.status(net.backoff_active(i), ssh.as_ref()).to_owned(),
					traffic: stats.view(),
					ssh,
				}
			})
			.collect(),
		dns: DnsView {
			requests,
			proxied,
			errors: failed,
		},
		cache: cache.map(|c| {
			let (files, bytes, pending) = c.stats();
			CacheView {
				files: files as u64,
				bytes,
				pending: pending as u64,
				hits,
				misses,
			}
		}),
		udp: m.udp_totals(),
	}
}
