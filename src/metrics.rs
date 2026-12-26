use crate::{
	cache::Cache,
	config::Login,
	net::{self, Network},
	proxy::{Reply, error},
};
use axum::body::Body;
use hyper::{Method, Request, Response, StatusCode, header};
use std::{
	fmt::{Display, Write},
	pin::Pin,
	sync::{
		Arc,
		atomic::{AtomicU64, Ordering::Relaxed},
	},
	task::{Context, Poll},
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

const SERVICES: [&str; 7] = ["socks", "http", "mirror", "tunnel", "ssh", "sni", "vless"];
#[derive(Copy, Clone)]
pub enum Service {
	Socks,
	Http,
	Mirror,
	Tunnel,
	Ssh,
	Sni,
	Vless,
}

#[derive(Default)]
struct Traffic {
	total: AtomicU64,
	active: AtomicU64,
	errors: AtomicU64,
	read: AtomicU64,
	written: AtomicU64,
	responses: [AtomicU64; 5],
}

#[derive(Default)]
pub struct Metrics {
	dns: [AtomicU64; 3],
	pub enabled: bool,
	services: [Traffic; SERVICES.len()],
	cache: [AtomicU64; 2],
	udp_active: AtomicU64,
	udp_bytes: [AtomicU64; 2],
	udp_packets: [AtomicU64; 2],
}

#[derive(Default)]
pub struct Upstream {
	pub(crate) success: AtomicU64,
	pub(crate) errors: AtomicU64,
	pub(crate) last: AtomicU64,
	udp: [AtomicU64; 2],
}

impl Upstream {
	pub fn udp_setup(&self, success: bool) {
		self.udp[usize::from(success)].fetch_add(1, Relaxed);
	}

	pub fn record(&self, success: bool) {
		let counter = if success { &self.success } else { &self.errors };
		counter.fetch_add(1, Relaxed);
		self.last.store(if success { 1 } else { 2 }, Relaxed);
	}
}

pub struct Measured<T> {
	io: T,
	metrics: Arc<Metrics>,
	service: Service,
}

impl<T> Measured<T> {
	fn counters(&self) -> &Traffic {
		&self.metrics.services[self.service as usize]
	}
}

impl<T> Drop for Measured<T> {
	fn drop(&mut self) {
		self.counters().active.fetch_sub(1, Relaxed);
	}
}

impl<T: AsyncRead + Unpin> AsyncRead for Measured<T> {
	fn poll_read(
		mut self: Pin<&mut Self>,
		cx: &mut Context<'_>,
		buf: &mut ReadBuf<'_>,
	) -> Poll<std::io::Result<()>> {
		let before = buf.filled().len();
		let poll = Pin::new(&mut self.io).poll_read(cx, buf);
		if self.metrics.enabled
			&& let Poll::Ready(Ok(())) = poll
		{
			self.counters()
				.read
				.fetch_add((buf.filled().len() - before) as u64, Relaxed);
		}
		poll
	}
}

impl<T: AsyncWrite + Unpin> AsyncWrite for Measured<T> {
	fn poll_write(
		mut self: Pin<&mut Self>,
		cx: &mut Context<'_>,
		buf: &[u8],
	) -> Poll<std::io::Result<usize>> {
		let poll = Pin::new(&mut self.io).poll_write(cx, buf);
		if self.metrics.enabled
			&& let Poll::Ready(Ok(n)) = poll
		{
			self.counters().written.fetch_add(n as u64, Relaxed);
		}
		poll
	}
	fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
		Pin::new(&mut self.io).poll_flush(cx)
	}
	fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
		Pin::new(&mut self.io).poll_shutdown(cx)
	}
}

pub struct Association<'a>(&'a AtomicU64);
impl Drop for Association<'_> {
	fn drop(&mut self) {
		self.0.fetch_sub(1, Relaxed);
	}
}

impl Metrics {
	pub fn totals(&self) -> (u64, u64, u64, u64, u64, u64, u64) {
		let sum = |field: fn(&Traffic) -> &AtomicU64| {
			self.services
				.iter()
				.map(|s| field(s).load(Relaxed))
				.sum::<u64>()
		};
		(
			sum(|s| &s.total),
			sum(|s| &s.active),
			sum(|s| &s.errors),
			sum(|s| &s.read) + self.udp_bytes[1].load(Relaxed),
			sum(|s| &s.written) + self.udp_bytes[0].load(Relaxed),
			self.cache[1].load(Relaxed),
			self.cache[0].load(Relaxed),
		)
	}
	pub fn dns_totals(&self) -> (u64, u64, u64) {
		(
			self.dns[0].load(Relaxed),
			self.dns[1].load(Relaxed),
			self.dns[2].load(Relaxed),
		)
	}
	pub fn dns(&self, proxied: bool, failed: bool) {
		if self.enabled {
			self.dns[0].fetch_add(1, Relaxed);
			if proxied {
				self.dns[1].fetch_add(1, Relaxed);
			}
			if failed {
				self.dns[2].fetch_add(1, Relaxed);
			}
		}
	}

	pub fn associate(&self) -> Association<'_> {
		self.udp_active.fetch_add(1, Relaxed);
		Association(&self.udp_active)
	}

	pub fn measure<T>(self: &Arc<Self>, io: T, service: Service) -> Measured<T> {
		let counters = &self.services[service as usize];
		counters.total.fetch_add(1, Relaxed);
		counters.active.fetch_add(1, Relaxed);
		Measured {
			io,
			metrics: self.clone(),
			service,
		}
	}

	pub fn fail(&self, service: Service) {
		self.services[service as usize].errors.fetch_add(1, Relaxed);
	}

	pub fn response(&self, service: Service, code: StatusCode) {
		let class = usize::from(code.as_u16() / 100);
		if (1..=5).contains(&class) {
			self.services[service as usize].responses[class - 1].fetch_add(1, Relaxed);
		}
	}

	pub fn cache(&self, hit: bool) {
		self.cache[usize::from(hit)].fetch_add(1, Relaxed);
	}

	pub fn udp(&self, up: bool, bytes: usize) {
		let i = usize::from(up);
		self.udp_bytes[i].fetch_add(bytes as u64, Relaxed);
		self.udp_packets[i].fetch_add(1, Relaxed);
	}

	pub fn new(enabled: bool) -> Self {
		Self {
			enabled,
			..Default::default()
		}
	}
}

#[derive(Default)]
struct Report(String);

impl Report {
	fn family(&mut self, name: &str, kind: &str, help: &str) {
		writeln!(
			self.0,
			"# HELP retriever_{name} {help}\n# TYPE retriever_{name} {kind}"
		)
		.unwrap();
	}

	fn sample(&mut self, name: &str, labels: &str, value: impl Display) {
		if labels.is_empty() {
			writeln!(self.0, "retriever_{name} {value}").unwrap();
		} else {
			writeln!(self.0, "retriever_{name}{{{labels}}} {value}").unwrap();
		}
	}

	fn render(net: &Network, cache: Option<&Cache>) -> String {
		let mut out = Self::default();
		let m = &net.metrics;
		let (queries, local, failed) = m.dns_totals();
		for (name, value, help) in [
			("dns_queries_total", queries, "SmartDNS queries"),
			(
				"dns_proxied_total",
				local,
				"SmartDNS local answers for SNI forwarding",
			),
			("dns_failures_total", failed, "SmartDNS SERVFAIL responses"),
		] {
			out.family(name, "counter", help);
			out.sample(name, "", value);
		}
		macro_rules! service {
			($name:literal,$kind:literal,$desc:literal,$field:ident) => {{
				out.family($name, $kind, $desc);
				for (label, traffic) in SERVICES.iter().zip(&m.services) {
					out.sample(
						$name,
						&format!("service=\"{label}\""),
						traffic.$field.load(Relaxed),
					);
				}
			}};
		}
		service!(
			"connections_total",
			"counter",
			"Accepted client connections.",
			total
		);
		service!(
			"connections_active",
			"gauge",
			"Open client connections.",
			active
		);
		service!(
			"connection_errors_total",
			"counter",
			"Failed client connections.",
			errors
		);
		service!(
			"received_bytes_total",
			"counter",
			"Bytes read from clients.",
			read
		);
		service!(
			"sent_bytes_total",
			"counter",
			"Bytes written to clients.",
			written
		);
		let name = "http_responses_total";
		out.family(name, "counter", "HTTP responses by status class.");
		for service in [Service::Http, Service::Mirror] {
			let i = service as usize;
			for (class, counter) in m.services[i].responses.iter().enumerate() {
				out.sample(
					name,
					&format!("service=\"{}\",code=\"{}xx\"", SERVICES[i], class + 1),
					counter.load(Relaxed),
				);
			}
		}
		for (name, help, counters) in [
			("udp_bytes_total", "SOCKS5 UDP payload bytes.", &m.udp_bytes),
			(
				"udp_datagrams_total",
				"SOCKS5 UDP datagrams.",
				&m.udp_packets,
			),
		] {
			out.family(name, "counter", help);
			for (direction, counter) in ["to_client", "to_target"].iter().zip(counters) {
				out.sample(
					name,
					&format!("direction=\"{direction}\""),
					counter.load(Relaxed),
				);
			}
		}
		let name = "udp_associations";
		out.family(name, "gauge", "Established SOCKS5 UDP associations.");
		out.sample(name, "", m.udp_active.load(Relaxed));
		let name = "upstream_udp_associations_total";
		out.family(
			name,
			"counter",
			"UDP association setup attempts by upstream.",
		);
		for (index, (kind, dial, _)) in net.upstream_stats().enumerate() {
			if matches!(kind, "direct" | "socks5") {
				for (outcome, counter) in [("success", &dial.udp[1]), ("error", &dial.udp[0])] {
					out.sample(
						name,
						&format!(
							"upstream=\"{}\",transport=\"{kind}\",result=\"{outcome}\"",
							index + 1
						),
						counter.load(Relaxed),
					);
				}
			}
		}

		let name = "upstream_backoff";
		out.family(
			name,
			"gauge",
			"Whether the upstream is temporarily skipped on new TCP connections.",
		);
		for (index, (kind, _, _)) in net.upstream_stats().enumerate() {
			out.sample(
				name,
				&format!("upstream=\"{}\",transport=\"{kind}\"", index + 1),
				u8::from(net.in_backoff(index)),
			);
		}
		let name = "upstream_dials_total";
		out.family(
			name,
			"counter",
			"Attempts to connect to a destination through each upstream.",
		);
		for (index, (kind, dial, _)) in net.upstream_stats().enumerate() {
			for (outcome, counter) in [("success", &dial.success), ("error", &dial.errors)] {
				out.sample(
					name,
					&format!(
						"upstream=\"{}\",transport=\"{kind}\",result=\"{outcome}\"",
						index + 1
					),
					counter.load(Relaxed),
				);
			}
		}
		let name = "upstream_last_dial_success";
		out.family(
			name,
			"gauge",
			"Last destination dial result, NaN before the first attempt.",
		);
		for (index, (kind, dial, _)) in net.upstream_stats().enumerate() {
			let value = match dial.last.load(Relaxed) {
				1 => "1",
				2 => "0",
				_ => "NaN",
			};
			out.sample(
				name,
				&format!("upstream=\"{}\",transport=\"{kind}\"", index + 1),
				value,
			);
		}
		macro_rules! ssh {
			($name:literal,$kind:literal,$desc:literal,$field:ident $(,$divisor:literal)?) => {{
				out.family($name,$kind,$desc);
				for (index,(_,_,pool)) in net.upstream_stats().enumerate() {
					if let Some(pool)=pool {
						let n = pool.stats().$field.load(Relaxed);
						out.sample($name,&format!("upstream=\"{}\"",index+1),n $(as f64 / $divisor)?);
					}
				}
			}}
		}
		ssh!(
			"ssh_connections",
			"gauge",
			"Established SSH sessions.",
			connections
		);
		ssh!(
			"ssh_handshakes",
			"gauge",
			"SSH sessions being established.",
			opening
		);
		ssh!("ssh_channels", "gauge", "Active SSH channels.", channels);
		ssh!(
			"ssh_queued",
			"gauge",
			"Requests waiting for an SSH session.",
			queued
		);
		ssh!(
			"ssh_disconnects_total",
			"counter",
			"Unexpected SSH disconnects.",
			disconnects
		);
		ssh!(
			"ssh_failures_total",
			"counter",
			"Failed SSH handshakes.",
			failures
		);
		ssh!(
			"ssh_rtt_seconds",
			"gauge",
			"Smoothed SSH round trip time, zero without samples.",
			rtt_us,
			1_000_000.0
		);
		ssh!(
			"ssh_channel_open_seconds",
			"gauge",
			"Smoothed channel open time, zero without samples.",
			open_us,
			1_000_000.0
		);

		if let Some(cache) = cache {
			let name = "cache_lookups_total";
			out.family(
				name,
				"counter",
				"Cacheable requests after concurrent download coordination.",
			);
			out.sample(name, "result=\"hit\"", m.cache[1].load(Relaxed));
			out.sample(name, "result=\"miss\"", m.cache[0].load(Relaxed));
			let (files, used, pending) = cache.stats();
			for (name, help, n) in [
				("cache_files", "Committed cache entries.", files as u64),
				("cache_bytes", "Cache size including reservations.", used),
				("cache_pending", "Cache writes in progress.", pending as u64),
			] {
				out.family(name, "gauge", help);
				out.sample(name, "", n);
			}
		}
		out.0
	}
}

pub fn serve<B>(
	request: &Request<B>,
	net: &Network,
	cache: Option<&Cache>,
	auth: Option<&Login>,
) -> Reply {
	if request.uri().authority().is_some() || request.uri().path() != "/metrics" {
		return error(StatusCode::NOT_FOUND);
	}
	if request.method() != Method::GET && request.method() != Method::HEAD {
		return error(StatusCode::METHOD_NOT_ALLOWED);
	}
	if let Some(login) = auth {
		let valid = request
			.headers()
			.get(header::AUTHORIZATION)
			.and_then(|v| v.to_str().ok())
			.and_then(net::basic_pair)
			.is_some_and(|(u, p)| u == login.username && net::matches_secret(&p, &login.password));
		if !valid {
			let mut response = error(StatusCode::UNAUTHORIZED);
			response.headers_mut().insert(
				header::WWW_AUTHENTICATE,
				header::HeaderValue::from_static("Basic realm=\"Retriever metrics\""),
			);
			return response;
		}
	}
	let body = Report::render(net, cache);
	Response::builder()
		.header(
			header::CONTENT_TYPE,
			"text/plain; version=0.0.4; charset=utf-8",
		)
		.header(header::CACHE_CONTROL, "private, no-store")
		.body(Body::from(body))
		.unwrap()
}
