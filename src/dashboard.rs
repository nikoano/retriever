mod history;

use crate::{
	cache::Cache,
	config::Tls,
	management::{Hub, Instance},
	net::{self, Network},
	proxy::{Reply, error},
};
use anyhow::{Result, ensure};
use axum::body::Body;
use base64::{Engine, engine::general_purpose::STANDARD};
pub(crate) use history::{RemoteHistory, rss};
pub use history::{Sample, Storage};
use hyper::{Method, Request, Response, StatusCode, header};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
	net::SocketAddr,
	sync::{Arc, LazyLock, Mutex, Weak},
	time::{Duration, Instant},
};
use tokio::time::{MissedTickBehavior, interval, timeout};
use tokio_util::task::AbortOnDropHandle;

static START: LazyLock<Instant> = LazyLock::new(Instant::now);

pub(crate) fn init_clock() {
	LazyLock::force(&START);
}

pub(crate) fn sampler(
	metrics: Arc<crate::metrics::Metrics>,
	storage: Arc<Storage>,
	duration: Duration,
) -> AbortOnDropHandle<()> {
	storage.sample(&metrics, rss(), duration);
	AbortOnDropHandle::new(tokio::spawn(async move {
		let mut tick = interval(Duration::from_secs(1));
		tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
		tick.tick().await;
		loop {
			tick.tick().await;
			storage.sample(&metrics, rss(), duration);
		}
	}))
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Config {
	pub listen: SocketAddr,
	#[serde(default)]
	pub tls: Tls,
	#[serde(default)]
	auth: Access,
	#[serde(default = "refresh", with = "awhile::serde")]
	refresh_interval: Duration,
	#[serde(default = "day", with = "awhile::serde")]
	history: Duration,
}

fn refresh() -> Duration {
	Duration::from_secs(5)
}
pub(crate) fn day() -> Duration {
	Duration::from_secs(86400)
}

#[derive(Clone, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Access {
	#[serde(default, deserialize_with = "supplied")]
	username: Option<String>,
	#[serde(default, deserialize_with = "supplied")]
	password: Option<String>,
}

fn supplied<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
	String::deserialize(d)
		.map(Some)
		.map_err(|_| serde::de::Error::custom("dashboard credentials must be strings"))
}

impl Config {
	pub(crate) fn password_required(&self) -> bool {
		self.auth.password.is_some()
	}
	pub fn validate(&self) -> Result<()> {
		ensure!(
			self.refresh_interval >= Duration::from_secs(1) && self.refresh_interval <= day(),
			"dashboard.refreshInterval must be 1s to 24h"
		);
		ensure!(
			self.history <= day()
				&& (self.history.is_zero() || self.history >= Duration::from_secs(1)),
			"dashboard.history must be 0s or 1s to 24h"
		);
		if let Some(user) = &self.auth.username {
			ensure!(
				!user.trim().is_empty()
					&& !user.contains(':')
					&& !user.chars().any(char::is_control),
				"invalid dashboard username"
			);
		}
		if let Some(pw) = &self.auth.password {
			ensure!(
				!pw.trim().is_empty() && !pw.chars().any(char::is_control),
				"invalid dashboard password"
			);
		}
		Ok(())
	}
}

impl Access {
	fn allows<B>(&self, req: &Request<B>) -> bool {
		if self.username.is_none() && self.password.is_none() {
			return true;
		}
		let mut auth = req.headers().get_all(header::AUTHORIZATION).iter();
		let Some((user, pw)) = auth
			.next()
			.and_then(|h| h.to_str().ok())
			.and_then(net::basic_pair)
		else {
			return false;
		};
		auth.next().is_none()
			&& self
				.username
				.as_ref()
				.is_none_or(|name| net::matches_secret(&user, name))
			&& match &self.password {
				Some(expected) => net::matches_secret(&pw, expected),
				None => pw.is_empty(),
			}
	}
}

struct Assets {
	html: String,
	policy: String,
}

static ASSETS: LazyLock<Assets> = LazyLock::new(|| {
	assets(
		include_str!("dashboard/app.js"),
		include_str!("dashboard/style.css"),
	)
});

fn assets(script: &str, style: &str) -> Assets {
	// HTML-парсер нормализует переводы строк до проверки CSP.
	let script = script.replace("\r\n", "\n");
	let style = style.replace("\r\n", "\n");
	let hash = |source: &str| STANDARD.encode(Sha256::digest(source.as_bytes()));
	Assets {
		html: include_str!("dashboard/index.html")
			.replace("@style@", &style)
			.replace("@script@", &script),
		policy: format!(
			"default-src 'none'; script-src 'sha256-{}'; style-src 'sha256-{}'; connect-src 'self'; img-src data:; base-uri 'none'; frame-ancestors 'none'; form-action 'none'",
			hash(&script),
			hash(&style)
		),
	}
}

// Значение берётся из статического списка и не заимствует строку из тела запроса.
type CertificateSource = &'static str;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Certificate {
	pub listener: String,
	#[serde(deserialize_with = "certificate_source")]
	pub source: CertificateSource,
	pub expires: Option<String>,
	pub days_left: Option<i64>,
}

fn certificate_source<'de, D: serde::Deserializer<'de>>(
	d: D,
) -> Result<CertificateSource, D::Error> {
	match String::deserialize(d)?.as_str() {
		"PEM" => Ok("PEM"),
		"ACME" => Ok("ACME"),
		"ACME staging" => Ok("ACME staging"),
		_ => Err(serde::de::Error::custom("unknown certificate source")),
	}
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Stats<'a> {
	refresh_ms: u64,
	history_secs: u64,
	#[serde(skip_serializing_if = "Option::is_none")]
	instances: Option<Vec<Instance>>,
	#[serde(skip_serializing_if = "Option::is_none")]
	instance: Option<&'a str>,
	current: Option<Sample>,
	#[serde(flatten)]
	details: Option<Details<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Details<'a> {
	version: &'a str,
	#[serde(skip_serializing_if = "Option::is_none")]
	available_update: Option<String>,
	#[serde(skip_serializing_if = "Option::is_none")]
	os: Option<&'a str>,
	#[serde(skip_serializing_if = "Option::is_none")]
	arch: Option<&'a str>,
	#[serde(skip_serializing_if = "Option::is_none")]
	partial: Option<bool>,
	uptime_secs: u64,
	temporary: bool,
	history: history::Series,
	certificates: &'a [Certificate],
	#[serde(flatten)]
	metrics: &'a crate::metrics::Snapshot,
}

fn selection(query: Option<&str>) -> Option<(u64, Option<String>)> {
	let mut range = None;
	let mut instance = None;
	let raw = query.unwrap_or_default();
	if !raw.is_empty() && raw.split('&').any(str::is_empty) {
		return None;
	}
	for (key, value) in url::form_urlencoded::parse(raw.as_bytes()) {
		match key.as_ref() {
			"range" if range.is_none() => {
				range = Some(match value.as_ref() {
					"1m" => 60,
					"5m" => 300,
					"1h" => 3600,
					"24h" => 86400,
					_ => return None,
				})
			}
			"instance" if instance.is_none() && !value.is_empty() => {
				instance = Some(value.into_owned())
			}
			_ => return None,
		}
	}
	Some((range.unwrap_or(300), instance))
}

pub struct Dashboard {
	cfg: Config,
	hub: Option<Arc<Hub>>,
	net: Arc<Network>,
	cache: Option<Weak<Cache>>,
	temporary: bool,
	certificates: Arc<Certificates>,
	_sampler: AbortOnDropHandle<()>,
}

#[derive(Default)]
pub(crate) struct Certificates {
	data: Arc<Mutex<Vec<Certificate>>>,
	_reader: Option<AbortOnDropHandle<()>>,
}

impl Certificates {
	pub(crate) fn watch(certs: Vec<(String, Tls)>) -> Self {
		// Только безопасные поля попадают в снимок. Файлы читаются раз в минуту
		// независимо от частоты опроса или числа посетителей страницы.
		let certificates = Arc::new(Mutex::new(Vec::new()));
		let reader = if certs.is_empty() {
			None
		} else {
			let saved = certificates.clone();
			Some(AbortOnDropHandle::new(tokio::spawn(async move {
				loop {
					let mut result = Vec::new();
					for (listener, tls) in &certs {
						let source = match tls {
							Tls::Off => continue,
							Tls::Manual { .. } => "PEM",
							Tls::Auto { staging: true, .. } => "ACME staging",
							Tls::Auto { .. } => "ACME",
						};
						let (expires, days_left) =
							match timeout(Duration::from_secs(2), crate::telegram::expiration(tls))
								.await
							{
								Ok(Ok((date, left))) => (Some(date), Some(left.div_euclid(86400))),
								_ => (None, None),
							};
						result.push(Certificate {
							listener: listener.clone(),
							source,
							expires,
							days_left,
						});
					}
					*saved.lock().unwrap() = result;
					tokio::time::sleep(Duration::from_secs(60)).await;
				}
			})))
		};
		Self {
			data: certificates,
			_reader: reader,
		}
	}

	pub(crate) fn snapshot(&self) -> Vec<Certificate> {
		self.data.lock().unwrap().clone()
	}
}

impl Dashboard {
	pub(crate) fn new(
		cfg: Config,
		net: Arc<Network>,
		cache: Option<Arc<Cache>>,
		temporary: bool,
		certificates: Arc<Certificates>,
	) -> Self {
		let sampler = sampler(
			net.metrics.clone(),
			net.metrics.dashboard_history.clone(),
			cfg.history,
		);
		Self {
			cfg,
			hub: None,
			net,
			cache: cache.as_ref().map(Arc::downgrade),
			temporary,
			certificates,
			_sampler: sampler,
		}
	}
	pub(crate) fn with_hub(mut self, hub: Option<Arc<Hub>>) -> Self {
		self.hub = hub;
		self
	}

	pub async fn serve<B>(&self, req: &Request<B>) -> Reply {
		let mut res = self.response(req);
		let h = res.headers_mut();
		h.insert(
			header::CACHE_CONTROL,
			header::HeaderValue::from_static("private, no-store"),
		);
		h.insert(
			header::X_CONTENT_TYPE_OPTIONS,
			header::HeaderValue::from_static("nosniff"),
		);
		h.insert(
			header::REFERRER_POLICY,
			header::HeaderValue::from_static("no-referrer"),
		);
		h.insert(
			header::X_FRAME_OPTIONS,
			header::HeaderValue::from_static("DENY"),
		);
		if req.method() == Method::HEAD {
			*res.body_mut() = Body::empty();
		}
		res
	}
	fn response<B>(&self, req: &Request<B>) -> Reply {
		if req.uri().authority().is_some()
			|| !matches!(req.uri().path(), "/" | "/stats" | "/stats.json")
		{
			return error(StatusCode::NOT_FOUND);
		}
		if !matches!(*req.method(), Method::GET | Method::HEAD) {
			let mut res = error(StatusCode::METHOD_NOT_ALLOWED);
			res.headers_mut()
				.insert(header::ALLOW, header::HeaderValue::from_static("GET, HEAD"));
			return res;
		}
		if !self.cfg.auth.allows(req) {
			let mut res = error(StatusCode::UNAUTHORIZED);
			res.headers_mut().insert(
				header::WWW_AUTHENTICATE,
				header::HeaderValue::from_static(
					"Basic realm=\"Retriever dashboard\", charset=\"UTF-8\"",
				),
			);
			return res;
		}
		match req.uri().path() {
			"/" => Response::builder()
				.status(StatusCode::FOUND)
				.header(header::LOCATION, "/stats")
				.body(Body::empty())
				.unwrap(),
			"/stats" => Response::builder()
				.header(header::CONTENT_TYPE, "text/html; charset=utf-8")
				.header(header::CONTENT_SECURITY_POLICY, ASSETS.policy.as_str())
				.header(header::CONTENT_LENGTH, ASSETS.html.len())
				.body(Body::from(ASSETS.html.as_bytes()))
				.unwrap(),
			_ => self.json(req.uri().query()),
		}
	}
	fn json(&self, query: Option<&str>) -> Reply {
		let source = Source {
			net: &self.net,
			hub: self.hub.as_ref(),
			cache: self.cache.as_ref(),
			temporary: self.temporary,
			certificates: &self.certificates,
			storage: &self.net.metrics.dashboard_history,
			history: self.cfg.history,
			interval: self.cfg.refresh_interval,
		};
		let json = match source.json(query) {
			Ok(data) => data,
			Err(status) => return error(status),
		};
		Response::builder()
			.header(header::CONTENT_TYPE, "application/json")
			.header(header::CONTENT_LENGTH, json.len())
			.body(Body::from(json))
			.unwrap()
	}
}

pub(crate) struct Source<'a> {
	pub net: &'a Network,
	pub hub: Option<&'a Arc<Hub>>,
	pub cache: Option<&'a Weak<Cache>>,
	pub temporary: bool,
	pub certificates: &'a Certificates,
	pub storage: &'a Storage,
	pub history: Duration,
	pub interval: Duration,
}

impl Source<'_> {
	pub(crate) fn json(&self, query: Option<&str>) -> Result<String, StatusCode> {
		let Some((requested, name)) = selection(query) else {
			return Err(StatusCode::BAD_REQUEST);
		};
		let range_secs = requested.min(self.history.as_secs());
		let instances = self.hub.as_ref().map(|hub| hub.instances());
		let mut stats = Stats {
			refresh_ms: self.interval.as_millis() as u64,
			history_secs: self.history.as_secs(),
			instances,
			instance: name.as_deref(),
			current: None,
			details: None,
		};

		let remote;
		let metrics;
		let certificates;
		if let Some(name) = name.as_deref() {
			let Some(hub) = self.hub.as_ref() else {
				return Err(StatusCode::NOT_FOUND);
			};
			if !stats
				.instances
				.as_ref()
				.is_some_and(|list| list.iter().any(|i| i.name == name))
			{
				return Err(StatusCode::NOT_FOUND);
			}
			// До первого отчёта известны только состояние и имя агента.
			// Локальные показатели Hub не должны попадать в этот ответ.
			if let Some((report, samples)) = hub.details(name, range_secs) {
				remote = report;
				stats.current = Some(remote.current);
				stats.details = Some(Details {
					version: &remote.version,
					available_update: None,
					os: Some(&remote.os),
					arch: Some(&remote.arch),
					partial: Some(remote.partial),
					uptime_secs: remote.uptime_secs,
					temporary: remote.temporary,
					history: history::Series {
						range_secs,
						step_secs: RemoteHistory::step(range_secs),
						samples: if range_secs == 0 { Vec::new() } else { samples },
					},
					certificates: &remote.certificates,
					metrics: &remote.metrics,
				});
			}
		} else {
			let (current, history) = self.storage.get(
				history::window_for(requested),
				Duration::from_secs(range_secs),
			);
			metrics =
				crate::metrics::snapshot(self.net, self.cache.and_then(Weak::upgrade).as_deref());
			certificates = self.certificates.snapshot();
			stats.current = Some(current);
			stats.details = Some(Details {
				version: env!("CARGO_PKG_VERSION"),
				available_update: self.net.metrics.available_update.lock().unwrap().clone(),
				os: self.hub.as_ref().map(|_| std::env::consts::OS),
				arch: self.hub.as_ref().map(|_| std::env::consts::ARCH),
				partial: None,
				uptime_secs: START.elapsed().as_secs(),
				temporary: self.temporary,
				history,
				certificates: &certificates,
				metrics: &metrics,
			});
		}
		serde_json::to_string(&stats).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn crlf_assets_match_the_html_used_for_csp() {
		let lf = assets("one\ntwo\n", "a{}\nb{}");
		let windows = assets("one\r\ntwo\r\n", "a{}\r\nb{}");
		assert_eq!(lf.html, windows.html);
		assert_eq!(lf.policy, windows.policy);
		assert!(lf.html.contains("<script>one\ntwo\n</script>"));
	}

	#[test]
	fn dashboard_selects_only_one_range_and_one_instance() {
		assert_eq!(selection(None), Some((300, None)));
		assert_eq!(
			selection(Some("instance=node-a&range=24h")),
			Some((86400, Some("node-a".into())))
		);
		assert_eq!(
			selection(Some("range=1m&instance=node%2Da")),
			Some((60, Some("node-a".into())))
		);
		for query in [
			"instance=",
			"range=",
			"range=1m&range=5m",
			"instance=a&instance=b",
			"instance=a&%69nstance=b",
			"token=secret",
			"range=5m&&instance=a",
		] {
			assert_eq!(selection(Some(query)), None, "{query}");
		}
	}

	#[tokio::test]
	async fn hub_selection_keeps_dashboard_auth_and_history_limits() -> Result<()> {
		let hub = Hub::fixture(&["client"]);
		let report = crate::management::Report {
			version: "fixture".into(),
			partial: true,
			..Default::default()
		};
		hub.update("client", report);
		let cfg: Config =
			noyalib::from_str("listen: 127.0.0.1:9091\nhistory: 0s\nauth: {password: fixture}\n")?;
		let net = Network::new(vec![], true, true, false, &Default::default())?;
		*net.metrics.available_update.lock().unwrap() = Some("2.0.0".into());
		let dashboard = Dashboard::new(cfg, net, None, false, Arc::default()).with_hub(Some(hub));
		let local = dashboard.json(None);
		let body = axum::body::to_bytes(local.into_body(), 65536).await?;
		assert_eq!(
			serde_json::from_slice::<serde_json::Value>(&body)?["availableUpdate"],
			"2.0.0"
		);
		let endpoint = "/stats.json?instance=client&range=24h";
		for uri in [
			endpoint,
			"/stats.json?instance=unknown",
			"/stats.json?instance=",
		] {
			assert_eq!(
				dashboard.serve(&Request::get(uri).body(())?).await.status(),
				StatusCode::UNAUTHORIZED
			);
		}
		for method in [Method::HEAD, Method::GET] {
			let req = Request::builder()
				.method(method.clone())
				.uri(endpoint)
				.header(
					header::AUTHORIZATION,
					format!("Basic {}", STANDARD.encode("reader:fixture")),
				)
				.body(())?;
			let res = dashboard.serve(&req).await;
			assert_eq!(res.status(), StatusCode::OK);
			let bytes = axum::body::to_bytes(res.into_body(), 65536).await?;
			if method == Method::HEAD {
				assert!(bytes.is_empty());
				continue;
			}
			let data: serde_json::Value = serde_json::from_slice(&bytes)?;
			assert_eq!(data["instance"], "client");
			assert!(data.get("availableUpdate").is_none());
			assert_eq!(data["version"], "fixture");
			assert_eq!(data["partial"], true);
			assert_eq!(data["historySecs"], 0);
			assert_eq!(data["history"]["rangeSecs"], 0);
			assert!(data["history"]["samples"].as_array().unwrap().is_empty());
			assert!(data.get("bootId").is_none());
		}
		Ok(())
	}

	#[test]
	fn incoming_certificates_only_accept_known_sources() {
		for source in ["PEM", "ACME staging", "ACME"] {
			let raw = serde_json::json!({"listener":"proxy","source":source});
			assert_eq!(
				serde_json::from_value::<Certificate>(raw).unwrap().source,
				source
			);
		}
		for bad in [
			serde_json::json!({"listener":"proxy","source":"bad"}),
			serde_json::json!({"listener":"proxy","source":"PEM","secret":"no"}),
		] {
			assert!(serde_json::from_value::<Certificate>(bad).is_err());
		}
	}
}
