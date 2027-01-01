use super::{
	Service,
	rules::{Route, Rules},
};
use crate::{
	BoxIo,
	proxy::{Reply, error},
};
use anyhow::{Result, ensure};
use axum::body::{Body, to_bytes};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_util::StreamExt;
use hickory_proto::{
	op::{Edns, Message, MessageType, OpCode, ResponseCode},
	rr::{
		DNSClass, RData, Record, RecordType,
		rdata::{A, AAAA},
	},
	serialize::binary::{BinDecodable, BinDecoder},
};
use hyper::{Method, Request, Response, StatusCode, body::Incoming, header, service::service_fn};
use hyper_util::{
	rt::{TokioExecutor, TokioIo, TokioTimer},
	server::conn::auto,
};
use std::{
	convert::Infallible,
	net::{IpAddr, Ipv6Addr, SocketAddr},
	sync::Arc,
	time::Duration,
};
use tokio::{
	io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
	net::{TcpStream, UdpSocket},
	time::timeout,
};

const TYPE: &str = "application/dns-message";
pub(crate) const MAX_QUERY: usize = 4096;
const IDLE: Duration = Duration::from_secs(90);
const IO: Duration = Duration::from_secs(10);

fn decode(bytes: &[u8]) -> Result<Message> {
	let mut reader = BinDecoder::new(bytes);
	let msg = Message::read(&mut reader)?;
	ensure!(reader.is_empty(), "trailing DNS data");
	Ok(msg)
}

pub(crate) fn parse_query(bytes: &[u8]) -> Result<Message> {
	ensure!(bytes.len() <= MAX_QUERY, "DNS request too large");
	let mut msg = decode(bytes)?;
	ensure!(
		msg.message_type == MessageType::Query
			&& msg.op_code == OpCode::Query
			&& !msg.authoritative
			&& !msg.recursion_available
			&& !msg.truncation
			&& msg.response_code == ResponseCode::NoError
			&& msg.queries.len() == 1
			&& msg.answers.is_empty()
			&& msg.authorities.is_empty()
			&& msg.additionals.is_empty()
			&& msg.signature.is_none(),
		"expected one DNS question"
	);
	if let Some(opt) = &mut msg.edns {
		ensure!(opt.version() == 0, "unsupported EDNS version");
		// Не пересылаем подсеть, cookie и прочие параметры конкретного клиента.
		let payload = opt.max_payload().clamp(512, 1232);
		let dnssec = opt.flags().dnssec_ok;
		*opt = Edns::new();
		opt.set_dnssec_ok(dnssec).set_max_payload(payload);
	}
	Ok(msg)
}

pub(crate) fn response(query: &Message, code: ResponseCode) -> Message {
	let mut answer = Message::error_msg(query.id, OpCode::Query, code);
	answer.metadata.recursion_desired = query.recursion_desired;
	answer.metadata.recursion_available = true;
	answer.metadata.checking_disabled = query.checking_disabled;
	answer.queries.clone_from(&query.queries);
	answer.edns.clone_from(&query.edns);
	answer
}

fn local_answer(
	query: &Message,
	selected: bool,
	primary: IpAddr,
	v6: Option<Ipv6Addr>,
) -> Option<Message> {
	let q = &query.queries[0];
	if q.query_class != DNSClass::IN || matches!(u16::from(q.query_type), 0 | 41 | 249..=255) {
		return Some(response(query, ResponseCode::Refused));
	}
	if !selected {
		return None;
	}
	let data = match (q.query_type, primary) {
		(RecordType::A, IpAddr::V4(ip)) => Some(RData::A(A(ip))),
		(RecordType::A, IpAddr::V6(_)) => None,
		(RecordType::AAAA, IpAddr::V6(ip)) => Some(RData::AAAA(AAAA(ip))),
		(RecordType::AAAA, IpAddr::V4(_)) => v6.map(|ip| RData::AAAA(AAAA(ip))),
		// Не выдаём альтернативные адреса и параметры подключения в обход SNI-прокси.
		(RecordType::HTTPS | RecordType::SVCB, _) => None,
		_ => return None,
	};
	let mut answer = response(query, ResponseCode::NoError);
	if let Some(data) = data {
		answer.add_answer(Record::from_rdata(q.name.clone(), 60, data));
	}
	Some(answer)
}

async fn forward(mut query: Message, service: &Service) -> Result<Vec<u8>> {
	let id = query.id;
	query.metadata.id = if service.system {
		Message::query().id
	} else {
		0
	};
	let mut bytes = if service.system {
		system_query(&query, &query.to_vec()?, service.plain).await?
	} else {
		service.net.forward_dns(&query).await?
	};
	bytes[..2].copy_from_slice(&id.to_be_bytes());
	Ok(bytes)
}

// Для смешанных ответов IPv4/IPv6 клиент должен получить один маршрут.
// Соединиться прокси сможет только с адресами, прошедшими проверку в smart_socket.
async fn by_address(
	query: &Message,
	service: &Service,
	rules: &Rules,
	host: &str,
) -> Result<(bool, Option<Vec<u8>>)> {
	let mut a = query.clone();
	a.queries[0].query_type = RecordType::A;
	let mut aaaa = query.clone();
	aaaa.queries[0].query_type = RecordType::AAAA;
	let (v4, v6) = tokio::join!(forward(a.clone(), service), forward(aaaa.clone(), service));
	let parsed = |raw: &Result<Vec<u8>>| {
		raw.as_ref()
			.map_err(|_| anyhow::anyhow!("DNS unavailable"))
			.and_then(|bytes| decode(bytes))
	};
	let (ips, _) =
		crate::net::doh::address_pair(&a.queries[0], parsed(&v4), &aaaa.queries[0], parsed(&v6))?;
	let selected = !ips.is_empty() && rules.route_for(host, &ips) == Route::Proxy;
	let raw = match query.queries[0].query_type {
		_ if selected => None,
		RecordType::A => Some(v4?),
		RecordType::AAAA => Some(v6?),
		_ => None,
	};
	Ok((selected, raw))
}

async fn process(query: &Message, service: &Service) -> Result<(Vec<u8>, bool)> {
	let q = &query.queries[0];
	if q.query_class != DNSClass::IN || matches!(u16::from(q.query_type), 0 | 41 | 249..=255) {
		return Ok((response(query, ResponseCode::Refused).to_vec()?, false));
	}
	let host = q.name.to_ascii();
	let host = host.trim_end_matches('.').to_ascii_lowercase();
	let mut permit = None;
	if host != service.domain
		&& let (Some(rules), Some(ip)) = (&service.rules, service.public_ip)
		&& matches!(
			q.query_type,
			RecordType::A | RecordType::AAAA | RecordType::HTTPS | RecordType::SVCB
		) {
		let (selected, raw) = match rules.domain(&host) {
			Some(route) => (route == Route::Proxy, None),
			None if rules.uses_ip() => {
				permit = Some(service.forward_slots.try_acquire()?);
				by_address(query, service, rules, &host).await?
			}
			None => (rules.decide(&host, None) == Route::Proxy, None),
		};
		if let Some(answer) = local_answer(query, selected, ip, service.public_ipv6) {
			return Ok((answer.to_vec()?, true));
		}
		if let Some(data) = raw {
			return Ok((data, false));
		}
	}
	let _permit = match permit {
		Some(p) => p,
		None => service.forward_slots.try_acquire()?,
	};
	Ok((forward(query.clone(), service).await?, false))
}

async fn reply(query: &Message, service: &Service, size: usize, udp: bool) -> Result<Vec<u8>> {
	let (data, proxied) = match timeout(
		crate::net::CONNECT_TIMEOUT + Duration::from_secs(5),
		process(query, service),
	)
	.await
	{
		Ok(Ok(result)) => result,
		_ => (response(query, ResponseCode::ServFail).to_vec()?, false),
	};
	let data = if udp { limit_udp(query, data)? } else { data };
	service
		.net
		.metrics
		.dns(proxied, data[3] & 15 == 2, size, data.len());
	Ok(data)
}

pub(super) async fn answer(data: &[u8], service: &Service) -> Result<Vec<u8>> {
	reply(&parse_query(data)?, service, data.len(), false).await
}

pub(super) async fn udp_answer(data: &[u8], service: &Service) -> Result<Vec<u8>> {
	let query = parse_query(data)?;
	reply(&query, service, data.len(), true).await
}

fn limit_udp(query: &Message, bytes: Vec<u8>) -> Result<Vec<u8>> {
	let max = usize::from(query.edns.as_ref().map_or(512, Edns::max_payload));
	if bytes.len() <= max {
		return Ok(bytes);
	}
	let mut limited = decode(&bytes)?.truncate();
	limited.metadata.id = query.id;
	let truncated = limited.to_vec()?;
	ensure!(truncated.len() <= max, "truncated response still too large");
	Ok(truncated)
}

fn check_reply(query: &Message, data: &[u8]) -> Result<ResponseCode> {
	let msg = decode(data)?;
	ensure!(
		data.len() <= u16::MAX as usize
			&& msg.id == query.id
			&& msg.message_type == MessageType::Response
			&& msg.op_code == OpCode::Query
			&& !msg.truncation
			&& msg.queries == query.queries,
		"unexpected DNS reply"
	);
	Ok(msg.response_code)
}

#[cfg(unix)]
async fn system_servers() -> Result<Vec<IpAddr>> {
	let config = tokio::fs::read_to_string("/etc/resolv.conf").await?;
	Ok(config
		.lines()
		.filter_map(|line| {
			let mut fields = line.split_whitespace();
			if fields.next()? != "nameserver" {
				return None;
			}
			fields.next()?.parse().ok()
		})
		.take(3)
		.collect())
}

#[cfg(windows)]
async fn system_servers() -> Result<Vec<IpAddr>> {
	tokio::task::spawn_blocking(|| {
		let mut servers = Vec::new();
		for adapter in ipconfig::get_adapters()? {
			if adapter.oper_status() != ipconfig::OperStatus::IfOperStatusUp {
				continue;
			}
			for &ip in adapter.dns_servers() {
				if !servers.contains(&ip) {
					servers.push(ip);
				}
			}
		}
		Ok(servers)
	})
	.await?
}

fn is_listener(server: IpAddr, plain: Option<SocketAddr>) -> Result<bool> {
	let Some(addr) = plain.filter(|addr| addr.port() == 53) else {
		return Ok(false);
	};
	crate::net::points_to_listener(addr, &[server])
}

async fn system_query(query: &Message, raw: &[u8], plain: Option<SocketAddr>) -> Result<Vec<u8>> {
	let servers = system_servers()
		.await?
		.into_iter()
		.take(3)
		.map(|ip| SocketAddr::new(ip, 53));
	system_query_from(servers, query, raw, plain).await
}

async fn system_query_from(
	servers: impl IntoIterator<Item = SocketAddr>,
	query: &Message,
	raw: &[u8],
	plain: Option<SocketAddr>,
) -> Result<Vec<u8>> {
	for addr in servers {
		// После включения локального DNS в ОС собственный адрес может оказаться первым.
		if is_listener(addr.ip(), plain)? {
			continue;
		}
		if let Ok(Ok(reply)) = timeout(Duration::from_secs(3), ask(addr, query, raw)).await
			&& check_reply(query, &reply).is_ok_and(|code| code != ResponseCode::ServFail)
		{
			return Ok(reply);
		}
	}
	anyhow::bail!("no usable response from system DNS")
}

// Раздельные записи двухбайтовой длины и сообщения могут ждать отложенного
// подтверждения TCP. В DoT они также порождают две отдельные записи TLS.
pub(crate) fn prefixed(message: &[u8]) -> Result<Vec<u8>> {
	let len = u16::try_from(message.len())?;
	let mut out = Vec::with_capacity(message.len() + 2);
	out.extend_from_slice(&len.to_be_bytes());
	out.extend_from_slice(message);
	Ok(out)
}

async fn ask(addr: SocketAddr, query: &Message, raw: &[u8]) -> Result<Vec<u8>> {
	let sock = UdpSocket::bind(if addr.is_ipv4() {
		"0.0.0.0:0"
	} else {
		"[::]:0"
	})
	.await?;
	sock.connect(addr).await?;
	sock.send(raw).await?;
	let mut buf = vec![0; MAX_QUERY];
	let n = sock.recv(&mut buf).await?;
	buf.truncate(n);
	ensure!(
		n >= 12 && buf[..2] == query.id.to_be_bytes() && buf[2] & 0x80 != 0,
		"invalid DNS reply"
	);
	if buf[2] & 0x02 == 0 {
		return Ok(buf);
	}
	let mut tcp = TcpStream::connect(addr).await?;
	tcp.write_all(&prefixed(raw)?).await?;
	let mut answer = vec![0; tcp.read_u16().await? as usize];
	tcp.read_exact(&mut answer).await?;
	Ok(answer)
}

pub(crate) async fn frame(reader: &mut (impl AsyncRead + Unpin)) -> Result<Option<Vec<u8>>> {
	let len = match timeout(IDLE, reader.read_u16()).await? {
		Ok(n) => usize::from(n),
		Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
		Err(e) => return Err(e.into()),
	};
	ensure!((12..=MAX_QUERY).contains(&len), "invalid DNS frame size");
	let mut data = vec![0; len];
	timeout(IO, reader.read_exact(&mut data)).await??;
	Ok(Some(data))
}

pub(super) async fn dot(io: BoxIo, service: Arc<Service>) -> Result<()> {
	tcp(io, service).await
}

pub(super) async fn tcp(io: BoxIo, service: Arc<Service>) -> Result<()> {
	let (mut reader, mut writer) = tokio::io::split(io);
	let stop = &service.net.shutdown.stop;
	let requests = async_stream::stream! {
		loop {
			let data = tokio::select! {
				_ = stop.cancelled() => break,
				data = frame(&mut reader) => data,
			};
			match data {
				Ok(Some(bytes)) => yield Ok(bytes),
				Ok(None) => break,
				Err(e) => { yield Err(e); break; }
			}
		}
	};
	// Android может послать несколько вопросов, не дожидаясь предыдущих ответов.
	let stream = requests
		.map(|request| {
			let service = service.clone();
			async move {
				let data = request?;
				answer(&data, &service).await
			}
		})
		.buffer_unordered(8);
	tokio::pin!(stream);
	while let Some(item) = stream.next().await {
		let bytes = item?;
		timeout(IO, async {
			writer.write_all(&prefixed(&bytes)?).await?;
			writer.flush().await?;
			Ok::<_, anyhow::Error>(())
		})
		.await??;
	}
	Ok(())
}

async fn request(req: Request<Body>) -> Result<Vec<u8>, StatusCode> {
	if req.uri().path() != "/dns-query" {
		return Err(StatusCode::NOT_FOUND);
	}
	match *req.method() {
		Method::GET => {
			let query = req
				.uri()
				.query()
				.and_then(|v| v.strip_prefix("dns="))
				.ok_or(StatusCode::BAD_REQUEST)?;
			let data = URL_SAFE_NO_PAD
				.decode(query)
				.map_err(|_| StatusCode::BAD_REQUEST)?;
			if data.len() > MAX_QUERY {
				return Err(StatusCode::PAYLOAD_TOO_LARGE);
			}
			Ok(data)
		}
		Method::POST => {
			let valid = req
				.headers()
				.get(header::CONTENT_TYPE)
				.and_then(|v| v.to_str().ok())
				.and_then(|s| s.split(';').next())
				.is_some_and(|s| s.trim().eq_ignore_ascii_case(TYPE));
			if !valid {
				return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
			}
			let data = timeout(IO, to_bytes(req.into_body(), MAX_QUERY))
				.await
				.map_err(|_| StatusCode::REQUEST_TIMEOUT)?
				.map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
			Ok(data.to_vec())
		}
		_ => Err(StatusCode::METHOD_NOT_ALLOWED),
	}
}

async fn http(req: Request<Incoming>, service: Arc<Service>) -> Result<Reply, Infallible> {
	if !crate::proxy::sni::matches_authority(&req, &service.domain) {
		return Ok(error(StatusCode::MISDIRECTED_REQUEST));
	}
	let data = match request(req.map(Body::new)).await {
		Ok(data) => data,
		Err(status) => return Ok(error(status)),
	};
	let Ok(bytes) = answer(&data, &service).await else {
		return Ok(error(StatusCode::BAD_REQUEST));
	};
	let mut res = Response::new(Body::from(bytes));
	res.headers_mut()
		.insert(header::CONTENT_TYPE, header::HeaderValue::from_static(TYPE));
	res.headers_mut().insert(
		header::CACHE_CONTROL,
		header::HeaderValue::from_static("no-store"),
	);
	Ok(res)
}

pub(super) async fn doh(io: BoxIo, service: Arc<Service>) -> Result<()> {
	let stop = service.net.shutdown.stop.clone();
	let handler = service_fn(move |req| http(req, service.clone()));
	let mut server = auto::Builder::new(TokioExecutor::new());
	server
		.http1()
		.timer(TokioTimer::new())
		.header_read_timeout(IO)
		.max_headers(40)
		.max_buf_size(16384);
	server
		.http2()
		.timer(TokioTimer::new())
		.max_header_list_size(16384)
		.max_concurrent_streams(8);
	let conn = server.serve_connection(TokioIo::new(io), handler);
	tokio::pin!(conn);
	tokio::select! {
		result = &mut conn => result.map_err(anyhow::Error::from_boxed),
		_ = stop.cancelled() => {
			conn.as_mut().graceful_shutdown();
			conn.await.map_err(anyhow::Error::from_boxed)
		}
		_ = tokio::time::sleep(Duration::from_secs(300)) => {
			conn.as_mut().graceful_shutdown();
			timeout(IO,conn).await?.map_err(anyhow::Error::from_boxed)
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use hickory_proto::{
		op::Query,
		rr::{Name, rdata::opt::EdnsOption},
	};

	#[test]
	fn system_dns_skips_its_own_listener() -> Result<()> {
		let ip = IpAddr::from([127, 0, 0, 1]);
		assert!(!is_listener(ip, None)?);
		assert!(!is_listener(ip, Some("127.0.0.1:1053".parse()?))?);
		assert!(!is_listener(ip, Some("127.0.0.53:53".parse()?))?);
		assert!(is_listener(ip, Some("127.0.0.1:53".parse()?))?);
		assert!(is_listener(ip, Some("0.0.0.0:53".parse()?))?);
		assert!(is_listener("::1".parse()?, Some("[::]:53".parse()?))?);
		Ok(())
	}

	fn query(kind: RecordType) -> Message {
		let mut msg = Message::new(442, MessageType::Query, OpCode::Query);
		msg.metadata.recursion_desired = true;
		msg.metadata.authentic_data = true;
		msg.add_query(Query::query(
			Name::from_ascii("Media.Example.org.").unwrap(),
			kind,
		));
		msg
	}

	#[test]
	fn udp_truncates_but_tcp_frames_the_whole_answer() -> Result<()> {
		let mut q = query(RecordType::A);
		let mut msg = response(&q, ResponseCode::NoError);
		for n in 1..=42 {
			msg.add_answer(Record::from_rdata(
				q.queries[0].name.clone(),
				60,
				RData::A(A::new(192, 0, 2, n)),
			));
		}
		let full = msg.to_vec()?;
		assert!((513..=1232).contains(&full.len()));
		let frame = prefixed(&full)?;
		assert_eq!(&frame[..2], &(full.len() as u16).to_be_bytes());
		assert_eq!(&frame[2..], full);
		assert!(prefixed(&vec![0; 65536]).is_err());
		let truncated = decode(&limit_udp(&q, full.clone())?)?;
		assert!(truncated.truncation && truncated.answers.is_empty());
		assert_eq!(truncated.id, q.id);
		assert_eq!(truncated.queries, q.queries);
		let mut opt = Edns::new();
		opt.set_max_payload(1232);
		q.edns = Some(opt);
		assert_eq!(limit_udp(&q, full.clone())?, full);
		Ok(())
	}

	#[test]
	fn selected_addresses_and_nodata() -> Result<()> {
		let v4 = "192.0.2.7".parse::<IpAddr>()?;
		let v6 = "2001:db8::7".parse::<Ipv6Addr>()?;
		for (kind, addr6, expected) in [
			(RecordType::A, None, Some(v4)),
			(RecordType::AAAA, Some(v6), Some(IpAddr::V6(v6))),
			(RecordType::AAAA, None, None),
			(RecordType::HTTPS, Some(v6), None),
			(RecordType::SVCB, Some(v6), None),
		] {
			let q = query(kind);
			let a = local_answer(&q, true, v4, addr6).unwrap();
			check_reply(&q, &a.to_vec()?)?;
			assert_eq!(a.response_code, ResponseCode::NoError);
			assert!(a.recursion_desired && a.recursion_available && !a.authentic_data);
			assert_eq!(a.answers.len(), usize::from(expected.is_some()));
			assert_eq!(a.answers.first().and_then(|r| r.data.ip_addr()), expected);
			assert!(local_answer(&q, false, v4, addr6).is_none());
		}
		let v6_only = IpAddr::V6(v6);
		let a = local_answer(&query(RecordType::A), true, v6_only, None).unwrap();
		assert!(a.answers.is_empty());
		let aaaa = local_answer(&query(RecordType::AAAA), true, v6_only, None).unwrap();
		assert_eq!(aaaa.answers[0].data.ip_addr(), Some(v6_only));
		assert!(local_answer(&query(RecordType::TXT), true, v4, None).is_none());
		for kind in [RecordType::AXFR, RecordType::IXFR, RecordType::ANY] {
			assert_eq!(
				local_answer(&query(kind), false, v4, None)
					.unwrap()
					.response_code,
				ResponseCode::Refused
			);
		}
		Ok(())
	}

	#[test]
	fn validate_and_strip_client_edns_options() -> Result<()> {
		let mut q = query(RecordType::A);
		let mut opt = Edns::new();
		opt.set_dnssec_ok(true);
		opt.options_mut()
			.insert(EdnsOption::Unknown(10, vec![42; 8]));
		q.set_edns(opt);
		let mut raw = q.to_vec()?;
		let msg = parse_query(&raw)?;
		let edns = msg.edns.as_ref().unwrap();
		assert!(edns.flags().dnssec_ok);
		assert_eq!(edns.options(), Edns::new().options());
		raw.push(1);
		assert!(parse_query(&raw).is_err());
		let mut reply = response(&q, ResponseCode::NXDomain);
		check_reply(&q, &reply.to_vec()?)?;
		assert!(parse_query(&reply.to_vec()?).is_err());
		assert!(check_reply(&query(RecordType::AAAA), &reply.to_vec()?).is_err());
		reply.metadata.id += 1;
		assert!(check_reply(&q, &reply.to_vec()?).is_err());
		q.add_query(q.queries[0].clone());
		assert!(parse_query(&q.to_vec()?).is_err());
		Ok(())
	}

	#[tokio::test]
	async fn system_dns_retries_truncation_over_tcp() -> Result<()> {
		let server = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
		let addr = server.local_addr()?;
		let udp = UdpSocket::bind(addr).await?;
		let q = query(RecordType::AAAA);
		let raw = q.to_vec()?;
		let mock = async {
			let mut packet = vec![0; MAX_QUERY];
			let (length, peer) = udp.recv_from(&mut packet).await?;
			assert_eq!(packet[..length], raw);
			let a = response(&q, ResponseCode::NoError);
			udp.send_to(&a.truncate().to_vec()?, peer).await?;
			let mut tcp = server.accept().await?.0;
			assert_eq!(frame(&mut tcp).await?.as_ref(), Some(&raw));
			let reply = a.to_vec()?;
			tcp.write_u16(reply.len() as u16).await?;
			tcp.write_all(&reply).await?;
			Ok::<_, anyhow::Error>(())
		};
		let (result, ()) = timeout(Duration::from_secs(3), async {
			tokio::try_join!(ask(addr, &q, &raw), mock)
		})
		.await??;
		check_reply(&q, &result)?;
		Ok(())
	}

	#[tokio::test]
	async fn http_endpoint_accepts_wire_format_only() {
		let raw = query(RecordType::A).to_vec().unwrap();
		let get = format!("/dns-query?dns={}", URL_SAFE_NO_PAD.encode(&raw));
		assert_eq!(
			request(Request::get(&get).body(Body::empty()).unwrap())
				.await
				.unwrap(),
			raw
		);
		let post = |data: Vec<u8>| {
			Request::post("/dns-query")
				.header(header::CONTENT_TYPE, TYPE)
				.body(Body::from(data))
				.unwrap()
		};
		assert_eq!(request(post(raw.clone())).await.unwrap(), raw);
		assert_eq!(
			request(post(vec![0; MAX_QUERY + 1])).await,
			Err(StatusCode::PAYLOAD_TOO_LARGE)
		);
		for (req, status) in [
			(Request::get("/"), StatusCode::NOT_FOUND),
			(Request::put("/dns-query"), StatusCode::METHOD_NOT_ALLOWED),
			(
				Request::post("/dns-query"),
				StatusCode::UNSUPPORTED_MEDIA_TYPE,
			),
			(
				Request::get("/dns-query?dns=x&dns=y"),
				StatusCode::BAD_REQUEST,
			),
		] {
			assert_eq!(request(req.body(Body::empty()).unwrap()).await, Err(status));
		}
	}

	async fn service() -> Result<Arc<Service>> {
		let net = crate::net::Network::new(Vec::new(), false, false, true, &Default::default())?;
		let config = noyalib::from_str("proxy: {domains: [example.org]}")?;
		let rules = crate::smart_dns::rules::Rules::load(config, net.clone()).await?;
		Ok(Arc::new(Service {
			forward_slots: Arc::new(tokio::sync::Semaphore::new(128)),
			net,
			rules: Some(rules),
			domain: "dns.example.org".into(),
			public_ip: Some("192.0.2.1".parse()?),
			public_ipv6: None,
			system: false,
			plain: None,
		}))
	}

	#[tokio::test]
	async fn pipelined_dot_returns_each_query_and_closes_when_idle() -> Result<()> {
		let service = service().await?;
		let (mut client, server) = tokio::io::duplex(8192);
		let server = tokio::spawn(dot(Box::new(server), service.clone()));
		for id in 1..=16 {
			let mut q = query(RecordType::A);
			q.metadata.id = id;
			let raw = q.to_vec()?;
			client.write_u16(raw.len() as u16).await?;
			client.write_all(&raw).await?;
		}
		let mut seen = std::collections::BTreeSet::new();
		for _ in 1..=16 {
			let bytes = timeout(Duration::from_secs(2), frame(&mut client))
				.await??
				.unwrap();
			let reply = decode(&bytes)?;
			assert!(seen.insert(reply.id));
			assert_eq!(reply.answers[0].data.ip_addr(), service.public_ip);
		}
		assert!(seen.into_iter().eq(1..=16));
		service.net.shutdown.stop.cancel();
		timeout(Duration::from_secs(2), server).await???;
		Ok(())
	}

	#[tokio::test]
	async fn multiplexed_doh_preserves_ids_and_never_redirects_own_hostname() -> Result<()> {
		let service = service().await?;
		let (client, server) = tokio::io::duplex(16 * 1024);
		let server = tokio::spawn(doh(Box::new(server), service));
		let (client, connection) =
			hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(client))
				.await?;
		let client_io = tokio::spawn(connection);
		let mut requests = tokio::task::JoinSet::new();
		for id in 1..=16 {
			let mut client = client.clone();
			requests.spawn(async move {
				let mut q = query(RecordType::A);
				q.metadata.id = id;
				if id == 1 {
					q.queries[0].name = Name::from_ascii("dns.example.org.")?;
				}
				let req = Request::post("https://dns.example.org/dns-query")
					.header(header::CONTENT_TYPE, TYPE)
					.body(Body::from(q.to_vec()?))?;
				let reply = client.send_request(req).await?;
				assert_eq!(reply.status(), StatusCode::OK);
				let bytes = to_bytes(Body::new(reply.into_body()), MAX_QUERY).await?;
				check_reply(&q, &bytes)?;
				let answer = decode(&bytes)?;
				if id == 1 {
					assert_eq!(answer.response_code, ResponseCode::ServFail);
				} else {
					assert_eq!(answer.answers[0].data.ip_addr(), Some("192.0.2.1".parse()?));
				}
				Ok::<_, anyhow::Error>(())
			});
		}
		timeout(Duration::from_secs(4), async {
			while let Some(r) = requests.join_next().await {
				r??;
			}
			drop(client);
			client_io.await??;
			server.await??;
			Ok::<_, anyhow::Error>(())
		})
		.await?
	}

	#[tokio::test]
	async fn system_dns_retries_servfail_only() -> Result<()> {
		let first = UdpSocket::bind("127.0.0.1:0").await?;
		let second = UdpSocket::bind("127.0.0.1:0").await?;
		let servers = [first.local_addr()?, second.local_addr()?];
		let q = query(RecordType::A);
		let raw = q.to_vec()?;
		let mock = async |socket: &UdpSocket, code| {
			let mut buf = [0; 512];
			let (length, peer) = socket.recv_from(&mut buf).await?;
			assert_eq!(buf[..length], raw);
			socket.send_to(&response(&q, code).to_vec()?, peer).await?;
			Ok::<_, anyhow::Error>(())
		};
		let result = timeout(Duration::from_secs(2), async {
			let (reply, (), ()) = tokio::try_join!(
				system_query_from(servers, &q, &raw, None),
				mock(&first, ResponseCode::ServFail),
				mock(&second, ResponseCode::NoError)
			)?;
			assert_eq!(decode(&reply)?.response_code, ResponseCode::NoError);
			let (reply, ()) = tokio::try_join!(
				system_query_from(servers, &q, &raw, None),
				mock(&first, ResponseCode::NXDomain)
			)?;
			assert_eq!(decode(&reply)?.response_code, ResponseCode::NXDomain);
			Ok::<_, anyhow::Error>(())
		})
		.await;
		result?
	}
}
