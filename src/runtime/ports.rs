use super::*;
use crate::{
	config::{Binding, Fingerprint, Input},
	dashboard,
	management::{Hub, Reporter},
	mirror::Gateway,
	net::Shutdown,
	proxy::{self, App},
	smart_dns, ssh,
};
use std::{collections::BTreeMap, net::SocketAddr};
use tokio::task::JoinSet;

#[derive(Default)]
struct Group {
	key: Vec<Fingerprint>,
	shutdown: Shutdown,
	jobs: JoinSet<Result<()>>,
	ports: BTreeMap<SocketAddr, proxy::sni::Port>,
	cache: Option<Arc<Cache>>,
	rules: Option<Arc<Rules>>,
}
impl Drop for Group {
	fn drop(&mut self) {
		self.shutdown.cancel(true);
	}
}

impl Group {
	fn new(key: Vec<Fingerprint>) -> Self {
		let mut group = Self::default();
		group.key = key;
		group.shutdown.begin();
		group
	}
	fn http(
		&mut self,
		addr: SocketAddr,
		names: Option<&[String]>,
		accept: proxy::Accept,
		app: App,
		net: Arc<Network>,
	) {
		if let Some(names) = names {
			self.ports
				.entry(addr)
				.or_default()
				.add(names, accept, app, net);
		} else {
			self.jobs
				.spawn(proxy::listener_with_accept(addr, accept, app, net));
		}
	}

	fn spawn(
		&mut self,
		net: &Network,
		b: Binding,
		web: &mut crate::telegram_web::access::Memory,
		names: Option<&[String]>,
	) -> Result<()> {
		let addr = b.kind.listen();
		let n = net.routed(&b.route, b.kind.label(), addr, self.shutdown.clone());
		match b.kind {
			Input::Socks(l, _) => self.jobs.spawn(proxy::socks(l, n)),
			Input::Mixed(l) => self.jobs.spawn(proxy::mixed(l, n)),
			Input::Http(l) => {
				self.http(
					addr,
					names,
					proxy::Accept::new(&l.tls)?,
					App::Http(l.auth, l.site),
					n,
				);
				return Ok(());
			}
			Input::Vless(v) => {
				self.jobs
					.spawn(proxy::listener(addr, v.tls.clone(), App::Vless(*v), n))
			}
			Input::TelegramWeb(w) => {
				let access = w.access(&b.route.name);
				let state = web.open(&access)?;
				let (accept, app) = crate::telegram_web::endpoint(*w, &n, access, state)?;
				self.http(addr, names, accept, app, n);
				return Ok(());
			}
			Input::Tunnel(t) => self.jobs.spawn(proxy::tunnel(t, n)),
			Input::TurnServer(t) => self.jobs.spawn(t.run(n.shutdown.clone())),
			Input::TurnUdp(t) => self.jobs.spawn(t.run(n.shutdown.clone())),
			Input::Ssh(s) => self
				.jobs
				.spawn(ssh::serve(*s, n.shutdown.clone(), n.metrics.clone())),
		};
		Ok(())
	}
	async fn ready(&mut self) -> Result<()> {
		for (addr, port) in std::mem::take(&mut self.ports) {
			self.jobs.spawn(port.listen(addr, self.shutdown.clone()));
		}
		let n = self.jobs.len();
		tokio::select! {
			biased;
			exit=self.jobs.join_next(),if n!=0=>failed(exit),
			r=self.shutdown.wait_ready(n)=>r,
		}
	}
	async fn stop(mut self, graceful: bool) -> Result<()> {
		self.shutdown.cancel(!graceful);
		if !graceful {
			self.jobs.shutdown().await;
		} else {
			while let Some(job) = self.jobs.join_next().await {
				job??;
			}
		}
		self.shutdown.drain().await;
		Ok(())
	}
}
fn failed(exit: Option<Result<Result<()>, tokio::task::JoinError>>) -> Result<()> {
	let task = exit.context("no task")??;
	task?;
	bail!("listener stopped")
}

type Groups = BTreeMap<String, Group>;

#[derive(Default)]
pub(super) struct Worker {
	groups: Groups,
	web: crate::telegram_web::access::Memory,
	generation: u64,
	net: Option<Arc<Network>>,
	stopped_metrics: Option<Arc<crate::metrics::Metrics>>,
	timeout: Option<Duration>,
	hub: Option<Arc<Hub>>,
	reporter: Option<Reporter>,
}
impl Worker {
	pub(super) fn running(&self) -> bool {
		self.net.is_some()
	}
	fn cache(&self) -> Option<Arc<Cache>> {
		self.groups.values().find_map(|g| g.cache.clone())
	}
	pub(super) async fn failure(&mut self) -> Result<()> {
		std::future::poll_fn(|cx| {
			for group in self.groups.values_mut() {
				if let std::task::Poll::Ready(Some(r)) = group.jobs.poll_join_next(cx) {
					return std::task::Poll::Ready(failed(Some(r)));
				}
			}
			std::task::Poll::Pending
		})
		.await
	}

	pub(super) async fn stop(&mut self, graceful: bool) -> Result<()> {
		let Some(net) = self.net.take() else {
			return Ok(());
		};
		self.stopped_metrics = Some(net.metrics.clone());
		let groups = std::mem::take(&mut self.groups);
		for g in groups.values() {
			g.shutdown.cancel(!graceful);
		}
		let limit = self.timeout.unwrap_or(Duration::from_secs(30));
		let deadline = tokio::time::Instant::now() + limit;
		if let Some(reporter) = self.reporter.take()
			&& graceful
		{
			let _ = tokio::time::timeout(limit.min(Duration::from_secs(1)), reporter.stop()).await;
		}
		self.hub = None;
		net.retire(None, !graceful);
		let drain = async {
			futures_util::future::try_join_all(groups.into_values().map(|g| g.stop(graceful)))
				.await?;
			net.drain().await;
			Ok(())
		};
		tokio::select! {
			result=drain=>return result,
			_=tokio::time::sleep_until(deadline)=>tracing::warn!(?limit,"shutdown timeout reached"),
			_=super::signal(), if graceful=>{},
		}
		net.retire(None, true);
		Ok(())
	}

	pub(super) async fn install(&mut self, plan: Plan) -> Result<Arc<View>> {
		let Plan {
			cfg,
			mut net,
			info,
			temporary,
			document,
		} = plan;
		if let Some(prior) = &self.net {
			Network::reuse(&mut net, prior);
		} else if let Some(metrics) = &self.stopped_metrics {
			// После неудачного отката графики Desktop продолжают читать прежние счётчики.
			Arc::get_mut(&mut net).unwrap().metrics = metrics.clone();
		}
		let certificates = self.deploy(cfg, net.clone(), None, temporary).await?;
		self.stopped_metrics = None;
		self.generation += 1;
		Ok(Arc::new(View {
			#[cfg(target_os = "linux")]
			ready: true,
			generation: self.generation,
			document,
			temporary,
			net,
			info,
			trial: None,
			certificates,
			hub: self.hub.clone(),
			agent: self
				.reporter
				.as_ref()
				.map(|reporter| reporter.agent.clone()),
			overlay: None,
			cache: self.cache().as_ref().map(Arc::downgrade),
			rules: self.groups.values().find_map(|g| g.rules.clone()),
			started: Instant::now(),
		}))
	}

	pub(super) async fn deploy(
		&mut self,
		mut cfg: Config,
		net: Arc<Network>,
		address: Option<String>,
		temporary: bool,
	) -> Result<Arc<dashboard::Certificates>> {
		let timeout = cfg.shutdown_timeout;
		let mut stage = Groups::new();
		let checkpoint = net.metrics.checkpoint();
		let mut names = Vec::new();
		for binding in &cfg.listeners {
			names.push(binding.route.name.clone());
		}
		if let (Some(m), Some(route)) = (&cfg.mirror, &cfg.mirror_route) {
			names.push(route.name.clone());
			names.extend(
				m.additional_ports()
					.map(|addr| format!("{}:{}", route.name, addr.port())),
			);
		}
		if let (Some(d), Some(smart)) = (&cfg.dns_route, &cfg.smart_dns) {
			for label in smart.labels() {
				names.push(format!("{}:{label}", d.name));
			}
		}
		cfg.desktop_metrics |= cfg.management.agent.is_some();
		let hub = cfg
			.management
			.hub
			.as_ref()
			.map(|options| Hub::new(options, self.hub.as_deref()));
		let agent = cfg
			.management
			.agent
			.take()
			.map(|options| options.prepare(&cfg, &net))
			.transpose()?;
		let pending = self.stage(cfg, &net, address, temporary, &mut stage, hub.clone());
		let result = tokio::time::timeout(Duration::from_secs(180), pending)
			.await
			.context("services startup timed out")
			.and_then(|r| r);
		let certs = match result {
			Ok(certs) => certs,
			Err(error) => {
				for group in stage.into_values() {
					let _ = group.stop(false).await;
				}
				net.retire(self.net.as_deref(), true);
				net.metrics.restore(checkpoint);
				return Err(error);
			}
		};
		if let Some(old) = self.net.replace(net.clone()) {
			old.retire(Some(&net), true);
		}
		net.metrics.retain(&names);
		for group in stage.values() {
			group.shutdown.release();
		}
		self.groups.append(&mut stage);
		self.timeout = timeout;
		net.start();
		self.hub = hub;
		self.reporter = match agent {
			Some(a) => Some(
				a.start(
					net,
					self.cache().as_ref().map(Arc::downgrade),
					certs.clone(),
					temporary,
					self.reporter.take(),
				)
				.await,
			),
			None => None,
		};
		Ok(certs)
	}

	async fn stage(
		&mut self,
		mut cfg: Config,
		net: &Arc<Network>,
		address: Option<String>,
		temporary: bool,
		stage: &mut Groups,
		hub: Option<Arc<Hub>>,
	) -> Result<Arc<dashboard::Certificates>> {
		let certs = if cfg.dashboard.is_some() || cfg.desktop_metrics {
			cfg.certificates()
		} else {
			Vec::new()
		};
		let sni = cfg.sni_groups()?;
		// DoH и SNI одного SmartDNS могут занимать разные общие адреса.
		// В обоих случаях перезапускаем их вместе с зависимыми входами.
		let mut owners = BTreeMap::new();
		for members in sni.values() {
			let leader = cfg
				.dns_route
				.as_ref()
				.and_then(|route| members.get_key_value(&route.name))
				.or_else(|| members.first_key_value())
				.context("empty SNI group")?
				.0;
			for name in members.keys() {
				owners.insert(name, leader);
			}
		}
		let mut desired: BTreeMap<String, Vec<Fingerprint>> = BTreeMap::new();
		for route in cfg
			.listeners
			.iter()
			.map(|b| &b.route)
			.chain(cfg.dns_route.iter())
			.chain(cfg.mirror_route.iter())
		{
			let key = owners.get(&route.name).copied().unwrap_or(&route.name);
			desired.entry(key.clone()).or_default().push(route.hash);
		}
		// Перестановка входов в YAML не должна рвать соединения. Порядок
		// выходов via уже учтён в отпечатке каждого маршрута.
		for hashes in desired.values_mut() {
			hashes.sort_unstable();
		}
		let removed = self
			.groups
			.iter()
			.filter(|(k, g)| desired.get(*k) != Some(&g.key))
			.map(|(k, _)| k.clone())
			.collect::<Vec<_>>();
		let mut retired_cache = None;
		for key in removed {
			if let Some(g) = self.groups.remove(&key) {
				if let Some(cache) = &g.cache {
					retired_cache = Some(Arc::downgrade(cache));
				}
				g.stop(false).await?;
			}
		}
		// Последняя фоновая операция с диском может ещё держать нашу .lock.
		if let Some(old) = retired_cache {
			tokio::time::timeout(Duration::from_secs(5), async {
				while old.strong_count() != 0 {
					tokio::time::sleep(Duration::from_millis(10)).await;
				}
			})
			.await
			.context("previous cache is still busy")?;
		}
		for (key, hash) in desired {
			if !self.groups.contains_key(&key) {
				stage.insert(key, Group::new(hash));
			}
		}
		for binding in cfg.listeners {
			let key = owners
				.get(&binding.route.name)
				.copied()
				.unwrap_or(&binding.route.name);
			if let Some(g) = stage.get_mut(key) {
				let names = sni
					.get(&binding.kind.listen())
					.and_then(|members| members.get(&binding.route.name))
					.map(Vec::as_slice);
				g.spawn(net, binding, &mut self.web, names)?;
			}
		}
		let mut cache = self.cache();
		if let (Some(m), Some(route)) = (cfg.mirror, cfg.mirror_route) {
			let key = owners.get(&route.name).copied().unwrap_or(&route.name);
			if let Some(g) = stage.get_mut(key) {
				cache = cfg
					.cache
					.take()
					.filter(|c| c.enabled)
					.map(Cache::open)
					.transpose()?;
				g.cache = cache.clone();
				let n = net.routed(&route, "mirror", m.listen, g.shutdown.clone());
				let accept = proxy::Accept::new(&m.tls)?;
				let gateway = Gateway::new(m, cache.clone())?;
				let addr = gateway.cfg.listen;
				let names = sni
					.get(&addr)
					.and_then(|members| members.get(&route.name))
					.map(Vec::as_slice);
				// Дополнительные порты используют основное имя зеркала.
				for extra in gateway.cfg.additional_ports() {
					g.http(
						extra,
						names.map(|hosts| &hosts[..1]),
						accept.clone(),
						App::Mirror(gateway.at_port(extra.port())),
						n.observed(&format!("{}:{}", route.name, extra.port()), "mirror", extra),
					);
				}
				g.http(addr, names, accept, App::Mirror(gateway), n);
			}
		}
		if let (Some(s), Some(route)) = (cfg.smart_dns, cfg.dns_route)
			&& let Some(g) = stage.get_mut(&route.name)
		{
			let n = net.subset(&route.via, g.shutdown.clone(), net.metrics.clone());
			g.rules = smart_dns::start(
				s,
				&mut g.ports,
				n,
				cfg.dns.system(),
				&route.name,
				&mut g.jobs,
			)
			.await?;
		}
		let certs = Arc::new(dashboard::Certificates::watch(certs));
		// Служебные порты всегда видят полный новый набор выходов и флаг временного запуска.
		if address.is_some() || cfg.metrics.is_some() || cfg.dashboard.is_some() || hub.is_some() {
			let g = stage
				.entry(":admin".into())
				.or_insert_with(|| Group::new(vec![]));
			let all = (0..cfg.names.len()).collect::<Vec<_>>();
			let n = net.subset(&all, g.shutdown.clone(), net.metrics.clone());
			#[cfg(target_os = "linux")]
			if let Some(addr) = address {
				g.jobs.spawn(reverse_health::serve(addr, n.clone()));
			}
			if let (Some(options), Some(h)) = (cfg.management.hub, hub.as_ref()) {
				g.jobs.spawn(proxy::listener(
					options.listen,
					options.tls,
					App::Hub(h.clone()),
					n.clone(),
				));
			}
			if let Some(l) = cfg.metrics {
				g.jobs.spawn(proxy::listener(
					l.listen,
					l.tls,
					App::Metrics(l.auth, cache.clone()),
					n.clone(),
				));
			}
			if let Some(d) = cfg.dashboard {
				let addr = d.listen;
				let tls = d.tls.clone();
				let board =
					dashboard::Dashboard::new(d, n.clone(), cache, temporary, certs.clone())
						.with_hub(hub);
				g.jobs.spawn(proxy::listener(
					addr,
					tls,
					App::Dashboard(Box::new(board)),
					n,
				));
			}
		}
		for group in stage.values_mut() {
			group.ready().await?;
		}
		Ok(certs)
	}
}
