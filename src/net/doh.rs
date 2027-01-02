use super::{Exit, exchange, public, tls};
use crate::tr;
use anyhow::{Context, Result, ensure};
use axum::body::{Body, to_bytes};
use hickory_proto::{
	op::{Message, MessageType, OpCode, Query, ResponseCode},
	rr::{DNSClass, Name, RData, RecordType},
};
use hyper::{Request, header};
use serde::Deserialize;
use std::{
	collections::HashMap,
	net::IpAddr,
	sync::{
		Arc, Mutex,
		atomic::{AtomicU64, Ordering::Relaxed},
	},
	time::Duration,
};
use tokio::{
	sync::OnceCell,
	time::{Instant, timeout},
};
use url::{Position, Url};

const MIME: &str = "application/dns-message";
const BUILTIN: [&str; 4] = ["1.1.1.1", "8.8.8.8", "1.0.0.1", "8.8.4.4"];
const ATTEMPT: Duration = Duration::from_secs(4);
const BACKOFF: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, PartialEq, Eq, Default, Deserialize, Hash)]
#[serde(rename_all = "lowercase")]
pub(super) enum Mode {
	#[default]
	Auto,
	Doh,
	System,
}

#[derive(Default, Deserialize, Hash)]
#[serde(default, deny_unknown_fields)]
pub struct Dns {
	pub(super) mode: Mode,
	servers: Option<Vec<String>>,
	additional: Vec<String>,
	exclude: Vec<String>,
}

impl Dns {
	pub fn validate(&self) -> Result<()> {
		self.endpoints().map(|_| ())
	}
	pub fn system(&self) -> bool {
		self.mode == Mode::System
	}

	pub(crate) fn targets(&self) -> Result<Vec<std::net::SocketAddr>> {
		Ok(self
			.endpoints()?
			.iter()
			.map(|server| std::net::SocketAddr::new(server.ip, server.url.port().unwrap_or(443)))
			.collect())
	}

	pub(super) fn endpoints(&self) -> Result<Arc<[Endpoint]>> {
		ensure!(
			self.servers.as_ref().is_none_or(|s| !s.is_empty()),
			"dns.servers cannot be empty"
		);
		let mut excluded_ips = Vec::new();
		let mut excluded_urls = Vec::new();
		for value in &self.exclude {
			if let Ok(ip) = value.parse::<IpAddr>() {
				excluded_ips.push(ip.to_canonical());
			} else {
				excluded_urls.push(Endpoint::new(value)?.url);
			}
		}
		let mut inputs: Vec<_> = self.additional.iter().map(String::as_str).collect();
		match &self.servers {
			Some(list) => inputs.extend(list.iter().map(String::as_str)),
			None => inputs.extend(BUILTIN),
		}
		let mut servers = Vec::new();
		for input in inputs {
			let server = Endpoint::new(input)?;
			if !excluded_ips.contains(&server.ip.to_canonical())
				&& !excluded_urls.contains(&server.url)
				&& !servers.contains(&server)
			{
				servers.push(server);
			}
		}
		ensure!(
			self.system() || !servers.is_empty(),
			"all DNS servers excluded"
		);
		Ok(servers.into())
	}
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Endpoint {
	url: Url,
	ip: IpAddr,
}

impl Endpoint {
	fn new(endpoint: &str) -> Result<Self> {
		let mut url = if let Ok(ip) = endpoint.parse::<IpAddr>() {
			Url::parse(&format!(
				"https://{}/dns-query",
				std::net::SocketAddr::new(ip, 443)
			))?
		} else {
			Url::parse(endpoint).context("invalid DoH URL")?
		};
		let ip = url
			.host_str()
			.and_then(|s| s.trim_matches(['[', ']']).parse().ok())
			.context("DNS server requires a public IP address")?;
		ensure!(
			url.scheme() == "https"
				&& public(ip)
				&& url.port() != Some(0)
				&& url.username().is_empty()
				&& url.password().is_none()
				&& url.fragment().is_none()
				&& url.query().is_none(),
			"DoH requires HTTPS, a public IP and no credentials, query or fragment"
		);
		let ip = ip.to_canonical();
		url.set_ip_host(ip)
			.map_err(|_| anyhow::anyhow!("invalid DoH IP"))?;
		Ok(Self { url, ip })
	}

	async fn query(&self, io: crate::BoxIo, message: &Message) -> Result<Message> {
		let req = Request::post(self.url.path())
			.header(
				header::HOST,
				&self.url[Position::BeforeHost..Position::AfterPort],
			)
			.header(header::ACCEPT, MIME)
			.header(header::CONTENT_TYPE, MIME)
			.body(Body::from(message.to_vec()?))?;
		let host = self.ip.to_string();
		let response = exchange(tls(io, &host).await?, req).await?;
		ensure!(
			response.status() == 200
				&& response
					.headers()
					.get(header::CONTENT_TYPE)
					.and_then(|h| h.to_str().ok())
					.and_then(|v| v.split(';').next())
					.is_some_and(|s| s.trim().eq_ignore_ascii_case(MIME)),
			"invalid DoH response (HTTP {})",
			response.status()
		);
		let age = response
			.headers()
			.get(header::AGE)
			.map_or(Some(0u32), |v| v.to_str().ok()?.parse().ok())
			.unwrap_or(u32::MAX);
		let body = to_bytes(Body::new(response.into_body()), 65535).await?;
		let mut reply = Message::from_vec(&body)?;
		check_reply(&message.queries[0], &reply)?;
		// Время, проведённое в HTTP-кеше резолвера, входит в TTL DNS.
		if age > 0 {
			for record in reply
				.answers
				.iter_mut()
				.chain(&mut reply.authorities)
				.chain(&mut reply.additionals)
			{
				record.ttl = record.ttl.saturating_sub(age);
			}
		}
		Ok(reply)
	}
}

// Порядок задаётся конфигурацией. Отказавшие серверы пробуем заново только при следующем
// реальном запросе после паузы. У каждого выхода свой кеш и своя история сбоев.
pub(super) struct Resolver {
	generation: AtomicU64,
	reply_generation: AtomicU64,
	last: Mutex<Option<usize>>,
	replies: Mutex<HashMap<Vec<u8>, CachedReply>>,
	servers: Arc<[Endpoint]>,
	blocked: Mutex<Vec<Option<Instant>>>,
	cache: Mutex<HashMap<String, Arc<OnceCell<Answer>>>>,
}

struct Answer {
	ips: Vec<IpAddr>,
	until: Instant,
}

struct CachedReply {
	at: Instant,
	ttl: Duration,
	reply: Message,
}

impl CachedReply {
	fn new(reply: Message, at: Instant) -> Option<Self> {
		if reply.response_code != ResponseCode::NoError
			|| reply.answers.is_empty()
			|| reply.signature.is_some()
		{
			return None;
		}
		let ttl = reply
			.answers
			.iter()
			.chain(&reply.authorities)
			.chain(&reply.additionals)
			.map(|r| r.ttl)
			.min()?
			.min(300);
		(ttl > 0).then(|| Self {
			at,
			ttl: Duration::from_secs(ttl.into()),
			reply,
		})
	}

	fn read(&self, now: Instant) -> Option<Message> {
		let age = now.saturating_duration_since(self.at);
		if age >= self.ttl {
			return None;
		}
		let mut reply = self.reply.clone();
		for record in reply
			.answers
			.iter_mut()
			.chain(&mut reply.authorities)
			.chain(&mut reply.additionals)
		{
			record.ttl = record.ttl.saturating_sub(age.as_secs() as u32);
		}
		Some(reply)
	}
}

trait Transport {
	async fn query(&self, endpoint: &Endpoint, message: &Message) -> Result<Message>;

	async fn timed_query(&self, endpoint: &Endpoint, message: &Message) -> Result<Message> {
		timeout(ATTEMPT, self.query(endpoint, message))
			.await
			.context("DoH timeout")?
	}
}

impl Transport for &Exit {
	async fn query(&self, endpoint: &Endpoint, message: &Message) -> Result<Message> {
		let io = self
			.dial(&endpoint.ip.to_string(), endpoint.url.port().unwrap_or(443))
			.await?;
		endpoint.query(io, message).await
	}
}

struct Outside(Arc<dyn crate::tun::SplitPlatform>);
impl Transport for Outside {
	async fn query(&self, endpoint: &Endpoint, message: &Message) -> Result<Message> {
		let target = std::net::SocketAddr::new(endpoint.ip, endpoint.url.port().unwrap_or(443));
		let direct = crate::tun::split::connect(self.0.as_ref(), target).await?;
		endpoint.query(Box::new(direct.socket), message).await
	}
}

// Внешние и туннельные ответы не разделяют кеш и состояние ошибок.
pub(crate) struct DirectDns(Resolver);
impl DirectDns {
	pub(crate) fn new(settings: &Dns) -> Result<Self> {
		Ok(Self(Resolver::new(settings.endpoints()?)))
	}
	pub(crate) fn recover(&self) {
		self.0.recover();
	}
	pub(crate) async fn forward(
		&self,
		query: &Message,
		platform: Arc<dyn crate::tun::SplitPlatform>,
	) -> Result<Vec<u8>> {
		validate_query(query)?;
		self.0.forward_with(query, Outside(platform)).await
	}
}

impl Resolver {
	pub(super) fn isolated(&self) -> Self {
		Self::new(self.servers.clone())
	}

	pub(super) fn generation(&self) -> u64 {
		self.generation.load(Relaxed)
	}

	pub(super) fn recover(&self) {
		// Запоздалые ответы старой сети не должны возвращать ни записи кеша, ни паузы.
		self.generation.fetch_add(1, Relaxed);
		self.clear();
		self.blocked.lock().unwrap().fill(None);
		*self.last.lock().unwrap() = None;
	}

	pub(super) fn clear(&self) {
		// Ручная очистка не прерывает запрос клиента, но запрещает кешировать запоздалый ответ.
		self.reply_generation.fetch_add(1, Relaxed);
		self.cache.lock().unwrap().clear();
		self.replies.lock().unwrap().clear();
	}
	pub(super) fn status(&self) -> String {
		let last = self
			.last
			.lock()
			.unwrap()
			.map(|i| self.servers[i].ip.to_string())
			.unwrap_or_else(|| "—".into());
		let blocked = self
			.blocked
			.lock()
			.unwrap()
			.iter()
			.filter(|v| v.is_some_and(|t| t > Instant::now()))
			.count();
		tr!(
			"DoH: {last}, пауза {blocked}/{}",
			"DoH: {last}, paused {blocked}/{}",
			"DoH: {last}，已暂停 {blocked}/{}",
			self.servers.len()
		)
	}

	pub(super) fn new(servers: Arc<[Endpoint]>) -> Self {
		Self {
			generation: AtomicU64::default(),
			reply_generation: AtomicU64::default(),
			last: Mutex::default(),
			blocked: Mutex::new(vec![None; servers.len()]),
			replies: Mutex::default(),
			servers,
			cache: Mutex::default(),
		}
	}

	async fn attempt<'a, T, F>(&'a self, send: impl Fn(&'a Endpoint) -> F) -> Result<T>
	where
		F: Future<Output = Result<Option<T>>>,
	{
		let generation = self.generation();
		let mut last = None;
		for (i, endpoint) in self.servers.iter().enumerate() {
			if self.blocked.lock().unwrap()[i].is_some_and(|until| until > Instant::now()) {
				continue;
			}
			let result = send(endpoint).await;
			let mut blocked = self.blocked.lock().unwrap();
			ensure!(
				generation == self.generation(),
				"network changed during DNS query"
			);
			match result {
				// SERVFAIL относится к одному запросу. Не ставим резолвер на паузу для других имён.
				Ok(None) => last = Some(anyhow::anyhow!("DNS SERVFAIL")),
				Ok(Some(answer)) => {
					blocked[i] = None;
					*self.last.lock().unwrap() = Some(i);
					return Ok(answer);
				}
				Err(err) => {
					tracing::debug!(index = i, "DNS server unreachable");
					blocked[i] = Some(Instant::now() + BACKOFF);
					last = Some(err);
				}
			}
		}
		Err(last.unwrap_or_else(|| anyhow::anyhow!("all DNS servers in cooldown")))
	}

	pub(super) async fn forward(&self, exit: &Exit, message: &Message) -> Result<Vec<u8>> {
		self.forward_with(message, exit).await
	}

	async fn forward_with(&self, message: &Message, transport: impl Transport) -> Result<Vec<u8>> {
		// В ключе вся нормализованная часть запроса, включая тип и флаги DNSSEC. ID к этому моменту нулевой.
		let generation = self.reply_generation.load(Relaxed);
		let key = message.to_vec()?;
		let cached = self
			.replies
			.lock()
			.unwrap()
			.get(&key)
			.and_then(|item| item.read(Instant::now()));
		if let Some(reply) = cached {
			return Ok(reply.to_vec()?);
		}
		let reply = self
			.attempt(|endpoint| async {
				let reply = transport.timed_query(endpoint, message).await?;
				Ok((reply.response_code != ResponseCode::ServFail).then_some(reply))
			})
			.await?;
		let data = reply.to_vec()?;
		let now = Instant::now();
		if data.len() <= 4096
			&& let Some(entry) = CachedReply::new(reply, now)
		{
			let mut replies = self.replies.lock().unwrap();
			if generation != self.reply_generation.load(Relaxed) {
				return Ok(data);
			}
			if replies.len() >= 128 {
				replies.retain(|_, r| now.saturating_duration_since(r.at) < r.ttl);
			}
			if replies.len() < 128 || replies.contains_key(&key) {
				replies.insert(key, entry);
			}
		}
		Ok(data)
	}

	pub(super) async fn lookup(&self, exit: &Exit, host: &str) -> Result<Vec<IpAddr>> {
		self.lookup_with(host, exit).await
	}

	async fn lookup_with(&self, host: &str, transport: impl Transport) -> Result<Vec<IpAddr>> {
		let cell = {
			let mut cache = self.cache.lock().unwrap();
			let now = Instant::now();
			cache.retain(|_, v| v.get().is_none_or(|a| a.until > now));
			if cache.len() >= 128 && !cache.contains_key(host) {
				cache.clear();
			}
			cache.entry(host.to_owned()).or_default().clone()
		};
		let answer = cell
			.get_or_try_init(|| async {
				let mut name = Name::from_ascii(host)?;
				name.set_fqdn(true);
				let message = |kind| {
					let mut message = Message::new(0, MessageType::Query, OpCode::Query);
					message.metadata.recursion_desired = true;
					message.add_query(Query::query(name.clone(), kind));
					message
				};
				let a = message(RecordType::A);
				let aaaa = message(RecordType::AAAA);
				let (answer, received) = self
					.attempt(|server| async {
						// Ожидание второй семьи не продлевает TTL уже полученных адресов.
						let query = async |msg: &Message| {
							(transport.timed_query(server, msg).await, Instant::now())
						};
						let ((first, at), (second, other)) = tokio::join!(query(&a), query(&aaaa));
						if first.is_err() && second.is_err() {
							anyhow::bail!("both DNS queries failed");
						}
						let codes =
							[&first, &second].map(|r| r.as_ref().ok().map(|m| m.response_code));
						let retry = (codes.contains(&None)
							|| codes.contains(&Some(ResponseCode::ServFail)))
							&& !codes.contains(&Some(ResponseCode::NXDomain));
						let answer = address_pair(&a.queries[0], first, &aaaa.queries[0], second);
						// Одна рабочая семья уже даёт результат. NXDOMAIN не переопределяем.
						Ok((!retry || answer.is_ok()).then_some((answer, at.min(other))))
					})
					.await?;
				let (ips, ttl) = answer?;
				ensure!(!ips.is_empty(), "DoH returned no addresses");
				Ok::<_, anyhow::Error>(Answer {
					ips,
					until: received + Duration::from_secs(ttl.min(300).into()),
				})
			})
			.await?;
		Ok(answer.ips.clone())
	}
}

pub(super) fn validate_query(message: &Message) -> Result<()> {
	ensure!(
		message.id == 0
			&& message.metadata.message_type == MessageType::Query
			&& message.metadata.op_code == OpCode::Query
			&& message.queries.len() == 1
			&& message.queries[0].query_class == DNSClass::IN
			&& message.signature.is_none(),
		"invalid DNS request"
	);
	Ok(())
}

fn check_reply(question: &Query, response: &Message) -> Result<()> {
	let meta = &response.metadata;
	ensure!(
		meta.id == 0
			&& meta.message_type == MessageType::Response
			&& meta.op_code == OpCode::Query
			&& !meta.truncation
			&& response.queries.as_slice() == std::slice::from_ref(question),
		"unexpected DNS response"
	);
	Ok(())
}

// Сбой одной семьи не должен скрыть доступный адрес другой. Неполные результаты
// перепроверяются через несколько секунд. Пустой и отрицательный ответ различаем с ошибкой.
pub(crate) fn address_pair(
	a: &Query,
	v4: Result<Message>,
	aaaa: &Query,
	v6: Result<Message>,
) -> Result<(Vec<IpAddr>, u32)> {
	let extract = |q: &Query, r: Result<Message>| -> Result<(Vec<IpAddr>, u32)> {
		let mut msg = r?;
		msg.metadata.id = 0;
		check_reply(q, &msg)?;
		let negative_ttl = msg.authorities.iter().find_map(|r| match &r.data {
			RData::SOA(soa) if r.dns_class == DNSClass::IN => Some(r.ttl.min(soa.minimum)),
			_ => None,
		});
		if msg.response_code == ResponseCode::NXDomain {
			return Ok((Vec::new(), negative_ttl.unwrap_or(5).min(5)));
		}
		let (ips, mut ttl) = addresses(q, msg)?;
		if ips.is_empty()
			&& let Some(negative) = negative_ttl
		{
			ttl = ttl.min(negative);
		}
		Ok((ips, ttl))
	};
	match (extract(a, v4), extract(aaaa, v6)) {
		(Ok((mut first, t1)), Ok((second, t2))) => {
			first.extend(second);
			Ok((first, t1.min(t2)))
		}
		(Ok((ips, t)), Err(_)) | (Err(_), Ok((ips, t))) if !ips.is_empty() => Ok((ips, t.min(5))),
		(Err(e), _) | (_, Err(e)) => Err(e),
	}
}

pub(crate) fn addresses(question: &Query, response: Message) -> Result<(Vec<IpAddr>, u32)> {
	check_reply(question, &response)?;
	ensure!(
		response.metadata.response_code == ResponseCode::NoError,
		"DNS {}",
		response.metadata.response_code
	);
	let mut name = &question.name;
	let mut ttl = u32::MAX;
	for _ in 0..16 {
		let mut alias = None;
		let mut ips = Vec::new();
		for row in &response.answers {
			if row.dns_class != DNSClass::IN || &row.name != name {
				continue;
			}
			ttl = ttl.min(row.ttl);
			if let RData::CNAME(target) = &row.data {
				ensure!(alias.replace(&target.0).is_none(), "multiple DNS aliases");
			} else if let Some(ip) = row.data.ip_addr() {
				ensure!(
					row.data.record_type() == question.query_type,
					"unexpected address family"
				);
				ips.push(ip);
			}
		}
		let Some(next) = alias else {
			return Ok((ips, ttl));
		};
		ensure!(ips.is_empty(), "conflicting DNS records");
		name = next;
	}
	anyhow::bail!("too many DNS aliases")
}

#[cfg(test)]
mod tests {
	use super::*;
	use hickory_proto::rr::{
		Record,
		rdata::{A, CNAME},
	};

	#[test]
	fn usable_records_survive_a_partial_response() -> Result<()> {
		let name = Name::from_ascii("dual.example.")?;
		let a = Query::query(name.clone(), RecordType::A);
		let aaaa = Query::query(name.clone(), RecordType::AAAA);
		let mut reply = Message::response(0, OpCode::Query);
		reply.add_query(a.clone());
		reply.add_answer(Record::from_rdata(
			name.clone(),
			60,
			RData::A(A::new(1, 1, 1, 1)),
		));
		for code in [ResponseCode::ServFail, ResponseCode::NXDomain] {
			let mut failure = Message::error_msg(0, OpCode::Query, code);
			failure.add_query(aaaa.clone());
			let (ips, ttl) = address_pair(&a, Ok(reply.clone()), &aaaa, Ok(failure))?;
			assert_eq!(ips, vec!["1.1.1.1".parse::<IpAddr>()?]);
			assert_eq!(ttl, 5);
		}
		Ok(())
	}

	#[test]
	fn address_pair_honors_negative_ttl_of_the_other_family() -> Result<()> {
		use hickory_proto::rr::rdata::SOA;
		let name = Name::from_ascii("dual.example.")?;
		let a = Query::query(name.clone(), RecordType::A);
		let aaaa = Query::query(name.clone(), RecordType::AAAA);
		let mut v4 = Message::response(0, OpCode::Query);
		v4.add_query(a.clone());
		v4.add_answer(Record::from_rdata(
			name.clone(),
			60,
			RData::A(A::new(192, 0, 2, 1)),
		));
		for (code, ttl, minimum) in [
			(ResponseCode::NoError, 1, 120),
			(ResponseCode::NoError, 120, 2),
			(ResponseCode::NXDomain, 0, 120),
		] {
			let mut v6 = Message::error_msg(0, OpCode::Query, code);
			v6.add_query(aaaa.clone());
			v6.add_authority(Record::from_rdata(
				Name::from_ascii("example.")?,
				ttl,
				RData::SOA(SOA::new(name.clone(), name.clone(), 1, 2, 3, 4, minimum)),
			));
			let (_, actual) = address_pair(&a, Ok(v4.clone()), &aaaa, Ok(v6))?;
			assert_eq!(actual, ttl.min(minimum));
		}
		Ok(())
	}

	#[test]
	fn smart_response_honors_dns_ttl() -> Result<()> {
		let now = Instant::now();
		let mut reply = Message::response(0, OpCode::Query);
		assert!(CachedReply::new(reply.clone(), now).is_none());
		reply.add_answer(Record::from_rdata(
			Name::from_ascii("foo.example.")?,
			45,
			RData::A(A::new(1, 1, 1, 1)),
		));
		let cached = CachedReply::new(reply.clone(), now).unwrap();
		assert_eq!(
			cached.read(now + Duration::from_secs(8)).unwrap().answers[0].ttl,
			37
		);
		assert!(cached.read(now + Duration::from_secs(45)).is_none());
		reply.answers[0].ttl = 0;
		assert!(CachedReply::new(reply.clone(), now).is_none());
		reply.answers[0].ttl = 3600;
		assert!(
			CachedReply::new(reply.clone(), now)
				.unwrap()
				.read(now + Duration::from_secs(300))
				.is_none()
		);
		reply.metadata.response_code = ResponseCode::ServFail;
		assert!(CachedReply::new(reply, now).is_none());
		Ok(())
	}

	#[test]
	fn public_tls_endpoint_only() {
		for bad in [
			"http://1.1.1.1/dns-query",
			"https://127.0.0.1/dns-query",
			"https://[::ffff:10.0.0.2]/dns-query",
			"https://resolver.example/dns-query",
			"https://reader:pass@1.1.1.1/dns-query",
			"https://1.1.1.1/dns-query?name=a",
			"https://1.1.1.1/dns-query#foo",
			"https://1.1.1.1:0/dns-query",
		] {
			assert!(Endpoint::new(bad).is_err(), "{bad}");
		}
		assert!(Endpoint::new("https://1.1.1.1/dns-query").is_ok());
		assert!(Endpoint::new("https://[2606:4700:4700::1111]/dns-query").is_ok());
	}

	#[test]
	fn validate_question_aliases_addresses_and_ttl() -> Result<()> {
		let name = Name::from_ascii("test.invalid.")?;
		let target = Name::from_ascii("cdn.invalid.")?;
		let q = Query::query(name.clone(), RecordType::A);
		let mut m = Message::response(0, OpCode::Query);
		m.add_query(q.clone());
		m.add_answer(Record::from_rdata(
			name.clone(),
			42,
			RData::CNAME(CNAME(target.clone())),
		));
		m.add_answer(Record::from_rdata(
			target.clone(),
			90,
			RData::A(A::new(1, 1, 1, 1)),
		));
		m.add_answer(Record::from_rdata(
			Name::from_ascii("other.invalid.")?,
			1,
			RData::A(A::new(8, 8, 8, 8)),
		));
		assert_eq!(
			addresses(&q, Message::from_vec(&m.to_vec()?)?)?,
			(vec!["1.1.1.1".parse::<IpAddr>()?], 42)
		);
		let mut bad = m.clone();
		bad.metadata.truncation = true;
		assert!(addresses(&q, bad).is_err());
		assert!(addresses(&Query::query(name.clone(), RecordType::AAAA), m.clone()).is_err());
		m.add_answer(Record::from_rdata(target, 100, RData::CNAME(CNAME(name))));
		assert!(addresses(&q, m).is_err());
		Ok(())
	}

	#[test]
	fn selection_exclusion_and_order() -> Result<()> {
		let list = |yaml: &str| -> Result<Vec<String>> {
			let config: Dns = noyalib::from_str(yaml)?;
			Ok(config
				.endpoints()?
				.iter()
				.map(|ep| ep.url.to_string())
				.collect())
		};
		assert_eq!(
			list("{}")?,
			BUILTIN.map(|ip| format!("https://{ip}/dns-query"))
		);
		assert_eq!(
			list(
				"additional: [9.9.9.9, 8.8.8.8, 'https://[::ffff:1.1.1.1]/custom']\nexclude: [1.1.1.1, 'https://1.0.0.1/dns-query']"
			)?,
			[
				"https://9.9.9.9/dns-query",
				"https://8.8.8.8/dns-query",
				"https://8.8.4.4/dns-query"
			]
		);
		assert_eq!(
			list(
				"servers: ['https://[::ffff:1.1.1.1]/custom', 'https://1.1.1.1:443/dns-query', 9.9.9.9]\nexclude: ['https://1.1.1.1/custom']"
			)?,
			["https://1.1.1.1/dns-query", "https://9.9.9.9/dns-query"]
		);
		for invalid in [
			"servers: []",
			"servers: [8.8.8.8]\nexclude: ['::ffff:8.8.8.8']",
			"additional: [bogus]",
			"exclude: [none]",
			"mode: unknown",
			"unmatched: true",
		] {
			assert!(list(invalid).is_err(), "{invalid}");
		}
		Ok(())
	}

	#[tokio::test]
	async fn provider_failure_is_local_and_recovery_needs_no_background_task() -> Result<()> {
		let config: Dns = noyalib::from_str("servers: [1.1.1.1, 8.8.8.8]")?;
		let first = Resolver::new(config.endpoints()?);
		let second = Resolver::new(config.endpoints()?);
		let preferred: IpAddr = "1.1.1.1".parse()?;
		let fallback: IpAddr = "8.8.8.8".parse()?;
		let response = first
			.attempt(|provider| async move {
				ensure!(provider.ip != preferred, "fixture transport failure");
				Ok(Some(provider.ip))
			})
			.await?;
		assert_eq!(response, fallback);
		let succeed = |provider: &Endpoint| std::future::ready(Ok(Some(provider.ip)));
		assert_eq!(first.attempt(succeed).await?, fallback);
		assert_eq!(second.attempt(succeed).await?, preferred);
		first.blocked.lock().unwrap()[0] = Some(Instant::now());
		assert_eq!(first.attempt(succeed).await?, preferred);
		assert!(first.blocked.lock().unwrap().iter().all(Option::is_none));
		Ok(())
	}

	#[tokio::test]
	async fn recovery_forgets_provider_failures_and_both_dns_caches() -> Result<()> {
		let resolver = two_servers()?;
		let mut query = Message::new(0, MessageType::Query, OpCode::Query);
		query.add_query(Query::query(
			Name::from_ascii("query.example.")?,
			RecordType::A,
		));
		let serve = |ep: &Endpoint, msg: &Message| {
			ensure!(ep.ip == resolver.servers[1].ip, "provider offline");
			let mut answer = reply_to(msg, ResponseCode::NoError);
			if msg.queries[0].query_type == RecordType::A {
				answer.add_answer(Record::from_rdata(
					msg.queries[0].name.clone(),
					45,
					RData::A(A::new(192, 0, 2, 1)),
				));
			}
			Ok(answer)
		};
		resolver.forward_with(&query, serve).await?;
		resolver.lookup_with("query.example", serve).await?;
		assert!(resolver.blocked.lock().unwrap()[0].is_some());
		assert_eq!(resolver.cache.lock().unwrap().len(), 1);
		assert_eq!(resolver.replies.lock().unwrap().len(), 1);
		// Старая попытка завершается ошибкой уже после переключения сети.
		let failed = resolver
			.attempt::<(), _>(|_| async {
				resolver.recover();
				anyhow::bail!("old socket")
			})
			.await;
		assert!(failed.is_err());
		assert!(resolver.blocked.lock().unwrap().iter().all(Option::is_none));
		assert!(resolver.cache.lock().unwrap().is_empty());
		assert!(resolver.replies.lock().unwrap().is_empty());
		assert!(resolver.last.lock().unwrap().is_none());
		Ok(())
	}

	#[tokio::test]
	async fn nxdomain_is_a_valid_resolver_response() -> Result<()> {
		let resolver = Resolver::new(Dns::default().endpoints()?);
		let q = Query::query(Name::from_ascii("absent.invalid.")?, RecordType::A);
		let mut m = Message::error_msg(0, OpCode::Query, ResponseCode::NXDomain);
		m.add_query(q.clone());
		let answer = resolver
			.attempt(|ep| {
				assert_eq!(ep.ip.to_string(), "1.1.1.1");
				std::future::ready(check_reply(&q, &m).map(|_| Some(m.clone())))
			})
			.await?;
		assert_eq!(answer.response_code, ResponseCode::NXDomain);
		assert!(addresses(&q, answer).is_err());
		assert!(resolver.blocked.lock().unwrap().iter().all(Option::is_none));
		Ok(())
	}

	impl<F: Fn(&Endpoint, &Message) -> Result<Message>> Transport for F {
		async fn query(&self, endpoint: &Endpoint, message: &Message) -> Result<Message> {
			self(endpoint, message)
		}
	}

	fn two_servers() -> Result<Resolver> {
		let config: Dns = noyalib::from_str("servers: [1.1.1.1, 8.8.8.8]")?;
		Ok(Resolver::new(config.endpoints()?))
	}

	fn reply_to(msg: &Message, code: ResponseCode) -> Message {
		let mut reply = Message::error_msg(0, OpCode::Query, code);
		reply.queries.clone_from(&msg.queries);
		reply
	}

	#[tokio::test]
	async fn clearing_cache_discards_replies_already_in_flight() -> Result<()> {
		let resolver = two_servers()?;
		let mut message = Message::new(0, MessageType::Query, OpCode::Query);
		message.add_query(Query::query(
			Name::from_ascii("old.example.")?,
			RecordType::A,
		));
		let reply = resolver
			.forward_with(&message, |_: &Endpoint, msg: &Message| {
				resolver.clear();
				let mut reply = reply_to(msg, ResponseCode::NoError);
				reply.add_answer(Record::from_rdata(
					msg.queries[0].name.clone(),
					45,
					RData::A(A::new(192, 0, 2, 1)),
				));
				Ok(reply)
			})
			.await?;
		assert_eq!(Message::from_vec(&reply)?.answers.len(), 1);
		assert!(resolver.replies.lock().unwrap().is_empty());
		Ok(())
	}

	#[tokio::test(start_paused = true)]
	async fn lookup_keeps_a_when_aaaa_times_out_without_extending_ttl() -> Result<()> {
		struct SlowV6;
		impl Transport for SlowV6 {
			async fn query(&self, _: &Endpoint, msg: &Message) -> Result<Message> {
				let question = &msg.queries[0];
				if question.query_type == RecordType::AAAA {
					return std::future::pending().await;
				}
				let mut reply = reply_to(msg, ResponseCode::NoError);
				reply.add_answer(Record::from_rdata(
					question.name.clone(),
					1,
					RData::A(A::new(192, 0, 2, 1)),
				));
				Ok(reply)
			}
		}
		let resolver = two_servers()?;
		let ips = resolver.lookup_with("dual.example", SlowV6).await?;
		assert_eq!(ips, vec!["192.0.2.1".parse::<IpAddr>()?]);
		assert!(resolver.blocked.lock().unwrap().iter().all(Option::is_none));
		let cache = resolver.cache.lock().unwrap();
		assert!(cache["dual.example"].get().unwrap().until <= Instant::now());
		Ok(())
	}

	#[tokio::test]
	async fn doh_forward_retries_servfail_without_blocking_or_caching() -> Result<()> {
		let resolver = two_servers()?;
		let mut message = Message::new(0, MessageType::Query, OpCode::Query);
		message.add_query(Query::query(
			Name::from_ascii("query.example.")?,
			RecordType::TXT,
		));
		let calls = Mutex::new(Vec::new());
		let data = resolver
			.forward_with(&message, |server: &Endpoint, query: &Message| {
				calls.lock().unwrap().push(server.ip);
				let code = if server.ip == resolver.servers[0].ip {
					ResponseCode::ServFail
				} else {
					ResponseCode::NXDomain
				};
				Ok(reply_to(query, code))
			})
			.await?;
		assert_eq!(
			Message::from_vec(&data)?.response_code,
			ResponseCode::NXDomain
		);
		assert_eq!(
			*calls.lock().unwrap(),
			[resolver.servers[0].ip, resolver.servers[1].ip]
		);
		assert!(resolver.blocked.lock().unwrap().iter().all(Option::is_none));
		assert!(resolver.replies.lock().unwrap().is_empty());

		let failed = resolver
			.forward_with(&message, |_: &Endpoint, msg: &Message| {
				Ok(reply_to(msg, ResponseCode::ServFail))
			})
			.await;
		assert!(failed.is_err());
		assert!(resolver.blocked.lock().unwrap().iter().all(Option::is_none));
		assert!(resolver.replies.lock().unwrap().is_empty());

		let data = resolver
			.forward_with(&message, |server: &Endpoint, query: &Message| {
				assert_eq!(server.ip, resolver.servers[0].ip);
				Ok(reply_to(query, ResponseCode::NXDomain))
			})
			.await?;
		assert_eq!(
			Message::from_vec(&data)?.response_code,
			ResponseCode::NXDomain
		);
		Ok(())
	}

	#[tokio::test]
	async fn doh_lookup_retries_transport_failure_with_no_other_addresses() -> Result<()> {
		let resolver = two_servers()?;
		let ips = resolver
			.lookup_with("dual.example", |server: &Endpoint, msg: &Message| {
				let mut answer = reply_to(msg, ResponseCode::NoError);
				if msg.queries[0].query_type == RecordType::A {
					ensure!(server.ip == resolver.servers[1].ip, "IPv4 query failed");
					answer.add_answer(Record::from_rdata(
						msg.queries[0].name.clone(),
						45,
						RData::A(A::new(192, 0, 2, 1)),
					));
				}
				Ok(answer)
			})
			.await?;
		assert_eq!(ips, vec!["192.0.2.1".parse::<IpAddr>()?]);
		assert!(resolver.blocked.lock().unwrap().iter().all(Option::is_none));
		Ok(())
	}

	#[tokio::test]
	async fn doh_lookup_retries_servfail_and_preserves_partial_answers() -> Result<()> {
		for second_code in [ResponseCode::ServFail, ResponseCode::NoError] {
			let resolver = two_servers()?;
			let ips = resolver
				.lookup_with("query.example", |server: &Endpoint, msg: &Message| {
					let question = &msg.queries[0];
					if server.ip == resolver.servers[0].ip {
						return Ok(reply_to(
							msg,
							if question.query_type == RecordType::A {
								ResponseCode::ServFail
							} else {
								second_code
							},
						));
					}
					let mut answer = reply_to(msg, ResponseCode::NoError);
					if question.query_type == RecordType::A {
						answer.add_answer(Record::from_rdata(
							question.name.clone(),
							45,
							RData::A(A::new(192, 0, 2, 1)),
						));
					}
					Ok(answer)
				})
				.await?;
			assert_eq!(ips, vec!["192.0.2.1".parse::<IpAddr>()?]);
			assert!(resolver.blocked.lock().unwrap().iter().all(Option::is_none));
		}
		let resolver = two_servers()?;
		let value = resolver
			.lookup_with("partial.example", |server: &Endpoint, msg: &Message| {
				assert_eq!(server.ip, resolver.servers[0].ip);
				let question = &msg.queries[0];
				if question.query_type == RecordType::AAAA {
					return Ok(reply_to(msg, ResponseCode::ServFail));
				}
				let mut reply = reply_to(msg, ResponseCode::NoError);
				reply.add_answer(Record::from_rdata(
					question.name.clone(),
					45,
					RData::A(A::new(192, 0, 2, 2)),
				));
				Ok(reply)
			})
			.await?;
		assert_eq!(value, vec!["192.0.2.2".parse::<IpAddr>()?]);
		Ok(())
	}
}
