mod queue;

use super::*;
use crate::{
	dashboard::RemoteHistory,
	proxy::{Reply, error},
};
use axum::body::{Body, to_bytes};
use hyper::{Method, Request, Response, StatusCode, body::Incoming, header};
use queue::Queue;
use sha2::{Digest, Sha256};
use std::{
	collections::VecDeque,
	sync::{Arc, Mutex},
	time::{SystemTime, UNIX_EPOCH},
};
use subtle::ConstantTimeEq;
use tokio::{
	sync::Semaphore,
	time::{Instant, timeout},
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Instance {
	pub name: String,
	pub state: &'static str,
	pub last_seen_secs: Option<u64>,
	pub version: Option<String>,
	pub os: Option<String>,
	pub rx: u64,
	pub tx: u64,
	pub active: u64,
	pub errors: u64,
}

#[derive(Default)]
struct Record {
	latest: Option<(Instant, Arc<Report>)>,
	history: RemoteHistory,
	retired: VecDeque<String>,
}

impl Record {
	fn update(&mut self, mut report: Report) -> bool {
		if let Some((_, last)) = &self.latest {
			if report.boot_id == last.boot_id {
				if report.sequence <= last.sequence || last.stopped {
					return false;
				}
			} else {
				if self.retired.contains(&report.boot_id) {
					return false;
				}
				if self.retired.len() >= 8 {
					self.retired.pop_front();
				}
				self.retired.push_back(last.boot_id.clone());
				self.history = RemoteHistory::default();
			}
		}
		report.current.at_ms = SystemTime::now()
			.duration_since(UNIX_EPOCH)
			.unwrap_or_default()
			.as_millis() as u64;
		self.history.insert(report.current);
		self.latest = Some((Instant::now(), Arc::new(report)));
		true
	}

	fn summary(&self, name: &str) -> Instance {
		let (report, age) = match &self.latest {
			Some((time, r)) => (Some(r), Some(time.elapsed().as_secs())),
			None => (None, None),
		};
		let state = match report.zip(age) {
			None => "never",
			Some((r, age)) if r.stopped || (!r.passive && age >= 3 * r.interval_secs) => "offline",
			Some((r, age)) if age >= 2 * r.interval_secs => "stale",
			Some((r, _)) if r.idle => "idle",
			_ => "online",
		};
		let totals = report.map(|r| &r.metrics.totals);
		Instance {
			name: name.into(),
			state,
			last_seen_secs: age,
			version: report.map(|r| r.version.clone()),
			os: report.map(|r| r.os.clone()),
			rx: totals.map_or(0, |t| t.rx),
			tx: totals.map_or(0, |t| t.tx),
			active: totals.map_or(0, |t| t.active),
			errors: totals.map_or(0, |t| t.errors),
		}
	}
}

struct Slot {
	name: String,
	token: [u8; 32],
	record: Arc<Mutex<Record>>,
	// При смене конфигурации Hub переносится история, но не права и не заявки.
	queue: Mutex<Queue>,
}

struct Grant {
	token: [u8; 32],
	body: bytes::Bytes,
}

pub struct Hub {
	readers: Vec<Grant>,
	slots: Vec<Slot>,
	receivers: Semaphore,
}

fn accepted() -> Reply {
	Response::builder()
		.status(StatusCode::NO_CONTENT)
		.body(Body::empty())
		.unwrap()
}

impl Hub {
	pub(crate) fn new(cfg: &HubConfig, previous: Option<&Self>) -> Arc<Self> {
		let slots = cfg
			.clients
			.iter()
			.map(|client| {
				let token: [u8; 32] = Sha256::digest(client.token.as_bytes()).into();
				let record = previous
					.and_then(|h| {
						h.slots
							.iter()
							.find(|s| s.name == client.name && s.token == token)
					})
					.map(|s| s.record.clone())
					.unwrap_or_default();
				Slot {
					name: client.name.clone(),
					token,
					record,
					queue: Mutex::default(),
				}
			})
			.collect();
		// Права вычисляются заново при каждой загрузке, в том числе при том же токене.
		let readers = cfg
			.readers
			.iter()
			.map(|r| {
				let services = cfg
					.services
					.iter()
					.filter(|s| r.services.contains(&s.name))
					.cloned()
					.collect();
				let body = serde_json::to_vec(&catalog::Catalog { services })
					.expect("service catalog contains only strings");
				Grant {
					token: Sha256::digest(r.token.as_bytes()).into(),
					body: body.into(),
				}
			})
			.collect();
		Arc::new(Self {
			readers,
			slots,
			receivers: Semaphore::new(16),
		})
	}
	pub(crate) fn instances(&self) -> Vec<Instance> {
		self.slots
			.iter()
			.map(|s| s.record.lock().unwrap().summary(&s.name))
			.collect()
	}
	pub(crate) fn details(
		&self,
		name: &str,
		range_secs: u64,
	) -> Option<(Arc<Report>, Vec<Sample>)> {
		let slot = self.slots.iter().find(|s| s.name == name)?;
		let record = slot.record.lock().unwrap();
		Some((
			record.latest.as_ref()?.1.clone(),
			record.history.samples(range_secs),
		))
	}
	fn token(req: &Request<Incoming>) -> Option<[u8; 32]> {
		let mut values = req.headers().get_all(header::AUTHORIZATION).iter();
		let (scheme, token) = values.next()?.to_str().ok()?.split_once(' ')?;
		if values.next().is_some() || !scheme.eq_ignore_ascii_case("bearer") || !valid_token(token)
		{
			return None;
		}
		Some(Sha256::digest(token.as_bytes()).into())
	}

	fn unauthorized() -> Reply {
		let mut reply = error(StatusCode::UNAUTHORIZED);
		reply.headers_mut().insert(
			header::WWW_AUTHENTICATE,
			header::HeaderValue::from_static("Bearer"),
		);
		reply
	}

	pub(crate) async fn serve(&self, req: Request<Incoming>) -> Reply {
		let mut result = self.receive(req).await;
		result.headers_mut().insert(
			header::CACHE_CONTROL,
			header::HeaderValue::from_static("no-store"),
		);
		result
	}

	async fn receive(&self, req: Request<Incoming>) -> Reply {
		if req.uri().authority().is_some() || req.uri().query().is_some() {
			return error(StatusCode::NOT_FOUND);
		}
		if req.uri().path() == catalog::PATH && !self.readers.is_empty() {
			if req.method() != Method::GET {
				return error(StatusCode::METHOD_NOT_ALLOWED);
			}
			let Some(grant) = Self::token(&req).and_then(|hash| {
				self.readers
					.iter()
					.find(|r| bool::from(r.token.ct_eq(&hash)))
			}) else {
				return Self::unauthorized();
			};
			return Response::builder()
				.header(header::CONTENT_TYPE, "application/json")
				.body(Body::from(grant.body.clone()))
				.unwrap();
		}
		let control = match req.uri().path() {
			REPORT_PATH => false,
			CONTROL_PATH => true,
			_ => return error(StatusCode::NOT_FOUND),
		};
		let probe = control && req.method() == Method::HEAD;
		if !probe && req.method() != Method::POST {
			return error(StatusCode::METHOD_NOT_ALLOWED);
		}
		let Some(slot) = Self::token(&req)
			.and_then(|hash| self.slots.iter().find(|s| bool::from(s.token.ct_eq(&hash))))
		else {
			return Self::unauthorized();
		};
		if probe {
			return accepted();
		}
		let Some(mime) = req
			.headers()
			.get(header::CONTENT_TYPE)
			.and_then(|v| v.to_str().ok())
		else {
			return error(StatusCode::UNSUPPORTED_MEDIA_TYPE);
		};
		if !mime
			.split(';')
			.next()
			.unwrap_or("")
			.trim()
			.eq_ignore_ascii_case("application/json")
			|| req.headers().contains_key(header::CONTENT_ENCODING)
		{
			return error(StatusCode::UNSUPPORTED_MEDIA_TYPE);
		}
		let Ok(_permit) = self.receivers.try_acquire() else {
			return error(StatusCode::TOO_MANY_REQUESTS);
		};
		let bytes = match timeout(
			Duration::from_secs(10),
			to_bytes(Body::new(req.into_body()), MAX_BODY),
		)
		.await
		{
			Ok(Ok(b)) => b,
			Ok(Err(_)) => return error(StatusCode::PAYLOAD_TOO_LARGE),
			Err(_) => return error(StatusCode::REQUEST_TIMEOUT),
		};
		if control {
			return slot.control(&bytes);
		}
		let Ok(report) = serde_json::from_slice::<Report>(&bytes) else {
			return error(StatusCode::BAD_REQUEST);
		};
		if !report.valid() {
			return error(StatusCode::UNPROCESSABLE_ENTITY);
		}
		if !slot.record.lock().unwrap().update(report) {
			return error(StatusCode::CONFLICT);
		}
		accepted()
	}

	#[cfg(test)]
	pub(crate) fn fixture(names: &[&str]) -> Arc<Self> {
		Self::new(
			&HubConfig {
				listen: "127.0.0.1:9200".parse().unwrap(),
				tls: Tls::Off,
				services: vec![],
				readers: vec![],
				clients: names
					.iter()
					.map(|s| Client {
						name: (*s).into(),
						token: format!("test-only-token-{s}"),
					})
					.collect(),
			},
			None,
		)
	}
	#[cfg(test)]
	pub(crate) fn update(&self, name: &str, report: Report) {
		let slot = self.slots.iter().find(|s| s.name == name).unwrap();
		assert!(slot.record.lock().unwrap().update(report));
	}
}

#[test]
fn missed_heartbeats_do_not_report_sleeping_pools_as_offline() {
	let mut saved = Record::default();
	for (age, passive, want) in [
		(0, false, "online"),
		(120, false, "stale"),
		(180, false, "offline"),
		(7200, true, "stale"),
	] {
		let report = Report {
			passive,
			..Report::default()
		};
		saved.latest = Some((Instant::now() - Duration::from_secs(age), Arc::new(report)));
		assert_eq!(saved.summary("test").state, want);
	}
}
