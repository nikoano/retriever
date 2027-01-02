mod snapshot;
pub use snapshot::*;

use crate::{
	cache::Cache,
	config::Login,
	net::{self, Network},
	proxy::{Reply, error},
};
use axum::body::Body;
use hyper::{Method, Request, Response, StatusCode, header};
use prometheus::proto::{
	Counter, Gauge, LabelPair, Metric, MetricFamily, MetricType,
	MetricType::{COUNTER, GAUGE},
};
use std::{
	net::SocketAddr,
	pin::Pin,
	sync::{
		Arc, Mutex,
		atomic::{AtomicU64, Ordering::Relaxed},
	},
	task::{Context, Poll},
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

const SERVICES: [&str; 8] = [
	"socks",
	"http",
	"mirror",
	"tunnel",
	"ssh",
	"sni",
	"vless",
	"telegramWeb",
];
#[derive(Copy, Clone)]
pub enum Service {
	Socks,
	Http,
	Mirror,
	Tunnel,
	Ssh,
	Sni,
	Vless,
	TelegramWeb,
}

#[derive(Default)]
struct Flow {
	active: AtomicU64,
	read: AtomicU64,
	written: AtomicU64,
}

#[derive(Default)]
struct Traffic {
	total: AtomicU64,
	errors: AtomicU64,
	flow: Arc<Flow>,
	responses: [AtomicU64; 5],
}

pub struct Input {
	name: String,
	kind: String,
	listen: SocketAddr,
	via: Vec<String>,
	traffic: Traffic,
}

#[derive(Default)]
struct Shared {
	dns: [AtomicU64; 3],
	dns_bytes: [AtomicU64; 2],
	services: [Traffic; SERVICES.len()],
	inputs: Mutex<Vec<Arc<Input>>>,
	cache: [AtomicU64; 2],
	udp_active: AtomicU64,
	udp_bytes: [AtomicU64; 2],
	udp_packets: [AtomicU64; 2],
}

#[derive(Default)]
pub struct Metrics {
	pub(crate) available_update: Arc<Mutex<Option<String>>>,
	pub enabled: bool,
	shared: Arc<Shared>,
	input: Option<Arc<Input>>,
	pub(crate) dashboard_history: Arc<crate::dashboard::Storage>,
}

#[derive(Default)]
pub struct Upstream {
	pub(crate) success: AtomicU64,
	pub(crate) errors: AtomicU64,
	pub(crate) last: AtomicU64,
	last_transport: AtomicU64,
	udp: [AtomicU64; 2],
	flow: Arc<Flow>,
}

impl Upstream {
	pub fn udp_setup(&self, success: bool) {
		self.udp[usize::from(success)].fetch_add(1, Relaxed);
		self.last_transport
			.store(if success { 1 } else { 2 }, Relaxed);
	}

	pub fn record(&self, success: bool) {
		let counter = if success { &self.success } else { &self.errors };
		counter.fetch_add(1, Relaxed);
		let value = if success { 1 } else { 2 };
		self.last.store(value, Relaxed);
		self.last_transport.store(value, Relaxed);
	}

	pub fn measure(&self, io: crate::BoxIo) -> crate::BoxIo {
		Box::new(Connection::new(&self.flow, None).measure(io))
	}

	pub fn datagram(&self, up: bool, bytes: usize) {
		let n = if up {
			&self.flow.written
		} else {
			&self.flow.read
		};
		n.fetch_add(bytes as u64, Relaxed);
	}

	pub fn associate(&self) -> Association<'_> {
		self.flow.active.fetch_add(1, Relaxed);
		Association(&self.flow.active)
	}
}

// Счётчики живут столько же, сколько поток, в том числе после HTTP CONNECT.
pub(crate) struct Measured<T, C = Connection> {
	io: T,
	counter: C,
}

pub(crate) trait ByteCounter: Unpin {
	fn received(&self, n: u64);
	fn sent(&self, n: u64);
}

impl<T, C> Measured<T, C> {
	pub(crate) fn new(io: T, counter: C) -> Self {
		Self { io, counter }
	}
}

pub(crate) struct Connection {
	flow: Arc<Flow>,
	input: Option<Arc<Input>>,
}

impl Connection {
	fn new(flow: &Arc<Flow>, input: Option<Arc<Input>>) -> Self {
		flow.active.fetch_add(1, Relaxed);
		if let Some(input) = &input {
			input.traffic.total.fetch_add(1, Relaxed);
			input.traffic.flow.active.fetch_add(1, Relaxed);
		}
		Self {
			flow: flow.clone(),
			input,
		}
	}

	pub(crate) fn measure<T>(self, io: T) -> Measured<T> {
		Measured::new(io, self)
	}
}

impl Drop for Connection {
	fn drop(&mut self) {
		self.flow.active.fetch_sub(1, Relaxed);
		if let Some(input) = &self.input {
			input.traffic.flow.active.fetch_sub(1, Relaxed);
		}
	}
}

impl ByteCounter for Connection {
	fn received(&self, n: u64) {
		self.flow.read.fetch_add(n, Relaxed);
		if let Some(input) = &self.input {
			input.traffic.flow.read.fetch_add(n, Relaxed);
		}
	}
	fn sent(&self, n: u64) {
		self.flow.written.fetch_add(n, Relaxed);
		if let Some(input) = &self.input {
			input.traffic.flow.written.fetch_add(n, Relaxed);
		}
	}
}

impl<T: AsyncRead + Unpin, C: ByteCounter> AsyncRead for Measured<T, C> {
	fn poll_read(
		mut self: Pin<&mut Self>,
		cx: &mut Context<'_>,
		buf: &mut ReadBuf<'_>,
	) -> Poll<std::io::Result<()>> {
		let before = buf.filled().len();
		let poll = Pin::new(&mut self.io).poll_read(cx, buf);
		if let Poll::Ready(Ok(())) = poll {
			let bytes = (buf.filled().len() - before) as u64;
			if bytes > 0 {
				self.counter.received(bytes);
			}
		}
		poll
	}
}

impl<T: AsyncWrite + Unpin, C: ByteCounter> AsyncWrite for Measured<T, C> {
	fn poll_write(
		mut self: Pin<&mut Self>,
		cx: &mut Context<'_>,
		buf: &[u8],
	) -> Poll<std::io::Result<usize>> {
		let poll = Pin::new(&mut self.io).poll_write(cx, buf);
		if let Poll::Ready(Ok(n)) = poll {
			self.counter.sent(n as u64);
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
			self.shared
				.services
				.iter()
				.map(|s| field(s).load(Relaxed))
				.sum::<u64>()
		};
		let m = &self.shared;
		(
			sum(|s| &s.total),
			sum(|s| &s.flow.active),
			sum(|s| &s.errors),
			sum(|s| &s.flow.read) + m.udp_bytes[1].load(Relaxed) + m.dns_bytes[0].load(Relaxed),
			sum(|s| &s.flow.written) + m.udp_bytes[0].load(Relaxed) + m.dns_bytes[1].load(Relaxed),
			m.cache[1].load(Relaxed),
			m.cache[0].load(Relaxed),
		)
	}
	pub fn dns_totals(&self) -> (u64, u64, u64) {
		(
			self.shared.dns[0].load(Relaxed),
			self.shared.dns[1].load(Relaxed),
			self.shared.dns[2].load(Relaxed),
		)
	}
	pub fn dns(&self, proxied: bool, failed: bool, request: usize, reply: usize) {
		if self.enabled {
			let m = &self.shared;
			m.dns[0].fetch_add(1, Relaxed);
			if proxied {
				m.dns[1].fetch_add(1, Relaxed);
			}
			if failed {
				m.dns[2].fetch_add(1, Relaxed);
			}
			m.dns_bytes[0].fetch_add(request as u64, Relaxed);
			m.dns_bytes[1].fetch_add(reply as u64, Relaxed);
			if let Some(input) = &self.input {
				let t = &input.traffic;
				t.total.fetch_add(1, Relaxed);
				if failed {
					t.errors.fetch_add(1, Relaxed);
				}
				t.flow.read.fetch_add(request as u64, Relaxed);
				t.flow.written.fetch_add(reply as u64, Relaxed);
			}
		}
	}

	pub fn associate(&self) -> Association<'_> {
		self.shared.udp_active.fetch_add(1, Relaxed);
		Association(&self.shared.udp_active)
	}

	pub(crate) fn connection(&self, service: Service) -> Connection {
		let counters = &self.shared.services[service as usize];
		counters.total.fetch_add(1, Relaxed);
		Connection::new(&counters.flow, self.input.clone())
	}

	pub(crate) fn measure<T>(&self, io: T, service: Service) -> Measured<T> {
		self.connection(service).measure(io)
	}

	pub fn fail(&self, service: Service) {
		self.shared.services[service as usize]
			.errors
			.fetch_add(1, Relaxed);
		if let Some(input) = &self.input {
			input.traffic.errors.fetch_add(1, Relaxed);
		}
	}

	pub fn response(&self, service: Service, code: StatusCode) {
		let class = usize::from(code.as_u16() / 100);
		if (1..=5).contains(&class) {
			self.shared.services[service as usize].responses[class - 1].fetch_add(1, Relaxed);
		}
	}

	pub fn cache(&self, hit: bool) {
		self.shared.cache[usize::from(hit)].fetch_add(1, Relaxed);
	}

	pub fn udp(&self, up: bool, bytes: usize) {
		let i = usize::from(up);
		self.shared.udp_bytes[i].fetch_add(bytes as u64, Relaxed);
		self.shared.udp_packets[i].fetch_add(1, Relaxed);
		if let Some(input) = &self.input {
			let flow = &input.traffic.flow;
			let n = if up { &flow.read } else { &flow.written };
			n.fetch_add(bytes as u64, Relaxed);
		}
	}

	pub fn new(enabled: bool) -> Self {
		Self {
			enabled,
			..Default::default()
		}
	}

	pub fn register(
		&self,
		name: &str,
		kind: &str,
		listen: SocketAddr,
		via: Vec<String>,
	) -> Arc<Self> {
		let mut inputs = self.shared.inputs.lock().unwrap();
		let slot = inputs.iter().position(|v| v.name == name);
		let input = if let Some(i) = slot
			&& inputs[i].kind == kind
			&& inputs[i].listen == listen
			&& inputs[i].via == via
		{
			inputs[i].clone()
		} else {
			let entry = Arc::new(Input {
				name: name.into(),
				kind: kind.into(),
				listen,
				via,
				traffic: Traffic::default(),
			});
			if let Some(i) = slot {
				inputs[i] = entry.clone()
			} else {
				inputs.push(entry.clone())
			}
			entry
		};
		Arc::new(Self {
			available_update: self.available_update.clone(),
			shared: self.shared.clone(),
			input: Some(input),
			enabled: self.enabled,
			dashboard_history: self.dashboard_history.clone(),
		})
	}

	pub fn checkpoint(&self) -> Vec<Arc<Input>> {
		self.shared.inputs.lock().unwrap().clone()
	}
	pub fn restore(&self, snapshot: Vec<Arc<Input>>) {
		*self.shared.inputs.lock().unwrap() = snapshot;
	}
	pub fn retain(&self, names: &[String]) {
		self.shared
			.inputs
			.lock()
			.unwrap()
			.retain(|v| names.contains(&v.name));
	}
}

#[derive(Default)]
struct Report(Vec<MetricFamily>);

impl Report {
	fn family<'a, const N: usize>(
		&mut self,
		name: &str,
		kind: MetricType,
		help: &str,
		rows: impl IntoIterator<Item = ([(&'a str, &'a str); N], f64)>,
	) {
		let mut family = MetricFamily::default();
		family.set_name(format!("retriever_{name}"));
		family.set_help(help.to_owned());
		family.set_field_type(kind);
		for (labels, n) in rows {
			let mut metric = Metric::default();
			metric.set_label(
				labels
					.into_iter()
					.map(|(key, value)| {
						let mut label = LabelPair::default();
						label.set_name(key.to_owned());
						label.set_value(value.to_owned());
						label
					})
					.collect(),
			);
			match kind {
				COUNTER => {
					let mut counter = Counter::default();
					counter.set_value(n);
					metric.set_counter(counter);
				}
				GAUGE => {
					let mut gauge = Gauge::default();
					gauge.set_value(n);
					metric.set_gauge(gauge);
				}
				_ => unreachable!(),
			}
			family.mut_metric().push(metric);
		}
		if !family.get_metric().is_empty() {
			self.0.push(family);
		}
	}

	fn traffic(&mut self, data: &Snapshot) {
		let listeners = data
			.listeners
			.iter()
			.map(|l| {
				(
					[("listener", l.name.as_str()), ("type", l.kind.as_str())],
					&l.traffic,
				)
			})
			.collect::<Vec<_>>();
		let exits = data
			.upstreams
			.iter()
			.map(|e| {
				(
					[
						("upstream", e.name.as_str()),
						("transport", e.kind.as_str()),
					],
					&e.traffic,
				)
			})
			.collect::<Vec<_>>();
		type Value = fn(&TrafficView) -> u64;
		let counters: [(&str, MetricType, &str, Value); 5] = [
			(
				"connections_total",
				COUNTER,
				"Connection attempts or DNS requests.",
				|v| v.total,
			),
			("connections_active", GAUGE, "Open connections.", |v| {
				v.active
			}),
			(
				"connection_errors_total",
				COUNTER,
				"Connection errors or DNS failures.",
				|v| v.errors,
			),
			("received_bytes_total", COUNTER, "Bytes received.", |v| v.rx),
			("sent_bytes_total", COUNTER, "Bytes sent.", |v| v.tx),
		];
		for (scope, values) in [("listener", listeners), ("upstream", exits)] {
			for (suffix, kind, desc, value) in counters {
				self.family(
					&format!("{scope}_{suffix}"),
					kind,
					desc,
					values.iter().map(|(labels, v)| (*labels, value(v) as f64)),
				);
			}
		}
	}

	fn render(net: &Network, cache: Option<&Cache>) -> prometheus::Result<String> {
		let mut out = Self::default();
		let data = snapshot(net, cache);
		let m = &net.metrics.shared;
		for (name, value, help) in [
			("dns_queries_total", data.dns.requests, "SmartDNS queries"),
			(
				"dns_proxied_total",
				data.dns.proxied,
				"SmartDNS local answers for SNI forwarding",
			),
			(
				"dns_failures_total",
				data.dns.errors,
				"SmartDNS SERVFAIL responses",
			),
		] {
			out.family(name, COUNTER, help, [([], value as f64)]);
		}
		out.traffic(&data);

		type ServiceValue = fn(&Traffic) -> &AtomicU64;
		let services: [(&str, MetricType, &str, ServiceValue); 5] = [
			(
				"connections_total",
				COUNTER,
				"Accepted client connections.",
				|s| &s.total,
			),
			(
				"connections_active",
				GAUGE,
				"Open client connections.",
				|s| &s.flow.active,
			),
			(
				"connection_errors_total",
				COUNTER,
				"Failed client connections.",
				|s| &s.errors,
			),
			(
				"received_bytes_total",
				COUNTER,
				"Bytes read from clients.",
				|s| &s.flow.read,
			),
			(
				"sent_bytes_total",
				COUNTER,
				"Bytes written to clients.",
				|s| &s.flow.written,
			),
		];
		for (name, kind, desc, value) in services {
			out.family(
				name,
				kind,
				desc,
				SERVICES
					.into_iter()
					.zip(&m.services)
					.map(|(service, t)| ([("service", service)], value(t).load(Relaxed) as f64)),
			);
		}
		out.family(
			"http_responses_total",
			COUNTER,
			"HTTP responses by status class.",
			[Service::Http, Service::Mirror, Service::TelegramWeb]
				.into_iter()
				.flat_map(|service| {
					let i = service as usize;
					["1xx", "2xx", "3xx", "4xx", "5xx"]
						.into_iter()
						.zip(&m.services[i].responses)
						.map(move |(code, n)| {
							(
								[("service", SERVICES[i]), ("code", code)],
								n.load(Relaxed) as f64,
							)
						})
				}),
		);
		let udp = &data.udp;
		for (name, help, received, sent) in [
			(
				"udp_bytes_total",
				"SOCKS5 UDP payload bytes.",
				udp.rx,
				udp.tx,
			),
			(
				"udp_datagrams_total",
				"SOCKS5 UDP datagrams.",
				udp.packets_in,
				udp.packets_out,
			),
		] {
			out.family(
				name,
				COUNTER,
				help,
				[
					([("direction", "to_client")], sent as f64),
					([("direction", "to_target")], received as f64),
				],
			);
		}
		out.family(
			"udp_associations",
			GAUGE,
			"Established SOCKS5 UDP associations.",
			[([], udp.active as f64)],
		);
		let dials = |udp: bool| {
			net.upstream_stats()
				.enumerate()
				.filter(move |(_, (kind, _, _))| !udp || matches!(*kind, "direct" | "socks5"))
				.flat_map(move |(i, (kind, dial, _))| {
					let counts = if udp {
						[&dial.udp[1], &dial.udp[0]]
					} else {
						[&dial.success, &dial.errors]
					};
					["success", "error"]
						.into_iter()
						.zip(counts)
						.map(move |(result, n)| {
							(
								[
									("upstream", net.upstream_name(i)),
									("transport", kind),
									("result", result),
								],
								n.load(Relaxed) as f64,
							)
						})
				})
		};
		out.family(
			"upstream_udp_associations_total",
			COUNTER,
			"UDP association setup attempts by upstream.",
			dials(true),
		);
		let exits = || {
			net.upstream_stats()
				.enumerate()
				.map(|(i, (kind, dial, _))| {
					(
						[("upstream", net.upstream_name(i)), ("transport", kind)],
						i,
						dial,
					)
				})
		};
		out.family(
			"upstream_backoff",
			GAUGE,
			"Whether a TCP dial failure has triggered a pause when another exit remains.",
			exits().map(|(labels, i, _)| (labels, f64::from(net.backoff_active(i)))),
		);
		out.family(
			"upstream_dials_total",
			COUNTER,
			"Attempts to connect to a destination through each upstream.",
			dials(false),
		);
		out.family(
			"upstream_last_dial_success",
			GAUGE,
			"Last destination dial result, NaN before the first attempt.",
			exits().map(|(labels, _, dial)| {
				(
					labels,
					match dial.last.load(Relaxed) {
						1 => 1.,
						2 => 0.,
						_ => f64::NAN,
					},
				)
			}),
		);

		type SshValue = fn(&SshView) -> f64;
		let ssh: [(&str, MetricType, &str, SshValue); 8] = [
			("ssh_connections", GAUGE, "Established SSH sessions.", |s| {
				s.connections as f64
			}),
			(
				"ssh_handshakes",
				GAUGE,
				"SSH sessions being established.",
				|s| s.handshakes as f64,
			),
			("ssh_channels", GAUGE, "Active SSH channels.", |s| {
				s.channels as f64
			}),
			(
				"ssh_queued",
				GAUGE,
				"Requests waiting for an SSH session.",
				|s| s.queued as f64,
			),
			(
				"ssh_disconnects_total",
				COUNTER,
				"Unexpected SSH disconnects.",
				|s| s.disconnects as f64,
			),
			(
				"ssh_failures_total",
				COUNTER,
				"Failed SSH handshakes.",
				|s| s.failures as f64,
			),
			(
				"ssh_rtt_seconds",
				GAUGE,
				"Smoothed SSH round trip time, zero without samples.",
				|s| s.rtt_us as f64 / 1e6,
			),
			(
				"ssh_channel_open_seconds",
				GAUGE,
				"Smoothed channel open time, zero without samples.",
				|s| s.open_us as f64 / 1e6,
			),
		];
		for (name, kind, help, value) in ssh {
			out.family(
				name,
				kind,
				help,
				data.upstreams.iter().filter_map(|exit| {
					Some((
						[("upstream", exit.name.as_str())],
						value(exit.ssh.as_ref()?),
					))
				}),
			);
		}
		if let Some(cache) = data.cache {
			out.family(
				"cache_lookups_total",
				COUNTER,
				"Cacheable requests after concurrent download coordination.",
				[
					([("result", "hit")], cache.hits as f64),
					([("result", "miss")], cache.misses as f64),
				],
			);
			for (name, help, n) in [
				("cache_files", "Committed cache entries.", cache.files),
				(
					"cache_bytes",
					"Cache size including reservations.",
					cache.bytes,
				),
				("cache_pending", "Cache writes in progress.", cache.pending),
			] {
				out.family(name, GAUGE, help, [([], n as f64)]);
			}
		}
		prometheus::TextEncoder::new().encode_to_string(&out.0)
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
	let Ok(body) = Report::render(net, cache) else {
		return error(StatusCode::INTERNAL_SERVER_ERROR);
	};
	Response::builder()
		.header(
			header::CONTENT_TYPE,
			"text/plain; version=0.0.4; charset=utf-8",
		)
		.header(header::CACHE_CONTROL, "private, no-store")
		.body(Body::from(body))
		.unwrap()
}

#[cfg(test)]
mod tests;
