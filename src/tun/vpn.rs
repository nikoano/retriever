use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Endpoint {
	pub addr: SocketAddr,
	pub udp: bool,
	#[serde(default, skip_serializing_if = "std::ops::Not::not")]
	pub udp_only: bool,
}

pub struct Vpn {
	router: Arc<Router>,
	filter: Filter,
	mtu: u16,
	endpoints: Vec<Endpoint>,
	reporter: tokio::sync::Mutex<Option<crate::management::Reporter>>,
}

fn proxy(input: &Input) -> bool {
	matches!(input, Input::Http(_) | Input::Mixed(_) | Input::Socks(..))
}

impl Vpn {
	/// Подготовка выполняется до смены DNS и маршрутов платформы.
	pub async fn prepare(mut cfg: Config, options: Options) -> Result<Self> {
		Self::prepare_inner(&mut cfg, options).await
	}

	async fn prepare_inner(cfg: &mut Config, mut options: Options) -> Result<Self> {
		if options.listener.is_empty() {
			let mut candidates = cfg.listeners.iter().filter(|l| proxy(&l.kind));
			let first = candidates
				.next()
				.context("Нет входа SOCKS5, HTTP(S) или mixed для VPN")?;
			ensure!(
				candidates.next().is_none(),
				"Выберите основной вход VPN в настройках"
			);
			options.listener = first.route.name.clone();
		}
		let mut selected = HashSet::new();
		let mut select = |name: &str| -> Result<()> {
			let binding = cfg
				.listeners
				.iter()
				.find(|l| l.route.name == name && proxy(&l.kind))
				.context("Не найден выбранный вход VPN")?;
			selected.extend(binding.route.via.iter().copied());
			Ok(())
		};
		select(&options.listener)?;
		for rule in &options.routes {
			let (_, name) = rule
				.split_once('=')
				.context("Ожидается правило домен=вход или CIDR=вход")?;
			select(name)?;
		}
		ensure!(!selected.is_empty(), "Нет выходов VPN");
		// Входы иных служб не запускаются. Их адреса и ключи не должны
		// участвовать в разрешении имён и исключениях Kill Switch.
		for (index, upstream) in cfg.upstreams.iter_mut().enumerate() {
			if selected.contains(&index) {
				ensure!(
					!matches!(upstream, Upstream::Direct),
					"Удалите direct из всех маршрутов VPN, включая резервные выходы"
				);
			} else {
				*upstream = Upstream::Direct;
			}
		}

		let mut pins = Vec::new();
		let filter = Filter::new(cfg, &options, Some(&mut pins)).await?;
		ensure!(
			pins.len() == selected.len(),
			"Не удалось определить адреса выходов VPN"
		);
		let mut endpoints: Vec<Endpoint> = Vec::new();
		let mut add = |addr: SocketAddr, udp: bool, udp_only: bool| -> Result<()> {
			ensure!(
				addr.port() != 53 && !options.sources.iter().any(|net| net.contains(&addr.ip())),
				"Недопустимый адрес выхода VPN"
			);
			if let Some(endpoint) = endpoints
				.iter_mut()
				.find(|e| e.addr == addr && e.udp_only == udp_only)
			{
				endpoint.udp |= udp;
			} else {
				endpoints.push(Endpoint {
					addr,
					udp,
					udp_only,
				});
			}
			Ok(())
		};
		// Внешний протокол и возможность UDP ASSOCIATE у выхода независимы.
		// Первым должен оставаться транспортный адрес для Packet Tunnel.
		for &(i, addr) in &pins {
			let upstream = &cfg.upstreams[i];
			if let Some(turn) = upstream.turn() {
				add(
					addr,
					false,
					turn.tun_transport()? == crate::turn::Transport::Udp,
				)?;
			} else {
				add(addr, upstream.udp(), false)?;
			}
		}
		let router = Arc::new(Router::build(cfg, &options, &pins)?);
		Ok(Self {
			router,
			filter,
			mtu: options.mtu,
			endpoints,
			reporter: Default::default(),
		})
	}

	/// Платформа назначает свои DNS-адреса туннеля. Пакеты к другим
	/// резолверам следуют обычным маршрутам, даже если используют порт 53.
	pub async fn prepare_with_dns(
		cfg: Config,
		options: Options,
		addresses: [IpAddr; 2],
	) -> Result<Self> {
		let mut vpn = Self::prepare(cfg, options).await?;
		vpn.tunnel_dns(addresses)?;
		Ok(vpn)
	}

	fn tunnel_dns(&mut self, addresses: [IpAddr; 2]) -> Result<()> {
		ensure!(
			!self
				.endpoints
				.iter()
				.any(|ep| addresses.contains(&ep.addr.ip())),
			"DNS address conflicts with VPN exit"
		);
		Arc::get_mut(&mut self.router)
			.context("VPN already started")?
			.dns_addresses = Some(addresses);
		Ok(())
	}

	pub async fn prepare_mobile_with_dns(
		mut cfg: Config,
		options: Options,
		addresses: [IpAddr; 2],
	) -> Result<Self> {
		Self::mobile_settings(&mut cfg)?;
		let mut vpn = Self::prepare_inner(&mut cfg, options).await?;
		vpn.tunnel_dns(addresses)?;
		ensure!(
			vpn.endpoints.iter().all(|e| !e.addr.ip().is_loopback()),
			"remote VPN exit required"
		);
		vpn.start_monitor(cfg).await?;
		Ok(vpn)
	}

	pub async fn prepare_split(
		mut cfg: Config,
		options: Options,
		rules: SplitRules,
		platform: Arc<dyn SplitPlatform>,
	) -> Result<Self> {
		Self::split(&mut cfg, options, rules, platform).await
	}

	/// Мобильный профиль содержит один выход. Отчёты идут через него же.
	pub async fn prepare_mobile(
		mut cfg: Config,
		options: Options,
		rules: SplitRules,
		platform: Arc<dyn SplitPlatform>,
	) -> Result<Self> {
		Self::mobile_settings(&mut cfg)?;
		let mut vpn = Self::split(&mut cfg, options, rules, platform).await?;
		vpn.start_monitor(cfg).await?;
		Ok(vpn)
	}

	fn mobile_settings(cfg: &mut Config) -> Result<()> {
		ensure!(
			cfg.upstreams.len() == 1 && !cfg.management.controlled(),
			"mobile VPN requires one upstream and monitor access"
		);
		cfg.desktop_metrics = true;
		Ok(())
	}

	async fn start_monitor(&mut self, mut cfg: Config) -> Result<()> {
		if let Some(agent) = cfg.management.agent.take() {
			let net = self.router.root.clone();
			let agent = agent.prepare(&cfg, &net)?;
			*self.reporter.get_mut() = Some(
				agent
					.start(net, None, Default::default(), false, None)
					.await,
			);
		}
		Ok(())
	}

	pub fn stats(&self) -> crate::engine::Snapshot {
		crate::metrics::snapshot(&self.router.root, None)
	}

	async fn split(
		cfg: &mut Config,
		options: Options,
		rules: SplitRules,
		platform: Arc<dyn SplitPlatform>,
	) -> Result<Self> {
		let resolver = crate::net::doh::DirectDns::new(&cfg.dns)?;
		let mut vpn = Self::prepare_inner(cfg, options).await?;
		Arc::get_mut(&mut vpn.router)
			.context("VPN already started")?
			.split = Some(Split {
			rules,
			platform,
			resolver,
		});
		Ok(vpn)
	}

	pub fn endpoints(&self) -> &[Endpoint] {
		&self.endpoints
	}

	pub async fn run<D>(&self, device: D, stop: CancellationToken) -> Result<()>
	where
		D: AsyncRead + AsyncWrite + Unpin + Send + 'static,
	{
		self.router.root.start();
		serve(
			self.router.clone(),
			self.filter.clone(),
			self.mtu,
			device,
			stop,
		)
		.await
	}

	pub fn recover(&self) {
		if let Some(split) = &self.router.split {
			split.resolver.recover();
		}
		self.router.root.recover();
	}

	pub async fn close(&self) {
		if let Some(reporter) = self.reporter.lock().await.take() {
			reporter.stop().await;
		}
		self.router.root.retire(None, true);
		self.router.root.drain().await;
	}
}

impl Drop for Vpn {
	fn drop(&mut self) {
		self.router.root.retire(None, true);
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn options(listener: &str) -> Options {
		Options {
			listener: listener.into(),
			routes: Vec::new(),
			sources: vec!["10.218.0.1/32".parse().unwrap()],
			exclude: vec![],
			mtu: 1400,
		}
	}
	fn config(yaml: &str) -> Result<Config> {
		crate::parse(&crate::engine::document(yaml)?)
	}

	#[tokio::test]
	async fn exceptions_are_limited_to_selected_chains() -> Result<()> {
		let yaml = "
listeners:
 - {name: apps, type: mixed, listen: '127.0.0.1:17080', via: [relay]}
 - {name: alt, type: socks5, listen: '127.0.0.1:17081', via: [web]}
 - {name: other, type: http, listen: '127.0.0.1:17082', via: [unused]}
upstreams:
 - {name: relay, type: socks5, address: '192.0.2.3:1080'}
 - {name: web, type: https, address: '[2001:db8::1]:443'}
 - {name: unused, type: http, address: 'unused.invalid:80'}";
		assert!(Vpn::prepare(config(yaml)?, options("")).await.is_err());
		let mut opts = options("apps");
		opts.routes.push("example.org=alt".into());
		let vpn = Vpn::prepare(config(yaml)?, opts).await?;
		assert_eq!(
			vpn.endpoints(),
			[
				Endpoint {
					addr: "192.0.2.3:1080".parse()?,
					udp: true,
					udp_only: false,
				},
				Endpoint {
					addr: "[2001:db8::1]:443".parse()?,
					udp: false,
					udp_only: false,
				},
			]
		);
		assert_eq!(vpn.router.domain("video.example.org"), 1);
		vpn.close().await;
		Ok(())
	}

	#[tokio::test]
	async fn https_relay_is_the_only_vpn_exception_and_does_not_allow_udp() -> Result<()> {
		let yaml = "
listeners:
 - {name: apps, type: mixed, listen: '127.0.0.1:17080', via: [proxy, backup]}
upstreams:
 - {name: proxy, type: socks5, address: 'proxy.invalid:1080', httpsRelay: {address: 'edge.invalid:443', ip: '192.0.2.10'}}
 - {name: backup, type: https, address: 'backup.invalid:80', httpsRelay: {address: 'edge.invalid:443', ip: '192.0.2.10'}}";
		let vpn = Vpn::prepare(config(yaml)?, options("apps")).await?;
		assert_eq!(
			vpn.endpoints(),
			[Endpoint {
				addr: "192.0.2.10:443".parse()?,
				udp: false,
				udp_only: false,
			}]
		);
		assert!(vpn.router.root.udp_exits().next().is_none());
		vpn.close().await;
		assert!(
			Vpn::prepare(config(&yaml.replace(":443", ":53"))?, options("apps"))
				.await
				.is_err()
		);
		Ok(())
	}

	#[tokio::test]
	async fn vpn_turn_excludes_only_selected_transport() -> Result<()> {
		use serde_json::json;
		let fixture = crate::turn::tests::Fixture::new("tcp", "127.0.0.1:22".parse()?).await?;
		let mut relay = fixture.relay.clone();
		relay["address"] = json!("turn.invalid:3478");
		relay["ip"] = json!("192.0.2.10");
		let mut doc = json!({"listeners":[{"name":"apps","type":"mixed","listen":"127.0.0.1:17080","via":["used"]}],
			"upstreams":[{"name":"used","type":"socks5","address":"origin.invalid:1080","turnRelay":relay},
				{"name":"unused","type":"http","address":"invalid.example:80","turnRelay":fixture.relay}]});
		let prepare = async |doc: &serde_json::Value| -> Result<_> {
			Vpn::prepare(config(&doc.to_string())?, options("apps")).await
		};
		for mode in ["udp", "tcp", "tls"] {
			doc["upstreams"][0]["turnRelay"]["transport"] = json!(mode);
			let vpn = prepare(&doc).await?;
			assert_eq!(
				vpn.endpoints(),
				[Endpoint {
					addr: "192.0.2.10:3478".parse()?,
					udp: false,
					udp_only: mode == "udp"
				},]
			);
			assert!(vpn.router.root.udp_exits().next().is_some());
			assert!(vpn.filter.socks.is_empty());
			let proto = if mode == "udp" {
				IpNumber::UDP
			} else {
				IpNumber::TCP
			};
			assert_eq!(
				vpn.filter.turn,
				HashSet::from([("192.0.2.10:3478".parse()?, proto)])
			);
			vpn.close().await;
		}
		doc["upstreams"][0]["turnRelay"]["address"] = json!("turn.invalid:53");
		assert!(prepare(&doc).await.is_err());
		fixture.stop().await
	}

	#[tokio::test]
	async fn ssh_over_udp_turn_has_no_udp_exit() -> Result<()> {
		let fixture = crate::turn::tests::Fixture::new("tcp", "127.0.0.1:22".parse()?).await?;
		let mut relay = fixture.relay.clone();
		relay["address"] = serde_json::json!("turn.invalid:3478");
		relay["ip"] = serde_json::json!("192.0.2.10");
		let config = config(&format!(
			"socks: {{listen: '127.0.0.1:17080'}}\nupstreams: [{{type: ssh, host: ssh.invalid, username: user, agent: true, serverHostKey: '{}', turnRelay: {relay}}}]",
			russh::keys::PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519)?
				.public_key()
				.to_openssh()?
		))?;
		let vpn = Vpn::prepare(config, options("socks")).await?;
		assert_eq!(
			vpn.endpoints(),
			[Endpoint {
				addr: "192.0.2.10:3478".parse()?,
				udp: false,
				udp_only: true
			}]
		);
		assert!(vpn.router.root.udp_exits().next().is_none());
		vpn.close().await;
		fixture.stop().await
	}

	#[tokio::test]
	async fn no_direct_even_as_backup_or_domain_override() -> Result<()> {
		let yaml = "
upstreams:
 - {name: web, type: http, address: '192.0.2.4:8080'}
 - {name: local, type: direct}
listeners:
 - {name: apps, type: mixed, listen: '127.0.0.1:17080', via: [web]}
 - {name: other, type: socks5, listen: '127.0.0.1:17081', via: [local]}";
		assert!(Vpn::prepare(config(yaml)?, options("other")).await.is_err());
		assert!(
			Vpn::prepare(
				config(&yaml.replace("[web]", "[web, local]"))?,
				options("apps")
			)
			.await
			.is_err()
		);
		let mut opts = options("apps");
		opts.routes.push("example.org=other".into());
		assert!(Vpn::prepare(config(yaml)?, opts).await.is_err());
		assert!(
			Vpn::prepare(config(&yaml.replace(":8080", ":53"))?, options("apps"))
				.await
				.is_err()
		);
		Ok(())
	}

	#[tokio::test]
	async fn automatic_selection_pins_hostname_before_start() -> Result<()> {
		let vpn = Vpn::prepare(
			config(
				"socks: {listen: '127.0.0.1:1080'}\nupstreams: [{type: http, address: 'localhost:7777'}]",
			)?,
			options(""),
		)
		.await?;
		assert_eq!(vpn.endpoints().len(), 1);
		assert!(vpn.endpoints()[0].addr.ip().is_loopback());
		assert!(!vpn.endpoints()[0].udp);
		vpn.close().await;
		Ok(())
	}
}
