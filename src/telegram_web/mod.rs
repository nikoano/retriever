// Telegram WEB v1, HTTPS и HTTPS с независимыми потоками. Сессия объединяет несколько TCP-потоков.
// https://github.com/telegramdesktop/tproxy-server/blob/master/PROTOCOL.md
mod dc;
mod session;
mod streams;

use crate::{
	config::Tls,
	net::{Network, matches_secret},
	proxy::{self, App, Reply, Site},
	smart_dns::rules,
};
use anyhow::{Context, Result, ensure};
use axum::body::{Body, to_bytes};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use bytes::Bytes;
use hyper::{Method, Request, Response, StatusCode, Version, header};
use ring::hmac;
use serde::Deserialize;
use session::Session;
use std::{
	collections::HashMap,
	net::SocketAddr,
	sync::{Arc, Mutex},
	time::Duration,
};
use tokio::time::{Instant, timeout};
use zeroize::Zeroizing;

const HELLO: &[u8] = &[0x10, 0, 0, 0, 0, 0, 0, 1, 1];
const WELCOME: &[u8] = &[0x11, 0, 0, 0, 0, 0, 0, 0];
const BOOTSTRAP_TTL: Duration = Duration::from_secs(120);
const IDLE: Duration = Duration::from_secs(120);
pub const MAX_STREAMS: usize = 128;

#[derive(Clone, Copy, Default, Deserialize, Hash, PartialEq, Eq)]
enum Carrier {
	#[serde(rename = "https")]
	Https,
	#[default]
	#[serde(rename = "https-lanes")]
	Lanes,
}

impl Carrier {
	fn name(self) -> &'static str {
		match self {
			Self::Https => "https",
			Self::Lanes => "https-lanes",
		}
	}
}

#[derive(Clone, Copy, Deserialize, Hash)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Limits {
	max_sessions: u16,
	max_pending_bootstraps: u16,
	max_streams: u16,
	max_opens_per_second: u16,
}

impl Default for Limits {
	fn default() -> Self {
		Self {
			max_sessions: 16,
			max_pending_bootstraps: 128,
			max_streams: 32,
			max_opens_per_second: 32,
		}
	}
}

pub fn telegram_web_limits() -> [(&'static str, u16); 4] {
	let v = Limits::default();
	[
		("maxSessions", v.max_sessions),
		("maxStreams", v.max_streams),
		("maxPendingBootstraps", v.max_pending_bootstraps),
		("maxOpensPerSecond", v.max_opens_per_second),
	]
}

#[derive(Deserialize, Hash)]
#[serde(deny_unknown_fields)]
pub struct Config {
	pub listen: SocketAddr,
	pub tls: Tls,
	pub site: Site,
	domain: String,
	#[serde(default)]
	carrier: Carrier,
	#[serde(default)]
	limits: Limits,
	#[serde(deserialize_with = "dd_secret")]
	secret: [u8; 16],
}

fn decode_secret(value: &str) -> Option<[u8; 16]> {
	let hex = value.strip_prefix("dd")?;
	let mut secret = [0; 16];
	if hex.len() != 32 {
		return None;
	}
	base16ct::mixed::decode(hex.as_bytes(), &mut secret).ok()?;
	Some(secret)
}

pub fn valid_telegram_web_secret(value: &str) -> bool {
	decode_secret(value).is_some()
}

fn dd_secret<'de, D: serde::Deserializer<'de>>(d: D) -> Result<[u8; 16], D::Error> {
	let value = String::deserialize(d)?;
	decode_secret(&value).ok_or_else(|| {
		serde::de::Error::custom("telegramWeb.secret requires dd followed by 32 hex digits")
	})
}

pub(crate) fn format_secret(secret: &[u8; 16]) -> Zeroizing<String> {
	let mut dd = Zeroizing::new([0xdd; 17]);
	dd[1..].copy_from_slice(secret);
	Zeroizing::new(base16ct::lower::encode_string(dd.as_slice()))
}

impl Config {
	pub(crate) fn link(&self) -> Zeroizing<String> {
		Zeroizing::new(format!(
			"tg://webproxy?server={}&secret={}",
			self.domain,
			format_secret(&self.secret).as_str()
		))
	}

	pub(crate) fn prepare(&mut self) -> Result<()> {
		let limits = self.limits;
		ensure!(
			limits.max_sessions > 0
				&& limits.max_pending_bootstraps > 0
				&& limits.max_opens_per_second > 0
				&& (1..=MAX_STREAMS).contains(&usize::from(limits.max_streams)),
			"telegramWeb limits must be positive, maxStreams cannot exceed {MAX_STREAMS}"
		);
		self.domain = rules::normalize(&self.domain).context("invalid telegramWeb.domain")?;
		ensure!(!matches!(self.tls, Tls::Off), "telegramWeb requires TLS");
		if let Tls::Auto { domain, .. } = &mut self.tls {
			ensure!(
				domain.is_empty() || *domain == self.domain,
				"ACME domain must match telegramWeb.domain"
			);
			domain.clone_from(&self.domain);
		}
		Ok(())
	}
}

fn capability(domain: &str, secret: &[u8; 16]) -> String {
	// Префикс dd входит в ключ WEB, для самого MTProxy нужны только 16 байт.
	let mut key = [0xdd; 17];
	key[1..].copy_from_slice(secret);
	let tag = hmac::sign(
		&hmac::Key::new(hmac::HMAC_SHA256, &key),
		format!("tdesktop-web-proxy-bridge-v1\n{domain}").as_bytes(),
	);
	URL_SAFE_NO_PAD.encode(tag.as_ref())
}

#[derive(Default)]
struct Registry {
	pending: HashMap<String, Instant>,
	// Повтор HELLO может получить только прежний идентификатор. Завершённые
	// обмены вытесняются первыми и никогда не возвращаются в pending.
	exchanged: HashMap<String, (Instant, String)>,
	sessions: HashMap<String, (Instant, Arc<Session>)>,
}

impl Registry {
	fn expire(&mut self) {
		self.pending.retain(|_, t| t.elapsed() < BOOTSTRAP_TTL);
		self.exchanged
			.retain(|_, (t, _)| t.elapsed() < BOOTSTRAP_TTL);
		self.sessions.retain(|_, (last, session)| {
			if last.elapsed() >= IDLE {
				session.close();
				return false;
			}
			true
		});
	}

	fn remove(&mut self, token: &str) {
		if let Some((_, session)) = self.sessions.remove(token) {
			session.close();
		}
	}
}

pub struct Server {
	domain: String,
	secret: [u8; 16],
	bridge: String,
	site: Site,
	carrier: Carrier,
	limits: Limits,
	state: Arc<Mutex<Registry>>,
}

pub(crate) async fn listen(cfg: Config, net: Arc<Network>) -> Result<()> {
	let state = Arc::new(Mutex::new(Registry::default()));
	let registry = state.clone();
	let stop = net.shutdown.stop.clone();
	net.shutdown.spawn(async move {
		loop {
			tokio::select! {
				_ = stop.cancelled() => {
					let mut state = registry.lock().unwrap();
					for (_, (_, session)) in state.sessions.drain() {
						session.close();
					}
					state.pending.clear();
					state.exchanged.clear();
					break;
				},
				_ = tokio::time::sleep(Duration::from_secs(15)) => registry.lock().unwrap().expire(),
			}
		}
	});
	let server = Server {
		bridge: capability(&cfg.domain, &cfg.secret),
		secret: cfg.secret,
		domain: cfg.domain,
		site: cfg.site,
		carrier: cfg.carrier,
		limits: cfg.limits,
		state,
	};
	let accept = proxy::Accept::new(&cfg.tls)?.with_alpn(&[b"h2", b"http/1.1"]);
	proxy::listener_with_accept(cfg.listen, accept, App::TelegramWeb(Box::new(server)), net).await
}

fn response(code: StatusCode) -> axum::http::response::Builder {
	Response::builder()
		.status(code)
		.header(header::CACHE_CONTROL, "no-store")
		.header(header::REFERRER_POLICY, "no-referrer")
		.header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
}

fn missing() -> Reply {
	response(StatusCode::NOT_FOUND).body(Body::empty()).unwrap()
}

fn retry() -> Reply {
	response(StatusCode::SERVICE_UNAVAILABLE)
		.header(header::RETRY_AFTER, "1")
		.body(Body::empty())
		.unwrap()
}

fn token() -> Result<String> {
	Ok(URL_SAFE_NO_PAD.encode(*crate::credentials::random::<32>()?))
}

fn one<'a>(headers: &'a header::HeaderMap, key: &str) -> Option<&'a str> {
	let mut values = headers.get_all(key).iter();
	let value = values.next()?.to_str().ok()?;
	values.next().is_none().then_some(value)
}

fn number(headers: &header::HeaderMap, key: &str) -> Option<u64> {
	let value = one(headers, key)?;
	let n: u64 = value.parse().ok()?;
	(n.to_string() == value).then_some(n)
}

async fn read(body: Body, limit: usize) -> Option<Bytes> {
	timeout(Duration::from_secs(15), to_bytes(body, limit))
		.await
		.ok()?
		.ok()
}

impl Server {
	fn page(&self) -> Result<Reply> {
		let bootstrap = token()?;
		let nonce = token()?;
		{
			let mut registry = self.state.lock().unwrap();
			registry.expire();
			if registry.pending.len() >= usize::from(self.limits.max_pending_bootstraps) {
				return Ok(retry());
			}
			registry.pending.insert(bootstrap.clone(), Instant::now());
		}
		let html = include_str!("bridge.html")
			.replace("__BOOTSTRAP__", &bootstrap)
			.replace("__NONCE__", &nonce);
		let permissions = "camera=(), microphone=(), geolocation=(), display-capture=(), autoplay=(), \
            payment=(), usb=(), clipboard-read=(), clipboard-write=(), accelerometer=(), \
            gyroscope=(), magnetometer=(), screen-wake-lock=(), serial=(), hid=()";
		let policy = format!(
			"default-src 'none'; script-src 'nonce-{nonce}'; connect-src 'self'; \
            base-uri 'none'; frame-ancestors 'none'; form-action 'none'; sandbox allow-same-origin allow-scripts"
		);
		Ok(response(StatusCode::OK)
			.header(header::CONTENT_TYPE, "text/html; charset=utf-8")
			.header("x-dns-prefetch-control", "off")
			.header("permissions-policy", permissions)
			.header(header::CONTENT_SECURITY_POLICY, policy)
			.body(Body::from(html))?)
	}

	fn create(&self, bearer: &str, net: Arc<Network>, version: Version) -> Result<Reply> {
		let mut state = self.state.lock().unwrap();
		state.expire();
		let limit = usize::from(self.limits.max_sessions);
		let (id, mode) = if let Some((_, id)) = state.exchanged.get(bearer) {
			let Some((_, session)) = state.sessions.get(id) else {
				return Ok(missing());
			};
			(id.clone(), session.mode)
		} else {
			let Some(&issued) = state.pending.get(bearer) else {
				return Ok(missing());
			};
			if state.sessions.len() >= limit {
				return Ok(retry());
			}
			if state.exchanged.len() >= limit {
				let Registry {
					sessions,
					exchanged,
					..
				} = &mut *state;
				exchanged.retain(|_, (_, id)| sessions.contains_key(id));
			}
			// В HTTP/1.1 долгие запросы /down могут занять все сокеты WebView.
			let mode = if version == Version::HTTP_2 {
				self.carrier
			} else {
				Carrier::Https
			};
			let id = token()?;
			let session = Arc::new(Session::new(net, self.secret, mode, self.limits));
			state.sessions.insert(id.clone(), (Instant::now(), session));
			state.pending.remove(bearer);
			state
				.exchanged
				.insert(bearer.to_owned(), (issued, id.clone()));
			(id, mode)
		};
		Ok(response(StatusCode::OK)
			.header(header::CONTENT_TYPE, "application/octet-stream")
			.header("x-session-token", id)
			.header("x-down-cursor", "0")
			.header("x-carrier-mode", mode.name())
			.body(Body::from(WELCOME))?)
	}

	pub(crate) async fn serve(
		&self,
		req: Request<hyper::body::Incoming>,
		net: Arc<Network>,
	) -> Result<Reply> {
		let (parts, body) = req.into_parts();
		let headers = &parts.headers;
		let authority = parts.uri.authority().map(|a| a.as_str());
		let host = one(headers, "host");
		let matches = |value: &str| {
			value
				.strip_suffix(":443")
				.unwrap_or(value)
				.eq_ignore_ascii_case(&self.domain)
		};
		if headers.contains_key(header::HOST) && host.is_none()
			|| !authority.or(host).is_some_and(matches)
			|| host.is_some_and(|v| !matches(v))
			|| parts
				.uri
				.scheme_str()
				.is_some_and(|scheme| scheme != "https")
		{
			return Ok(missing());
		}
		let path = parts.uri.path();
		if let Some(query) = parts.uri.query()
			&& query.split('&').any(|entry| {
				entry
					.strip_prefix("bridge=")
					.is_some_and(|key| matches_secret(&self.bridge, key))
			}) {
			if parts.method != Method::GET || path != "/" || query.contains('&') {
				return Ok(missing());
			}
			return self.page();
		}
		let bearer = one(headers, "authorization").and_then(|v| v.strip_prefix("Bearer "));
		let Some(bearer) = bearer.filter(|id| {
			let state = self.state.lock().unwrap();
			state.pending.contains_key(*id)
				|| state.exchanged.contains_key(*id)
				|| state.sessions.contains_key(*id)
		}) else {
			return self.site.serve(&parts.method, path).await;
		};
		if parts.uri.query().is_some()
			|| headers.contains_key(header::COOKIE)
			|| (parts.method == Method::POST
				&& one(headers, "content-type") != Some("application/octet-stream"))
		{
			return Ok(missing());
		}
		let body = Body::new(body);
		if path == "/api/v1/session" && parts.method == Method::POST {
			if read(body, 64).await.as_deref() != Some(HELLO) {
				return Ok(missing());
			}
			return self.create(bearer, net, parts.version);
		}
		let session = {
			let mut registry = self.state.lock().unwrap();
			let Some((last, session)) = registry.sessions.get_mut(bearer) else {
				return Ok(missing());
			};
			if last.elapsed() >= IDLE {
				registry.remove(bearer);
				return Ok(missing());
			}
			*last = Instant::now();
			session.clone()
		};
		let lane = match session.mode {
			Carrier::Lanes if matches!(path, "/api/v1/up" | "/api/v1/down") => {
				let Some(id) = number(headers, "x-lane-id").filter(|id| *id <= 0xffffff) else {
					return Ok(missing());
				};
				Some(id as u32)
			}
			_ if headers.contains_key("x-lane-id") => return Ok(missing()),
			_ => None,
		};
		match (parts.method, path) {
			(Method::DELETE, "/api/v1/session") => {
				if read(body, 0).await.is_none() {
					return Ok(missing());
				}
				self.state.lock().unwrap().remove(bearer);
				Ok(response(StatusCode::NO_CONTENT).body(Body::empty())?)
			}
			(Method::POST, "/api/v1/up") => {
				let Some(seq) = number(headers, "x-up-seq") else {
					return Ok(missing());
				};
				match session.up(lane, seq, body).await {
					Ok(reply) => Ok(reply),
					Err(_) => {
						self.state.lock().unwrap().remove(bearer);
						Ok(missing())
					}
				}
			}
			(Method::POST, "/api/v1/down") => {
				let Some(cursor) = number(headers, "x-down-cursor") else {
					return Ok(missing());
				};
				if read(body, 0).await.is_none() {
					return Ok(missing());
				}
				session.down(lane, cursor).await
			}
			_ => Ok(missing()),
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn validate_listener_and_track_secret_change() -> Result<()> {
		let yaml = "listeners:
- name: tg
  type: telegramWeb
  listen: 127.0.0.1:443
  domain: Proxy.Example.com
  secret: dd000102030405060708090a0b0c0d0e0f
  tls: {mode: auto}
  site: {theme: ceramics}
upstreams: [{type: direct}]";
		let parse = |text: &str| crate::config::parse(&noyalib::from_str(text)?);
		let cfg = parse(yaml)?;
		assert!(
			matches!(&cfg.certificates()[0].1,Tls::Auto{domain,..} if domain=="proxy.example.com")
		);
		let hash = cfg.listeners[0].route.hash;
		assert_ne!(
			hash,
			parse(&yaml.replace("dd0001", "ddffff"))?.listeners[0]
				.route
				.hash
		);
		let with_options =
			|options: &str| parse(&yaml.replace("  site:", &format!("  {options}\n  site:")));
		let custom = with_options(
			"carrier: https\n  limits: {maxSessions: 100, maxStreams: 128, maxPendingBootstraps: 20, maxOpensPerSecond: 50}",
		)?;
		assert_ne!(custom.listeners[0].route.hash, hash);
		for field in [
			"maxSessions",
			"maxStreams",
			"maxOpensPerSecond",
			"maxPendingBootstraps",
		] {
			assert!(with_options(&format!("limits: {{{field}: 0}}")).is_err());
		}
		assert!(with_options("limits: {maxStreams: 129}").is_err());
		assert!(with_options("carrier: unknown").is_err());
		for (from, to) in [
			("mode: auto", "mode: off"),
			("mode: auto", "mode: auto, domain: wrong.example.com"),
			("Proxy.Example.com", "127.0.0.1"),
			("dd0001", "ee0001"),
			("dd0001", "dd"),
			("dd0001", "dd---z"),
			("theme: ceramics", "theme: broken"),
		] {
			assert!(parse(&yaml.replace(from, to)).is_err(), "{from} => {to}");
		}
		Ok(())
	}

	#[tokio::test(start_paused = true)]
	async fn expiry_capacity_and_retry() -> Result<()> {
		let server = Server {
			domain: "proxy.example.com".into(),
			secret: [1; 16],
			bridge: String::new(),
			site: noyalib::from_str("theme: ceramics")?,
			carrier: Carrier::Lanes,
			limits: Limits {
				max_sessions: 1,
				max_pending_bootstraps: 1,
				..Default::default()
			},
			state: Default::default(),
		};
		let net = Network::new(vec![], false, false, false, &Default::default())?;
		let get = || -> Result<String> {
			assert_eq!(server.page()?.status(), 200);
			Ok(server
				.state
				.lock()
				.unwrap()
				.pending
				.keys()
				.next()
				.unwrap()
				.clone())
		};
		let start = |key: &str| server.create(key, net.clone(), Version::HTTP_2);
		let first = get()?;
		assert_eq!(server.page()?.status(), 503);
		let created = start(&first)?;
		assert_eq!(created.headers()["x-carrier-mode"], "https-lanes");
		let id = created.headers()["x-session-token"].to_str()?;
		let pending = get()?;
		assert_eq!(start(&pending)?.status(), 503);
		let replay = server.create(&first, net.clone(), Version::HTTP_11)?;
		assert_eq!(replay.headers()["x-session-token"], id);
		assert_eq!(replay.headers()["x-carrier-mode"], "https-lanes");
		server.state.lock().unwrap().remove(id);
		assert_eq!(start(&first)?.status(), 404);
		assert_eq!(start(&pending)?.status(), 200);
		assert_eq!(start(&first)?.status(), 404);
		tokio::time::advance(IDLE + Duration::from_secs(1)).await;
		assert_eq!(start(&pending)?.status(), 404);
		for _ in 0..160 {
			let key = get()?;
			let reply = start(&key)?;
			let id = reply.headers()["x-session-token"].to_str()?;
			server.state.lock().unwrap().remove(id);
			assert_eq!(start(&key)?.status(), 404);
		}
		let stale = get()?;
		tokio::time::advance(BOOTSTRAP_TTL).await;
		assert_eq!(start(&stale)?.status(), 404);
		let r = server.state.lock().unwrap();
		assert!(r.sessions.is_empty() && r.exchanged.is_empty() && r.pending.is_empty());
		Ok(())
	}
}
