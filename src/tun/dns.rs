use super::{AppMatch, Path, Router};
use crate::{net, smart_dns::wire};
use anyhow::{Result, ensure};
use futures_util::{StreamExt, stream::FuturesUnordered};
use hickory_proto::{
	op::{Edns, Message, ResponseCode},
	rr::{DNSClass, RData, RecordType},
};
use ipstack::IpStackTcpStream;
use std::{collections::HashMap, net::IpAddr, sync::Mutex, time::Duration};
use tokio::{
	io::AsyncWriteExt,
	time::{Instant, timeout},
};

const MAX_IPS: usize = 8192;
const MAX_TTL: u32 = 300;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(super) struct Binding {
	pub route: usize,
	pub listed: bool,
}

// Для одного IP достаточно знать самый долгий маршрут и срок последнего
// пересекающегося маршрута. До истечения пересечения IP неоднозначен.
struct Lease<T> {
	route: T,
	until: Instant,
	conflict: Instant,
}

#[derive(Default)]
pub(super) struct Cache<T>(Mutex<HashMap<IpAddr, Lease<T>>>);

impl<T: Copy + Eq> Cache<T> {
	pub(super) fn lookup(&self, ip: IpAddr) -> Result<Option<T>> {
		let leases = self.0.lock().unwrap();
		let now = Instant::now();
		let Some(entry) = leases.get(&ip.to_canonical()).filter(|e| e.until > now) else {
			return Ok(None);
		};
		ensure!(entry.conflict <= now, "conflicting TUN domain routes");
		Ok(Some(entry.route))
	}

	fn remember(&self, routes: HashMap<IpAddr, T>, ttl: u32) -> Result<()> {
		let mut leases = self.0.lock().unwrap();
		let now = Instant::now();
		if leases.len() + routes.len() > MAX_IPS {
			// Вытеснение ещё действующего маршрута могло бы незаметно открыть direct.
			leases.retain(|_, entry| entry.until > now);
			let extra = routes.keys().filter(|ip| !leases.contains_key(*ip)).count();
			ensure!(leases.len() + extra <= MAX_IPS, "TUN DNS table is full");
		}
		let until = now + Duration::from_secs(ttl.clamp(1, MAX_TTL).into());
		for (ip, route) in routes {
			let entry = leases.entry(ip).or_insert(Lease {
				route,
				until,
				conflict: now,
			});
			if route == entry.route {
				entry.until = entry.until.max(until);
			} else if until > entry.until {
				*entry = Lease {
					route,
					until,
					conflict: entry.until,
				};
			} else {
				entry.conflict = entry.conflict.max(until);
			}
		}
		Ok(())
	}
}

fn finish(
	router: &Router,
	host: &str,
	query: &Message,
	bytes: Vec<u8>,
	max: usize,
) -> Result<Vec<u8>> {
	if bytes.len() > max {
		let answer = Message::from_vec(&bytes)?;
		return Ok(wire::response(query, answer.response_code)
			.truncate()
			.to_vec()?);
	}
	if !router.has_domains() {
		return Ok(bytes);
	}
	let mut answer = Message::from_vec(&bytes)?;
	let question = &query.queries[0];
	let (ips, ttl) = if answer.response_code == ResponseCode::NoError
		&& matches!(question.query_type, RecordType::A | RecordType::AAAA)
	{
		net::doh::addresses(question, answer.clone())?
	} else {
		(Vec::new(), 0)
	};
	let routes: HashMap<_, _> = ips
		.into_iter()
		.map(|ip| {
			let ip = ip.to_canonical();
			(ip, router.binding(host, ip))
		})
		.collect();
	// CNAME без конечного адреса заставит клиента повторить запрос уже для
	// другого имени, у которого может оказаться другой маршрут.
	if routes.is_empty()
		&& answer
			.answers
			.iter()
			.any(|r| r.name == question.name && r.data.record_type() == RecordType::CNAME)
	{
		return Ok(wire::response(query, answer.response_code).to_vec()?);
	}
	let mut owner = question.name.clone();
	let mut aliases = Vec::new();
	if !routes.is_empty() {
		// addresses проверил однозначность цепочки, её длину и отсутствие циклов.
		while let Some(next) = answer.answers.iter().find_map(|r| match &r.data {
			RData::CNAME(target) if r.dns_class == DNSClass::IN && r.name == owner => {
				Some(target.0.clone())
			}
			_ => None,
		}) {
			aliases.push(owner);
			owner = next;
		}
	}
	let ttl = ttl.min(MAX_TTL);
	answer.answers.retain_mut(|r| {
		if r.dns_class != DNSClass::IN {
			return false;
		}
		let ty = r.data.record_type();
		match ty {
			RecordType::CNAME if aliases.contains(&r.name) => r.ttl = r.ttl.min(ttl),
			RecordType::CNAME | RecordType::DNAME | RecordType::HTTPS | RecordType::SVCB => {
				return false;
			}
			RecordType::RRSIG => return r.name == owner || aliases.contains(&r.name),
			_ if r.name != owner || ty != question.query_type => return false,
			RecordType::A | RecordType::AAAA if routes.is_empty() => return false,
			RecordType::A | RecordType::AAAA => r.ttl = ttl,
			_ => (),
		}
		true
	});
	answer.additionals.clear();
	answer.authorities.retain(|r| {
		let ty = r.data.record_type();
		r.dns_class == DNSClass::IN
			&& (ty.is_soa() || ty.is_dnssec())
			&& r.name.zone_of(&question.name)
	});
	let out = answer.to_vec()?;
	ensure!(out.len() <= max, "oversized TUN DNS response");
	if !routes.is_empty() {
		router.dns.remember(routes, ttl)?;
	}
	Ok(out)
}

async fn answer(
	router: &Router,
	mut query: Message,
	udp: Option<usize>,
	app: AppMatch,
) -> Result<Vec<u8>> {
	let id = query.id;
	query.metadata.id = 0;
	let q = &query.queries[0];
	let result = async {
		if q.query_class != DNSClass::IN || matches!(u16::from(q.query_type), 0 | 41 | 249..=255) {
			return Ok(wire::response(&query, ResponseCode::Refused).to_vec()?);
		}
		if router.has_domains()
			&& matches!(
				q.query_type,
				RecordType::CNAME | RecordType::DNAME | RecordType::HTTPS | RecordType::SVCB
			) {
			return Ok(wire::response(&query, ResponseCode::NoError).to_vec()?);
		}
		let name = q.name.to_ascii();
		let host = name.trim_end_matches('.').to_ascii_lowercase();
		let index = router.domain(&host);
		let bytes = match &router.split {
			Some(split) if split.path(split.domain(&host), app, index) == Path::Direct => {
				split
					.resolver
					.forward(&query, split.platform.clone())
					.await?
			}
			_ => router.net(index).forward_dns(&query).await?,
		};
		let max = udp.map_or(usize::from(u16::MAX), |mtu| {
			mtu.min(usize::from(
				query.edns.as_ref().map_or(512, Edns::max_payload),
			))
		});
		finish(router, &host, &query, bytes, max)
	};
	let mut bytes = match timeout(net::CONNECT_TIMEOUT + Duration::from_secs(5), result).await {
		Ok(Ok(bytes)) => bytes,
		_ => wire::response(&query, ResponseCode::ServFail).to_vec()?,
	};
	bytes[..2].copy_from_slice(&id.to_be_bytes());
	Ok(bytes)
}

pub(super) async fn tcp(
	mut stream: IpStackTcpStream,
	router: &Router,
	app: AppMatch,
) -> Result<()> {
	while let Some(data) = wire::frame(&mut stream).await? {
		let bytes = answer(router, wire::parse_query(&data)?, None, app).await?;
		timeout(
			Duration::from_secs(10),
			stream.write_all(&wire::prefixed(&bytes)?),
		)
		.await??;
	}
	Ok(())
}

pub(super) async fn udp(
	mut stream: super::Datagram,
	router: &Router,
	mtu: u16,
	flow: super::Flow,
) -> Result<()> {
	let max = usize::from(mtu).saturating_sub(if stream.peer_addr().is_ipv4() { 28 } else { 48 });
	let mut buf = vec![0; wire::MAX_QUERY + 1];
	let mut pending = FuturesUnordered::new();
	loop {
		tokio::select! {
			Some(result) = pending.next() => {
				let bytes: Vec<u8> = result?;
				ensure!(stream.write(&bytes).await? == bytes.len(), "short TUN DNS datagram");
			}
			n = stream.read(&mut buf) => {
				let n = match n {
					Ok(0) => continue,
					Err(e) if e.kind() == std::io::ErrorKind::TimedOut => return Ok(()),
					other => other?,
				};
				if pending.len() < 8 && let Ok(query) = wire::parse_query(&buf[..n]) {
					let app = match &router.split {
						Some(split) => split.owner(flow).await,
						None => AppMatch::No,
					};
					pending.push(answer(router, query, Some(max), app));
				}
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::tun::{Direct, Flow, Options, Split, SplitMode, SplitPlatform, SplitRules};
	use hickory_proto::{
		op::{MessageType, OpCode, Query},
		rr::{
			Name, Record,
			rdata::{A, AAAA, CNAME},
		},
	};
	use std::net::{Ipv4Addr, SocketAddr};
	use std::sync::{
		Arc,
		atomic::{AtomicUsize, Ordering},
	};
	use tokio::{
		io::{AsyncBufReadExt, AsyncReadExt, BufReader},
		net::TcpListener,
		time::advance,
	};

	fn router(local: SocketAddr, proxy: SocketAddr) -> Result<Router> {
		let cfg = crate::parse(&crate::engine::document(&format!(
			r#"
dns: {{servers: ['1.1.1.1']}}
upstreams:
- {{name: first, type: http, address: '{local}'}}
- {{name: second, type: http, address: '{proxy}'}}
listeners:
- {{name: local, type: mixed, listen: '127.0.0.1:7801', via: [first]}}
- {{name: proxy, type: socks5, listen: '127.0.0.1:7802', via: [second]}}
"#
		))?)?;
		Router::new(
			cfg,
			&Options {
				listener: "local".into(),
				sources: vec!["10.77.0.2/32".parse()?],
				routes: vec!["example.org=proxy".into(), "198.51.100.0/24=proxy".into()],
				exclude: vec![],
				mtu: 1500,
			},
		)
	}

	fn query(kind: RecordType) -> Message {
		let mut msg = Message::new(0, MessageType::Query, OpCode::Query);
		msg.metadata.recursion_desired = true;
		msg.add_query(Query::query(
			Name::from_ascii("MeDia.Example.Org.").unwrap(),
			kind,
		));
		msg
	}

	#[derive(Default)]
	struct Offline(AtomicUsize);

	#[async_trait::async_trait]
	impl SplitPlatform for Offline {
		async fn app_match(&self, _: Flow) -> AppMatch {
			AppMatch::Unknown
		}
		async fn tcp(&self, dst: SocketAddr) -> Result<Direct<tokio::net::TcpSocket>> {
			assert_eq!(dst, "1.1.1.1:443".parse()?);
			self.0.fetch_add(1, Ordering::SeqCst);
			anyhow::bail!("offline")
		}
		async fn udp(&self, _: SocketAddr) -> Result<Direct<tokio::net::UdpSocket>> {
			panic!("DNS may only use DoH")
		}
	}

	fn split(platform: Arc<Offline>, mode: SplitMode) -> Result<Split> {
		let dns = serde_json::from_str(r#"{"servers":["1.1.1.1"]}"#)?;
		Ok(Split {
			rules: SplitRules::parse(
				mode,
				true,
				"media.Example.org.\n203.0.113.0/24\n2001:db8::1",
			)?,
			platform,
			resolver: net::doh::DirectDns::new(&dns)?,
		})
	}

	#[tokio::test(start_paused = true)]
	async fn split_domains_share_the_vpn_exit_but_conflict_on_direct() -> Result<()> {
		let mut router = router("127.0.0.1:9001".parse()?, "127.0.0.1:9002".parse()?)?;
		let ip = "192.0.2.42".parse()?;
		router.split = Some(split(Arc::new(Offline::default()), SplitMode::Include)?);
		let record = |host: &str, ttl| -> Result<()> {
			let mut q = query(RecordType::A);
			q.queries[0].name = Name::from_ascii(format!("{host}."))?;
			let mut a = wire::response(&q, ResponseCode::NoError);
			a.add_answer(Record::from_rdata(
				q.queries[0].name.clone(),
				ttl,
				RData::A(A::new(192, 0, 2, 42)),
			));
			finish(&router, host, &q, a.to_vec()?, 512)?;
			Ok(())
		};
		record("video.media.example.org", 5)?;
		assert_eq!(router.path(ip, AppMatch::No)?, Path::Tunnel(1));
		assert_eq!(
			router.path("203.0.113.9".parse()?, AppMatch::No)?,
			Path::Tunnel(0)
		);
		assert_eq!(
			router.path("2001:db8::1".parse()?, AppMatch::No)?,
			Path::Tunnel(0)
		);
		assert_eq!(
			router.path("2001:db8::2".parse()?, AppMatch::No)?,
			Path::Direct
		);
		assert_eq!(
			router.path("2001:db8::2".parse()?, AppMatch::Unknown)?,
			Path::Tunnel(0)
		);
		record("other.example.org", 60)?;
		assert!(router.path(ip, AppMatch::No).is_err());
		advance(Duration::from_secs(5)).await;
		assert_eq!(router.path(ip, AppMatch::No)?, Path::Direct);
		assert_eq!(router.path(ip, AppMatch::Yes)?, Path::Tunnel(1));
		Ok(())
	}

	#[tokio::test]
	async fn split_dns_does_not_retry_a_failed_tunnel_on_direct_or_vice_versa() -> Result<()> {
		let local = TcpListener::bind("127.0.0.1:0").await?;
		let proxy = TcpListener::bind("127.0.0.1:0").await?;
		let mut router = router(local.local_addr()?, proxy.local_addr()?)?;
		let platform = Arc::new(Offline::default());
		router.split = Some(split(platform.clone(), SplitMode::Include)?);
		let serve = async {
			let mut stream = BufReader::new(proxy.accept().await?.0);
			let mut request = String::new();
			stream.read_line(&mut request).await?;
			assert_eq!(request, "CONNECT 1.1.1.1:443 HTTP/1.1\r\n");
			stream
				.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n")
				.await?;
			Ok::<_, anyhow::Error>(())
		};
		let (result, _) = timeout(Duration::from_secs(3), async {
			tokio::try_join!(
				answer(&router, query(RecordType::A), None, AppMatch::No),
				serve
			)
		})
		.await??;
		assert_eq!(
			Message::from_vec(&result)?.response_code,
			ResponseCode::ServFail
		);
		assert_eq!(platform.0.load(Ordering::SeqCst), 0);
		let mut other = query(RecordType::A);
		other.queries[0].name = Name::from_ascii("other.example.net.")?;
		let result = answer(&router, other, None, AppMatch::No).await?;
		assert_eq!(
			Message::from_vec(&result)?.response_code,
			ResponseCode::ServFail
		);
		assert_eq!(platform.0.load(Ordering::SeqCst), 1);
		assert!(
			timeout(Duration::from_millis(50), local.accept())
				.await
				.is_err()
		);
		Ok(())
	}

	#[tokio::test(start_paused = true)]
	async fn shared_ip_stays_blocked_until_all_other_routes_expire() -> Result<()> {
		let ip = "192.0.2.1".parse()?;
		let mapped = "::ffff:192.0.2.1".parse()?;
		let cache = Cache::default();
		let remember = |route, ttl| cache.remember(HashMap::from([(ip, route)]), ttl);
		remember(0, 60)?;
		remember(0, 2)?;
		assert_eq!(cache.lookup(mapped)?, Some(0));
		remember(1, 20)?;
		remember(2, 10)?;
		remember(1, 90)?;
		remember(2, 5)?;
		assert!(cache.lookup(mapped).is_err());
		advance(Duration::from_secs(59)).await;
		assert!(cache.lookup(ip).is_err());
		advance(Duration::from_secs(1)).await;
		assert_eq!(cache.lookup(ip)?, Some(1));
		advance(Duration::from_secs(30)).await;
		assert_eq!(cache.lookup(mapped)?, None);
		remember(3, 0)?;
		assert_eq!(cache.lookup(ip)?, Some(3));
		advance(Duration::from_secs(1)).await;
		assert_eq!(cache.lookup(ip)?, None);
		Ok(())
	}

	#[tokio::test(start_paused = true)]
	async fn full_cache_keeps_live_routes_and_rejects_the_whole_answer() -> Result<()> {
		let cache = Cache::default();
		let first = IpAddr::V4(Ipv4Addr::UNSPECIFIED);
		let extra = "2001:db8::1".parse()?;
		cache.remember(
			(0..MAX_IPS as u32)
				.map(|i| (IpAddr::V4(i.into()), 1))
				.collect(),
			u32::MAX,
		)?;
		assert!(
			cache
				.remember(HashMap::from([(first, 2), (extra, 2)]), 9)
				.is_err()
		);
		assert_eq!(cache.lookup(first)?, Some(1));
		assert_eq!(cache.lookup(extra)?, None);
		cache.remember(HashMap::from([(first, 2)]), 30)?;
		assert!(cache.lookup(first).is_err());
		advance(Duration::from_secs(MAX_TTL.into())).await;
		cache.remember(HashMap::from([(extra, 2)]), 9)?;
		assert_eq!(cache.lookup(first)?, None);
		assert_eq!(cache.lookup(extra)?, Some(2));
		Ok(())
	}

	#[tokio::test(start_paused = true)]
	async fn only_answers_for_the_requested_name_and_aliases_set_a_route() -> Result<()> {
		let router = router("127.0.0.1:9001".parse()?, "127.0.0.1:9002".parse()?)?;
		let q = query(RecordType::A);
		let ip: IpAddr = "192.0.2.42".parse()?;
		let alias = Name::from_ascii("edge.example.net.")?;
		let mut a = wire::response(&q, ResponseCode::NoError);
		a.add_answer(Record::from_rdata(
			alias.clone(),
			90,
			RData::A(A::new(192, 0, 2, 42)),
		));
		a.add_answer(Record::from_rdata(
			q.queries[0].name.clone(),
			5,
			RData::CNAME(CNAME(alias)),
		));
		a.add_answer(Record::from_rdata(
			Name::from_ascii("wrong.example.")?,
			60,
			RData::A(A::new(192, 0, 2, 43)),
		));
		a.add_answer(Record::from_rdata(
			Name::from_ascii("same-ip.example.")?,
			60,
			RData::A(A::new(192, 0, 2, 42)),
		));
		let unrelated = Record::from_rdata(
			Name::from_ascii("unrelated.example.")?,
			60,
			RData::CNAME(CNAME(Name::from_ascii("edge.example.net.")?)),
		);
		a.add_answer(unrelated.clone());
		a.add_authority(unrelated.clone());
		a.add_additional(unrelated);
		let result =
			Message::from_vec(&finish(&router, "media.example.org", &q, a.to_vec()?, 512)?)?;
		assert_eq!(result.answers.len(), 2);
		assert!(result.authorities.is_empty() && result.additionals.is_empty());
		assert_eq!(
			result.answers[0].name,
			Name::from_ascii("edge.example.net.")?
		);
		assert_eq!(result.answers[1].name, q.queries[0].name);
		assert!(result.answers.iter().all(|r| r.ttl == 5));
		assert_eq!(
			router.dns.lookup(ip)?.map(|b| b.route),
			Some(router.domain("media.example.org"))
		);
		assert_eq!(router.dns.lookup("192.0.2.43".parse()?)?, None);

		let mut q = query(RecordType::AAAA);
		q.queries[0].name = Name::from_ascii("public.example.net.")?;
		let mut a = wire::response(&q, ResponseCode::NoError);
		a.add_answer(Record::from_rdata(
			q.queries[0].name.clone(),
			600,
			RData::AAAA(AAAA("::ffff:192.0.2.42".parse()?)),
		));
		let bytes = finish(&router, "public.example.net", &q, a.to_vec()?, 512)?;
		assert_eq!(Message::from_vec(&bytes)?.answers[0].ttl, MAX_TTL);
		assert!(router.dns.lookup(ip).is_err());
		advance(Duration::from_secs(5)).await;
		assert_eq!(
			router.dns.lookup(ip)?.map(|b| b.route),
			Some(router.domain("public.example.net"))
		);
		Ok(())
	}

	#[tokio::test]
	async fn cname_only_never_exposes_an_alias_with_a_different_route() -> Result<()> {
		let router = router("127.0.0.1:9001".parse()?, "127.0.0.1:9002".parse()?)?;
		assert_ne!(
			router.domain("media.example.org"),
			router.domain("edge.example.net")
		);
		for kind in [RecordType::A, RecordType::AAAA, RecordType::TXT] {
			let q = query(kind);
			let alias = Name::from_ascii("edge.example.net.")?;
			for code in [ResponseCode::NoError, ResponseCode::NXDomain] {
				let mut a = wire::response(&q, code);
				a.metadata.authentic_data = true;
				a.add_answer(Record::from_rdata(
					q.queries[0].name.clone(),
					60,
					RData::CNAME(CNAME(alias.clone())),
				));
				a.add_additional(Record::from_rdata(
					alias.clone(),
					60,
					RData::A(A::new(192, 0, 2, 42)),
				));
				let bytes = finish(&router, "media.example.org", &q, a.to_vec()?, 512)?;
				let result = Message::from_vec(&bytes)?;
				assert_eq!(result.response_code, code);
				assert!(!result.authentic_data);
				assert_eq!(result.queries, q.queries);
				assert!(result.answers.is_empty() && result.additionals.is_empty());
			}
		}
		assert!(router.dns.0.lock().unwrap().is_empty());
		Ok(())
	}

	#[tokio::test]
	async fn truncated_or_invalid_replies_never_populate_the_cache() -> Result<()> {
		let router = router("127.0.0.1:9001".parse()?, "127.0.0.1:9002".parse()?)?;
		let mut q = query(RecordType::A);
		q.queries[0].name = Name::from_ascii("unlisted.example.net.")?;
		let mut a = wire::response(&q, ResponseCode::NoError);
		for n in 1..=42 {
			a.add_answer(Record::from_rdata(
				q.queries[0].name.clone(),
				60,
				RData::A(A::new(198, 51, 100, n)),
			));
		}
		let run =
			|msg: &Message, max| finish(&router, "unlisted.example.net", &q, msg.to_vec()?, max);
		let truncated = Message::from_vec(&run(&a, 512)?)?;
		assert!(truncated.truncation && truncated.answers.is_empty());
		assert_eq!(truncated.queries, q.queries);
		let ip = "198.51.100.1".parse()?;
		assert_eq!(router.dns.lookup(ip)?, None);
		a.metadata.id = 1;
		assert!(run(&a, 1232).is_err());
		assert_eq!(router.dns.lookup(ip)?, None);
		a.metadata.id = 0;
		assert_eq!(Message::from_vec(&run(&a, 1232)?)?.answers.len(), 42);
		assert_eq!(
			router.dns.lookup(ip)?.map(|b| b.route),
			Some(router.domain("media.example.org"))
		);
		for kind in [
			RecordType::CNAME,
			RecordType::DNAME,
			RecordType::HTTPS,
			RecordType::SVCB,
		] {
			let answer =
				Message::from_vec(&answer(&router, query(kind), None, AppMatch::No).await?)?;
			assert_eq!(answer.response_code, ResponseCode::NoError);
			assert!(answer.answers.is_empty());
		}
		Ok(())
	}

	#[tokio::test]
	async fn tcp_intercept_handles_two_questions_on_one_connection() -> Result<()> {
		use etherparse::{PacketBuilder, TcpSlice};
		async fn segment(peer: &mut tokio::io::DuplexStream) -> Result<Vec<u8>> {
			let mut ip = [0; 20];
			peer.read_exact(&mut ip).await?;
			assert_eq!(ip[0], 0x45);
			let len = u16::from_be_bytes([ip[2], ip[3]]);
			let mut data = vec![0; usize::from(len) - ip.len()];
			peer.read_exact(&mut data).await?;
			Ok(data)
		}

		let router = router("127.0.0.1:9001".parse()?, "127.0.0.1:9002".parse()?)?;
		let (device, mut peer) = tokio::io::duplex(1500);
		let mut stack = ipstack::IpStack::new(ipstack::IpStackConfig::default(), device);
		let serve = async {
			let ipstack::IpStackStream::Tcp(stream) = stack.accept().await? else {
				anyhow::bail!("expected TCP")
			};
			tcp(stream, &router, AppMatch::No).await
		};
		let verify = async {
			let packet = |seq| {
				PacketBuilder::ipv4([10, 77, 0, 2], [203, 0, 113, 53], 64).tcp(
					40123,
					53,
					seq,
					u16::MAX,
				)
			};
			let mut syn = vec![];
			packet(42).syn().write(&mut syn, &[])?;
			peer.write_all(&syn).await?;
			let reply = segment(&mut peer).await?;
			let syn_ack = TcpSlice::from_slice(&reply)?;
			assert!(syn_ack.syn() && syn_ack.ack());
			let mut frames = vec![];
			let mut expected = vec![];
			for (id, kind) in [(42, RecordType::SVCB), (321, RecordType::HTTPS)] {
				let mut q = query(kind);
				q.metadata.id = id;
				frames.extend(wire::prefixed(&q.to_vec()?)?);
				expected.extend(wire::prefixed(
					&wire::response(&q, ResponseCode::NoError).to_vec()?,
				)?);
			}
			let mut request = vec![];
			packet(43)
				.ack(syn_ack.sequence_number().wrapping_add(1))
				.psh()
				.write(&mut request, &frames)?;
			peer.write_all(&request).await?;
			let mut received = vec![];
			while received.len() < expected.len() {
				let part = segment(&mut peer).await?;
				received.extend_from_slice(TcpSlice::from_slice(&part)?.payload());
			}
			assert_eq!(received, expected);
			Ok::<_, anyhow::Error>(())
		};
		tokio::select! {
			res = serve => {res?; anyhow::bail!("DNS stream closed");}
			res = timeout(Duration::from_secs(3), verify) => res?,
		}
	}

	#[tokio::test]
	async fn udp_intercept_uses_only_the_matching_doh_route_and_restores_id() -> Result<()> {
		let local = TcpListener::bind("127.0.0.1:0").await?;
		let proxy = TcpListener::bind("127.0.0.1:0").await?;
		let router = router(local.local_addr()?, proxy.local_addr()?)?;
		let mut q = query(RecordType::A);
		q.metadata.id = 1742;
		let (device, mut peer) = tokio::io::duplex(1500);
		let mut stack = ipstack::IpStack::new(ipstack::IpStackConfig::default(), device);
		let mut packet = vec![];
		etherparse::PacketBuilder::ipv4([10, 77, 0, 2], [203, 0, 113, 53], 64)
			.udp(40123, 53)
			.write(&mut packet, &q.to_vec()?)?;
		peer.write_all(&packet).await?;
		let serve = async {
			let ipstack::IpStackStream::Udp(stream) = stack.accept().await? else {
				anyhow::bail!("expected UDP")
			};
			router
				.forward(
					ipstack::IpStackStream::Udp(stream),
					1280,
					crate::tun::UdpQueues::new(1280),
				)
				.await
		};
		let verify = async {
			let mut stream = BufReader::new(proxy.accept().await?.0);
			let mut request = String::new();
			stream.read_line(&mut request).await?;
			assert_eq!(request, "CONNECT 1.1.1.1:443 HTTP/1.1\r\n");
			stream
				.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n")
				.await?;
			let mut packet = [0; 1500];
			let n = peer.read(&mut packet).await?;
			assert_eq!(packet[12..16], [203, 0, 113, 53]);
			let answer = Message::from_vec(&packet[28..n])?;
			assert_eq!(answer.id, q.id);
			assert_eq!(answer.queries, q.queries);
			assert_eq!(answer.response_code, ResponseCode::ServFail);
			Ok::<_, anyhow::Error>(())
		};
		tokio::select! {
			res = serve => {res?; anyhow::bail!("DNS stream closed");}
			res = local.accept() => anyhow::bail!("unexpected fallback: {res:?}"),
			res = timeout(Duration::from_secs(3), verify) => res?,
		}
	}
}
