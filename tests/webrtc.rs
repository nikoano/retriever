//! В прямом тесте процессы обмениваются SDP и адресами через stdin и stdout.
//! Данные идут по loopback через ICE, DTLS и SCTP напрямую или через посредника.
use anyhow::{Context, Result, ensure};
use std::collections::VecDeque;
use std::io::{self, BufRead, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use str0m::{
	Candidate, Event, Input, Output, Rtc,
	change::{SdpAnswer, SdpOffer},
	channel::{ChannelConfig, ChannelId, Reliability},
	net::{Protocol, Receive},
};

const COUNT: usize = 128;
const MESSAGE: usize = 1024;
const STEP: Duration = Duration::from_millis(2);
const TIMEOUT: Duration = Duration::from_secs(10);

struct Peer {
	rtc: Rtc,
	io: UdpSocket,
	remote: Option<SocketAddr>,
	channel: Option<ChannelId>,
	drop_each: usize,
	sent: usize,
	dropped: usize,
}

impl Peer {
	fn new(drop_each: usize) -> Result<Self> {
		let mut rtc = Rtc::new(Instant::now());
		let io = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
		rtc.add_local_candidate(Candidate::host(io.local_addr()?, "udp")?)
			.context("ICE")?;
		ensure!(matches!(rtc.poll_output()?, Output::Timeout(_)));
		Ok(Self {
			rtc,
			io,
			remote: None,
			channel: None,
			drop_each,
			sent: 0,
			dropped: 0,
		})
	}

	fn connect(&mut self, peer: SocketAddr) -> Result<()> {
		ensure!(peer.ip() == Ipv4Addr::LOCALHOST && peer.port() > 0);
		self.io.connect(peer)?;
		self.remote = Some(peer);
		Ok(())
	}

	fn send(&mut self, data: &[u8]) -> Result<()> {
		let mut ch = self
			.rtc
			.channel(self.channel.context("канал ещё закрыт")?)
			.context("канал закрыт")?;
		ensure!(ch.write(true, data)?, "очередь отправки заполнена");
		Ok(())
	}

	// После каждого изменения str0m нужно обработать весь вывод до Timeout.
	fn drain(&mut self, mut got: impl FnMut(&mut Self, &[u8]) -> Result<()>) -> Result<Instant> {
		loop {
			match self.rtc.poll_output()? {
				Output::Timeout(t) => return Ok(t),
				Output::Transmit(p) => {
					ensure!(Some(p.destination) == self.remote && p.proto == Protocol::Udp);
					// Мелкие пакеты с подтверждениями не отбрасываем.
					if self.channel.is_some() && p.contents.len() >= MESSAGE {
						self.sent += 1;
						if self.drop_each != 0 && self.sent.is_multiple_of(self.drop_each) {
							self.dropped += 1;
							continue;
						}
					}
					ensure!(self.io.send(&p.contents)? == p.contents.len());
				}
				Output::Event(Event::ChannelOpen(id, label)) => {
					ensure!(label == "echo" && self.channel.replace(id).is_none());
				}
				Output::Event(Event::ChannelClose(id)) => {
					ensure!(self.channel.take() == Some(id) && self.rtc.channel(id).is_none());
				}
				Output::Event(Event::ChannelData(data)) => {
					ensure!(self.channel == Some(data.id) && data.binary);
					got(self, &data.data)?;
				}
				Output::Event(_) => {}
			}
		}
	}

	// Один шаг неблокирующего узла. После него можно записать одно сообщение.
	fn step(&mut self, mut got: impl FnMut(&mut Self, &[u8]) -> Result<()>) -> Result<()> {
		let next = self.drain(&mut got)?;
		self.wait(next)?;
		self.drain(got)?;
		Ok(())
	}

	fn wait(&mut self, at: Instant) -> Result<()> {
		let mut buf = [0; 2048];
		let now = Instant::now();
		if at > now {
			self.io.set_read_timeout(Some(at - now))?;
			match self.io.recv_from(&mut buf) {
				Ok((n, src)) => {
					ensure!(Some(src) == self.remote);
					let packet =
						Receive::new(Protocol::Udp, src, self.io.local_addr()?, &buf[..n])?;
					let input = Input::Receive(Instant::now(), packet);
					// Ранний DTLS может прийти до подтверждения пары ICE.
					if self.rtc.accepts(&input) {
						self.rtc.handle_input(input)?;
					}
					return Ok(());
				}
				Err(e)
					if matches!(
						e.kind(),
						io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
					) => {}
				Err(e) => return Err(e.into()),
			}
		}
		self.rtc.handle_input(Input::Timeout(Instant::now()))?;
		Ok(())
	}
}

fn echo() -> Result<()> {
	let mut peer = Peer::new(0)?;
	let mut line = String::new();
	io::stdin().read_line(&mut line)?;
	let (addr, offer): (SocketAddr, SdpOffer) = serde_json::from_str(&line)?;
	peer.connect(addr)?;
	let answer = peer.rtc.sdp_api().accept_offer(offer)?;
	let (tx, rx) = mpsc::channel();
	std::thread::spawn(move || {
		let _ = io::stdin().read_exact(&mut [0]);
		let _ = tx.send(());
	});
	let start = Instant::now();
	let mut wake = peer.drain(Peer::send)?;
	println!(
		"\nANSWER {}",
		serde_json::to_string(&(peer.io.local_addr()?, answer))?
	);
	io::stdout().flush()?;
	while rx.try_recv().is_err() {
		ensure!(start.elapsed() < TIMEOUT * 2, "истёк таймаут ответчика");
		peer.wait(wake.min(Instant::now() + Duration::from_millis(50)))?;
		wake = peer.drain(Peer::send)?;
	}
	Ok(())
}

fn payload(n: usize) -> [u8; MESSAGE] {
	let mut buf = std::array::from_fn(|i| (n ^ i) as u8);
	buf[..8].copy_from_slice(&(n as u64).to_le_bytes());
	buf
}

// Повторяем нагрузку из tests/turn.py с уже открытым надёжным каналом.
fn benchmark(peer: &mut Peer) -> Result<()> {
	let deadline = Instant::now() + TIMEOUT;
	let mut batch = |base: usize, count: usize, size: usize| -> Result<()> {
		let mut sent = 0;
		let mut got = 0;
		while got < count {
			ensure!(Instant::now() < deadline, "таймаут замера");
			if sent < count {
				peer.send(&payload(base + sent)[..size])?;
				sent += 1;
			}
			let next = peer.drain(|_, data| {
				ensure!(got < sent && data == &payload(base + got)[..size]);
				got += 1;
				Ok(())
			})?;
			if sent == count && got < count {
				peer.wait(next.min(deadline))?;
			}
		}
		Ok(())
	};
	let mut rtt = [0.0; 40];
	for (i, t) in rtt.iter_mut().enumerate() {
		let now = Instant::now();
		batch(COUNT + i, 1, 64)?;
		*t = now.elapsed().as_secs_f64() * 1000.0;
	}
	rtt.sort_by(f64::total_cmp);
	let now = Instant::now();
	for i in (0..512).step_by(8) {
		batch(COUNT + 40 + i, 8, 1024)?;
	}
	let elapsed = now.elapsed().as_secs_f64();
	eprintln!(
		"64B RTT median_ms={:.3} p95_ms={:.3} 1MiB bidirectional MiB/s={:.3}",
		(rtt[19] + rtt[20]) / 2.0,
		rtt[37] * 0.95 + rtt[38] * 0.05,
		1.0 / elapsed
	);
	Ok(())
}

fn exchange(reliable: bool, drop_each: usize, child: &mut std::process::Child) -> Result<()> {
	let mut peer = Peer::new(drop_each)?;
	let mut changes = peer.rtc.sdp_api();
	changes.add_channel_with_config(ChannelConfig {
		label: "echo".to_string(),
		ordered: reliable,
		reliability: if reliable {
			Reliability::Reliable
		} else {
			Reliability::MaxRetransmits { retransmits: 0 }
		},
		..Default::default()
	});
	let (offer, pending) = changes.apply().context("нет SDP offer")?;
	ensure!(matches!(peer.rtc.poll_output()?, Output::Timeout(_)));
	let input = child.stdin.as_mut().unwrap();
	writeln!(
		input,
		"{}",
		serde_json::to_string(&(peer.io.local_addr()?, offer))?
	)?;
	input.flush()?;
	let mut out = io::BufReader::new(child.stdout.take().unwrap());
	let (tx, rx) = mpsc::channel();
	let reader = std::thread::spawn(move || {
		for line in (&mut out).lines().map_while(Result::ok) {
			if let Some(line) = line.strip_prefix("ANSWER ") {
				let _ = tx.send(line.to_owned());
				break;
			}
		}
		let _ = io::copy(&mut out, &mut io::sink());
	});
	let response = rx.recv_timeout(TIMEOUT)?;
	let (addr, answer): (SocketAddr, SdpAnswer) = serde_json::from_str(&response)?;
	peer.connect(addr)?;
	peer.rtc.sdp_api().accept_answer(pending, answer)?;

	let started = Instant::now();
	let mut sent = Vec::new();
	let mut received = [false; COUNT];
	let mut samples = Vec::new();
	loop {
		let wake = peer.drain(|_, bytes| {
			ensure!(bytes.len() == MESSAGE);
			let n = u64::from_le_bytes(bytes[..8].try_into()?) as usize;
			ensure!(n < sent.len() && !received[n] && bytes == payload(n));
			ensure!(!reliable || n == samples.len(), "нарушен порядок");
			received[n] = true;
			samples.push(Instant::now().duration_since(sent[n]).as_micros());
			Ok(())
		})?;
		let now = Instant::now();
		if samples.len() == COUNT
			|| (!reliable && sent.len() == COUNT && now - sent[COUNT - 1] > Duration::from_secs(1))
		{
			break;
		}
		ensure!(
			now - started < TIMEOUT,
			"таймаут при {}/{} сообщениях",
			samples.len(),
			sent.len()
		);
		let mut deadline = wake.min(now + Duration::from_millis(50));
		if peer.channel.is_some() && sent.len() < COUNT {
			let next = sent.last().map(|t| *t + STEP).unwrap_or(now);
			if next <= now {
				peer.send(&payload(sent.len()))?;
				sent.push(now);
				continue;
			}
			deadline = deadline.min(next);
		}
		peer.wait(deadline)?;
	}
	ensure!(!samples.is_empty());
	ensure!((peer.dropped > 0) == (drop_each != 0));
	ensure!((samples.len() == COUNT) == (reliable || drop_each == 0));
	samples.sort_unstable();
	eprintln!(
		"reliable={reliable} drop_each={drop_each} dropped={}/{} received={}/{} open_ms={} rtt_us p50={} p95={}",
		peer.dropped,
		peer.sent,
		samples.len(),
		COUNT,
		(sent[0] - started).as_millis(),
		samples[samples.len().div_ceil(2) - 1],
		samples[(samples.len() * 95).div_ceil(100) - 1]
	);
	if reliable && drop_each == 0 {
		benchmark(&mut peer)?;
	}
	drop(child.stdin.take());
	reader.join().unwrap();
	Ok(())
}

#[test]
fn webrtc_loopback() -> Result<()> {
	str0m::crypto::from_feature_flags().install_process_default();
	if std::env::var("RETRIEVER_RTC_TEST_PEER").as_deref() == Ok("1") {
		return echo();
	}
	for (reliable, drop_each) in [(true, 0), (true, 17), (false, 0), (false, 17)] {
		let mut child = Command::new(std::env::current_exe()?)
			.args(["--exact", "webrtc_loopback", "--nocapture"])
			.env("RETRIEVER_RTC_TEST_PEER", "1")
			.stdin(Stdio::piped())
			.stdout(Stdio::piped())
			.spawn()?;
		let result = exchange(reliable, drop_each, &mut child);
		drop(child.stdin.take());
		let status = child.wait()?;
		result?;
		ensure!(status.success());
	}
	Ok(())
}

fn channel_pair(drop_each: usize) -> Result<(Peer, Peer)> {
	let mut member = Peer::new(drop_each)?;
	let mut bridge = Peer::new(0)?;
	member.connect(bridge.io.local_addr()?)?;
	bridge.connect(member.io.local_addr()?)?;
	member.io.set_nonblocking(true)?;
	bridge.io.set_nonblocking(true)?;
	let mut changes = member.rtc.sdp_api();
	changes.add_channel("echo".into());
	let (offer, pending) = changes.apply().context("нет SDP offer")?;
	ensure!(matches!(member.rtc.poll_output()?, Output::Timeout(_)));
	let answer = bridge.rtc.sdp_api().accept_offer(offer)?;
	member.rtc.sdp_api().accept_answer(pending, answer)?;
	Ok((member, bridge))
}

// Два независимых канала A ↔ посредник ↔ B. Посредник видит сообщения целиком.
#[test]
fn webrtc_two_members() -> Result<()> {
	str0m::crypto::from_feature_flags().install_process_default();
	for loss in [0, 17] {
		let (mut a, mut left) = channel_pair(loss)?;
		let (mut b, mut right) = channel_pair(loss)?;
		let (mut requests, mut replies) = (VecDeque::new(), VecDeque::new());
		let mut sent: Vec<Instant> = Vec::new();
		let mut samples = Vec::new();
		let mut count = 0;
		let deadline = Instant::now() + TIMEOUT;
		let mut leaving = None;
		let mut closing = false;
		loop {
			ensure!(
				Instant::now() < deadline,
				"таймаут при {}/{} сообщениях",
				samples.len(),
				sent.len()
			);
			a.step(|_, msg| {
				let n = samples.len();
				let mut expected = payload(n);
				expected.reverse();
				ensure!(n < sent.len() && msg == expected, "повреждён ответ");
				samples.push(Instant::now().duration_since(sent[n]).as_micros());
				Ok(())
			})?;
			for (from, queue) in [(&mut left, &mut requests), (&mut right, &mut replies)] {
				from.step(|_, msg| {
					queue.push_back(msg.to_vec());
					Ok(())
				})?;
			}
			b.step(|peer, msg| {
				ensure!(
					leaving.is_none() && count < COUNT && msg == payload(count),
					"повреждён запрос"
				);
				count += 1;
				let mut reply = msg.to_vec();
				reply.reverse();
				peer.send(&reply)
			})?;
			for (to, queue) in [(&mut right, &mut requests), (&mut left, &mut replies)] {
				if let Some(data) = queue.pop_front() {
					to.send(&data)?;
				}
			}
			if samples.len() == COUNT && leaving.is_none() {
				ensure!(count == COUNT && requests.is_empty() && replies.is_empty());
				b.rtc.direct_api().close_data_channel(b.channel.unwrap());
				leaving = Some(Instant::now());
			}
			if leaving.is_some() && right.channel.is_none() && !closing {
				left.rtc
					.direct_api()
					.close_data_channel(left.channel.unwrap());
				closing = true;
			}
			if closing && a.channel.is_none() && b.channel.is_none() && left.channel.is_none() {
				ensure!(a.send(b"after-close").is_err() && right.send(b"after-close").is_err());
				break;
			}
			if sent.len() < COUNT
				&& [&a, &b, &left, &right].iter().all(|p| p.channel.is_some())
				&& sent.last().is_none_or(|t| t.elapsed() >= STEP)
			{
				a.send(&payload(sent.len()))?;
				sent.push(Instant::now());
			}
			std::thread::sleep(Duration::from_micros(100));
		}
		for peer in [&a, &b] {
			ensure!((peer.dropped > 0) == (loss != 0));
		}
		samples.sort_unstable();
		eprintln!(
			"bridge drop_each={loss} a={}/{} b={}/{} delivered={} rtt_us p50={} p95={} close_us={}",
			a.dropped,
			a.sent,
			b.dropped,
			b.sent,
			samples.len(),
			samples[COUNT / 2 - 1],
			samples[(COUNT * 95).div_ceil(100) - 1],
			leaving.unwrap().elapsed().as_micros()
		);
	}
	Ok(())
}
