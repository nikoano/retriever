mod cache;
mod config;
mod credentials;
mod metrics;
mod mirror;
mod net;
mod oci;
mod packages;
mod proxy;
mod reverse_health;
mod runtime;
mod service;
mod smart_dns;
mod ssh;
mod telegram;
mod vless;

use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Parser, Subcommand};
use config::Config;
use std::{path::PathBuf, sync::Arc};
use tokio::{
	io::{AsyncRead, AsyncWrite},
	task::JoinSet,
};
use tokio_rustls::rustls::crypto::CryptoProvider;

pub trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}
pub type BoxIo = Box<dyn Io>;

fn provider() -> Arc<CryptoProvider> {
	Arc::new(tokio_rustls::rustls::crypto::aws_lc_rs::default_provider())
}

#[derive(Parser)]
#[command(version, about)]
struct Cli {
	#[command(subcommand)]
	command: Action,
}
#[derive(Subcommand)]
enum Action {
	/// Run all configured listeners
	Run(Settings),
	/// Validate configuration, credentials and key files without contacting upstreams
	Check(Settings),
	/// Check local listeners and registered reverse SSH forwards
	Health(Settings),
	/// Validate settings and probe an HTTPS URL through each upstream
	Doctor {
		#[command(flatten)]
		settings: Settings,
		#[arg(long, default_value = net::doctor::DEFAULT_URL)]
		url: url::Url,
	},
	/// Print a minimal configuration
	GenerateConfig,
	/// Generate a random VLESS UUID (v4)
	Uuid,
	/// Generate a REALITY X25519 key pair and short ID as environment settings
	RealityKeypair,
	Version,
	/// Show third-party license notices
	Licenses,
	Install(Instance),
	Update(service::Update),
	Uninstall {
		#[arg(long)]
		purge: bool,
	},
	Start(Instance),
	Stop(Instance),
	Restart(Instance),
	Status(Instance),
	Logs(Instance),
	Enable(Instance),
	Disable(Instance),
}
#[derive(Args)]
struct Instance {
	#[arg(long)]
	instance: Option<String>,
}
#[derive(Args)]
struct Settings {
	#[arg(short, long, env = "RETR_CONFIG")]
	config: Option<PathBuf>,
	/// Override a YAML value, e.g. --set cache.maxSize=5GiB
	#[arg(long, value_name = "KEY=VALUE")]
	set: Vec<String>,
	/// Explicitly allow anonymous read-only mirror requests
	#[arg(long)]
	no_auth: bool,
	#[arg(long)]
	cache: bool,
	#[arg(long)]
	cache_max_size: Option<String>,
	#[arg(long)]
	cache_ttl: Option<String>,
	/// Start a separate Prometheus listener, e.g. 127.0.0.1:9090
	#[arg(long)]
	metrics_listen: Option<std::net::SocketAddr>,
	/// Time to drain active transfers on SIGTERM or Ctrl+C (default 30s)
	#[arg(long)]
	shutdown_timeout: Option<String>,
}
impl Settings {
	fn load(self) -> Result<Config> {
		config::parse(&self.document()?)
	}
	fn document(mut self) -> Result<noyalib::Value> {
		if self.cache {
			self.set.push("cache.enabled=true".into())
		}
		if let Some(size) = self.cache_max_size {
			self.set.push(format!("cache.maxSize={size}"))
		}
		if let Some(ttl) = self.cache_ttl {
			self.set.push(format!("cache.ttl={ttl}"))
		}
		if let Some(addr) = self.metrics_listen {
			self.set.push(format!("metrics.listen={addr}"));
		}
		if let Some(timeout) = self.shutdown_timeout {
			self.set.push(format!("shutdownTimeout={timeout}"));
		}
		config::document(self.config.as_deref(), &self.set, self.no_auth)
	}
}
fn main() -> Result<()> {
	use Action::*;
	let action = Cli::parse().command;
	match action {
		Uuid => println!("{}", credentials::uuid()?.as_str()),
		RealityKeypair => println!("{}", credentials::reality()?.as_str()),
		GenerateConfig => print!("{}", config::SAMPLE),
		Licenses => print!("{}", include_str!("../THIRD_PARTY_NOTICES")),
		Version => println!("retriever {}", env!("CARGO_PKG_VERSION")),
		Install(i) => service::manage("install", i.instance.as_deref(), false)?,
		Update(options) => service::update(options)?,
		Uninstall { purge } => service::manage("uninstall", None, purge)?,
		Start(i) => service::manage("start", i.instance.as_deref(), false)?,
		Stop(i) => service::manage("stop", i.instance.as_deref(), false)?,
		Restart(i) => service::manage("restart", i.instance.as_deref(), false)?,
		Status(i) => service::manage("status", i.instance.as_deref(), false)?,
		Logs(i) => service::manage("logs", i.instance.as_deref(), false)?,
		Enable(i) => service::manage("enable", i.instance.as_deref(), false)?,
		Disable(i) => service::manage("disable", i.instance.as_deref(), false)?,
		other => {
			tracing_subscriber::fmt()
				.with_writer(std::io::stderr)
				.with_max_level(tracing::Level::INFO)
				.init();
			let _ = tokio_rustls::rustls::crypto::aws_lc_rs::default_provider().install_default();
			tokio::runtime::Runtime::new()?.block_on(async {
				match other {
					Run(s) => runtime::run(s.document()?).await,
					Check(s) => check(s.load()?, None).await,
					Doctor { settings, url } => check(settings.load()?, Some(url)).await,
					Health(s) => health(s.load()?).await,
					_ => unreachable!(),
				}
			})?;
		}
	}
	Ok(())
}

async fn health(cfg: Config) -> Result<()> {
	let reverse = reverse_health::address(&cfg)?;
	let mut addrs = Vec::new();
	if let Some(s) = &cfg.smart_dns {
		addrs.extend(s.listeners());
	}
	if let Some(s) = cfg.vless {
		addrs.push(s.listen)
	}
	if let Some(s) = cfg.server {
		addrs.push(s.listen)
	}
	if let Some(s) = cfg.mirror
		&& !addrs.contains(&s.listen)
	{
		addrs.push(s.listen)
	}
	for l in [cfg.socks, cfg.http, cfg.metrics].into_iter().flatten() {
		addrs.push(l.listen)
	}
	ensure!(
		!addrs.is_empty() || !cfg.tunnels.is_empty() || reverse.is_some(),
		"no local listener"
	);
	if let Some(address) = reverse
		&& reverse_health::check(&address).await?
	{
		return Ok(());
	}
	for t in cfg.tunnels {
		proxy::tunnel_health(t.listen)?;
	}
	for addr in addrs {
		proxy::healthcheck(addr).await?;
	}
	Ok(())
}

async fn check(mut cfg: Config, doctor: Option<url::Url>) -> Result<()> {
	if cfg.telegram.is_some() {
		telegram::Info::new(&cfg)?;
	}
	if doctor.is_some() {
		runtime::disable_forwards(&mut cfg);
	}
	let net = prepare(&mut cfg)?;
	println!("configuration OK");
	if let Some(url) = doctor {
		net.doctor(&url).await?;
	}
	Ok(())
}
fn prepare(cfg: &mut Config) -> Result<Arc<net::Network>> {
	let net = net::Network::new(
		std::mem::take(&mut cfg.upstreams),
		cfg.metrics.is_some() || cfg.telegram.is_some(),
		cfg.mirror.is_some(),
		cfg.smart_dns.is_some(),
		&cfg.dns,
	)?;
	if let Some(s) = &cfg.smart_dns {
		proxy::tls_check(&s.tls)?;
	}
	if let Some(m) = &cfg.mirror {
		proxy::tls_check(&m.tls)?;
	}
	for l in [&cfg.http, &cfg.metrics].into_iter().flatten() {
		proxy::tls_check(&l.tls)?;
	}
	Ok(net)
}
async fn services(
	mut cfg: Config,
	net: Arc<net::Network>,
	reverse: Option<String>,
	managed: Option<runtime::Startup>,
	stop: impl Future<Output = bool>,
) -> Result<()> {
	let temporary = managed.as_ref().is_some_and(|s| s.temporary);
	let mut jobs = JoinSet::new();
	tokio::pin!(stop);
	net.shutdown.begin();
	if let Some(address) = reverse {
		jobs.spawn(reverse_health::serve(address, net.clone(), temporary));
	}
	let cache = cfg
		.cache
		.filter(|c| c.enabled)
		.map(cache::Cache::open)
		.transpose()?;
	if let Some(l) = cfg.metrics {
		jobs.spawn(proxy::listener(
			l.listen,
			l.tls,
			proxy::App::Metrics(l.auth, cache.clone()),
			net.clone(),
		));
	}
	let rules = if let Some(smart) = cfg.smart_dns {
		let shared = cfg.mirror.take_if(|m| smart.shares(m));
		let start = smart_dns::start(
			smart,
			shared,
			cache.clone(),
			net.clone(),
			cfg.dns.system(),
			&mut jobs,
		);
		tokio::select! {
			_ = &mut stop => return Ok(()),
			result = start => result?,
		}
	} else {
		None
	};
	if let Some(m) = cfg.mirror {
		jobs.spawn(proxy::listener(
			m.listen,
			m.tls.clone(),
			proxy::App::Mirror(mirror::Gateway::new(m, cache.clone())),
			net.clone(),
		));
	}
	if let Some(s) = cfg.server {
		jobs.spawn(ssh::serve(s, net.shutdown.clone(), net.metrics.clone()));
	}
	if let Some(s) = cfg.socks {
		jobs.spawn(proxy::socks(s, net.clone()));
	}
	if let Some(v) = cfg.vless {
		jobs.spawn(proxy::listener(
			v.listen,
			v.tls.clone(),
			proxy::App::Vless(v),
			net.clone(),
		));
	}
	if let Some(h) = cfg.http {
		jobs.spawn(proxy::listener(
			h.listen,
			h.tls,
			proxy::App::Http(h.auth, h.site),
			net.clone(),
		));
	}
	for t in cfg.tunnels {
		jobs.spawn(proxy::tunnel(t, net.clone()));
	}
	let failed = |exit: Option<Result<Result<()>, tokio::task::JoinError>>| -> Result<()> {
		let listener = exit.context("no task")??;
		listener?;
		bail!("listener stopped");
	};
	let count = jobs.len();
	tokio::select! {
		exit = jobs.join_next()=>return failed(exit),
		_ = &mut stop=>return Ok(()),
		result = net.shutdown.wait_ready(count)=>result?
	}
	net.start();
	if let Some(start) = managed {
		start.publish(&net, cache.as_ref(), rules);
	}
	tokio::select! {
		graceful=stop=>if !graceful {net.shutdown.stop.cancel();return Ok(())},
		exit = jobs.join_next()=>return failed(exit),
	}
	net.shutdown.stop.cancel();
	let limit = cfg
		.shutdown_timeout
		.unwrap_or(std::time::Duration::from_secs(30));
	let drain = async {
		// Сначала прекращаем приём, чтобы не потерять только что принятое соединение.
		while let Some(job) = jobs.join_next().await {
			job??;
		}
		net.shutdown.active.close();
		net.shutdown.active.wait().await;
		Ok::<_, anyhow::Error>(())
	};
	tokio::select! {
		result = drain => result?,
		_ = tokio::time::sleep(limit) => tracing::warn!(?limit, "shutdown timeout reached"),
		_ = runtime::signal() => {},
	}
	Ok(())
}
