use super::*;
use anyhow::bail;
use futures_util::FutureExt;
use serde::{Deserialize, Serialize};
use tokio::{
	net::{TcpSocket, TcpStream, UdpSocket},
	time::timeout,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SplitMode {
	#[default]
	All,
	Include,
	Exclude,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppMatch {
	Yes,
	No,
	Unknown,
}

#[derive(Clone, Copy, Debug)]
pub struct Flow {
	pub src: SocketAddr,
	pub dst: SocketAddr,
	pub udp: bool,
}

// Разрешение фильтра платформы живёт не дольше сокета.
pub struct Direct<T> {
	pub guard: Box<dyn Send + Sync>,
	pub socket: T,
}

#[async_trait::async_trait]
pub trait SplitPlatform: Send + Sync {
	async fn app_match(&self, flow: Flow) -> AppMatch;
	async fn tcp(&self, dst: SocketAddr) -> Result<Direct<TcpSocket>>;
	async fn udp(&self, dst: SocketAddr) -> Result<Direct<UdpSocket>>;
}

pub struct SplitRules {
	mode: SplitMode,
	apps: bool,
	domains: HashSet<String>,
	subnets: Vec<IpNet>,
}

impl SplitRules {
	pub fn parse(mode: SplitMode, apps: bool, targets: &str) -> Result<Self> {
		let mut rules = Self {
			mode,
			apps,
			domains: HashSet::new(),
			subnets: Vec::new(),
		};
		if mode == SplitMode::All {
			return Ok(rules);
		}
		for value in targets.lines().map(str::trim).filter(|s| !s.is_empty()) {
			if let Ok(ip) = value.parse::<IpAddr>() {
				rules.subnets.push(IpNet::from(ip.to_canonical()));
			} else if value.contains('/') {
				let net = value.parse::<IpNet>().context("Некорректная подсеть VPN")?;
				ensure!(
					net.trunc() == net && net.addr().to_canonical() == net.addr(),
					"Укажите адрес сети без битов узла"
				);
				rules.subnets.push(net);
			} else {
				let domain = rules::normalize(value)
					.context("Укажите домен без схемы, пути и порта либо подсеть CIDR")?;
				rules.domains.insert(domain);
			}
		}
		ensure!(
			apps || !rules.domains.is_empty() || !rules.subnets.is_empty(),
			"Добавьте приложение, домен или подсеть для раздельного туннелирования"
		);
		Ok(rules)
	}

	fn domain(&self, mut host: &str) -> bool {
		loop {
			if self.domains.contains(host) {
				return true;
			}
			let Some((_, tail)) = host.split_once('.') else {
				return false;
			};
			host = tail;
		}
	}

	fn direct(&self, target: bool, app: AppMatch) -> bool {
		match self.mode {
			SplitMode::All => false,
			SplitMode::Include => !target && app == AppMatch::No,
			SplitMode::Exclude => target || app == AppMatch::Yes,
		}
	}
}

pub(super) struct Split {
	pub(super) rules: SplitRules,
	pub(super) platform: Arc<dyn SplitPlatform>,
	pub(super) resolver: crate::net::doh::DirectDns,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Path {
	Direct,
	Tunnel(usize),
}

impl Split {
	pub(super) fn apps(&self) -> bool {
		self.rules.apps
	}

	pub(super) fn has_domains(&self) -> bool {
		!self.rules.domains.is_empty()
	}

	pub(super) fn domain(&self, host: &str) -> bool {
		self.rules.domain(host)
	}

	pub(super) async fn owner(&self, flow: Flow) -> AppMatch {
		if self.rules.apps {
			self.platform.app_match(flow).await
		} else {
			AppMatch::No
		}
	}

	pub(super) fn path(&self, target: bool, app: AppMatch, index: usize) -> Path {
		if self.rules.direct(target, app) {
			Path::Direct
		} else {
			Path::Tunnel(index)
		}
	}

	pub(super) fn subnet(&self, ip: IpAddr) -> bool {
		self.rules.subnets.iter().any(|net| net.contains(&ip))
	}

	pub(super) async fn tcp(
		&self,
		router: &Router,
		flow: Flow,
		app: AppMatch,
		mut stream: ipstack::IpStackTcpStream,
	) -> Result<()> {
		let mut direct = connect(self.platform.as_ref(), flow.dst).await?;
		ensure!(
			router.path(flow.dst.ip(), app)? == Path::Direct,
			"Изменился маршрут VPN"
		);
		copy_bidirectional(&mut stream, &mut direct.socket).await?;
		Ok(())
	}

	pub(super) async fn udp(
		&self,
		router: &Router,
		flow: Flow,
		mut stream: Datagram,
		mtu: u16,
	) -> Result<()> {
		let direct = self.platform.udp(flow.dst).await?;
		direct.socket.connect(flow.dst).await?;
		let limit = usize::from(mtu) - if flow.dst.is_ipv4() { 28 } else { 48 };
		const BATCH: usize = 16;
		let stride = limit + 1;
		let mut packets = vec![0; stride * if self.apps() { BATCH } else { 1 }];
		let mut reply = vec![0; stride];
		let mut lengths = [0; BATCH];
		loop {
			let (request, first) = tokio::select! {
				n=stream.read(&mut packets[..stride])=>match n {
					Err(e) if e.kind()==io::ErrorKind::TimedOut=>return Ok(()),
					other=>(true,other?),
				},
				n=direct.socket.recv(&mut reply)=>(false,n?),
				_=tokio::time::sleep(Duration::from_secs(60))=>return Ok(()),
			};
			if !request {
				packets[..first].copy_from_slice(&reply[..first]);
			}
			lengths[0] = first;
			let mut count = 1;
			// Один снимок владельца только для уже полученных пакетов. Следующая
			// порция может прийти с того же UDP-порта от другого процесса.
			for buf in packets[stride..].chunks_exact_mut(stride) {
				let ready = if request {
					stream.read(buf).now_or_never()
				} else {
					direct.socket.recv(buf).now_or_never()
				};
				let Some(n) = ready else { break };
				lengths[count] = n?;
				count += 1;
			}
			let (path, app) = router.classify(flow).await?;
			if path != Path::Direct {
				return Ok(());
			}
			for (buf, &n) in packets.chunks_exact(stride).zip(&lengths[..count]) {
				if n > limit {
					continue;
				}
				if count > 1 && router.path(flow.dst.ip(), app)? != path {
					return Ok(());
				}
				if request {
					if direct.socket.send(&buf[..n]).await? != n {
						bail!("short direct UDP write");
					}
				} else if stream.write(&buf[..n]).await? != n {
					bail!("short TUN datagram");
				}
			}
		}
	}
}

pub(crate) async fn connect(
	platform: &(dyn SplitPlatform + 'static),
	dst: SocketAddr,
) -> Result<Direct<TcpStream>> {
	let Direct { socket, guard } = platform.tcp(dst).await?;
	let socket = timeout(crate::net::CONNECT_TIMEOUT, socket.connect(dst)).await??;
	Ok(Direct { socket, guard })
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn direct_needs_a_definite_match_or_miss() -> Result<()> {
		let include = SplitRules::parse(SplitMode::Include, true, "example.org")?;
		let exclude = SplitRules::parse(SplitMode::Exclude, true, "example.org")?;
		let all = SplitRules::parse(SplitMode::All, true, "example.org")?;
		for app in [AppMatch::No, AppMatch::Yes, AppMatch::Unknown] {
			assert!(!include.direct(true, app));
			assert!(exclude.direct(true, app));
			assert!(!all.direct(true, app));
			assert!(!all.direct(false, app));
			assert_eq!(include.direct(false, app), app == AppMatch::No);
			assert_eq!(exclude.direct(false, app), app == AppMatch::Yes);
		}
		assert!(include.domain("example.org"));
		assert!(include.domain("video.example.org"));
		assert!(!include.domain("notexample.org"));
		assert!(!include.domain("example.org.net"));
		Ok(())
	}

	#[test]
	fn reject_empty_or_ambiguous_lists_before_enabling_direct() {
		for bad in [
			"  \n",
			"*.example.net",
			"https://example.net",
			"example.net:443",
			"example.net=web",
			"10.1.2.3/8",
			"10.0.0.0/33",
			"::ffff:192.0.2.1/128",
		] {
			assert!(
				SplitRules::parse(SplitMode::Include, false, bad).is_err(),
				"{bad}"
			);
		}
		assert!(SplitRules::parse(SplitMode::Include, true, "").is_ok());
	}
}
