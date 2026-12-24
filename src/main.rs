mod cache;
mod config;
mod metrics;
mod mirror;
mod net;
mod oci;
mod packages;
mod proxy;
mod service;
mod ssh;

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
	/// Check configured local listener ports
	Health(Settings),
	/// Validate settings and probe an HTTPS URL through each upstream
	Doctor {
		#[command(flatten)]
		settings: Settings,
		#[arg(long, default_value = "https://registry-1.docker.io/v2/")]
		url: url::Url,
	},
	/// Print a minimal configuration
	GenerateConfig,
	Version,
	Install(Instance),
	Update,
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
	fn load(mut self) -> Result<Config> {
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
		config::read(self.config.as_deref(), &self.set, self.no_auth)
	}
}
fn main() -> Result<()> {
	use Action::*;
	let action = Cli::parse().command;
	match action {
		GenerateConfig => print!("{}", config::SAMPLE),
		Version => println!("retriever {}", env!("CARGO_PKG_VERSION")),
		Install(i) => service::manage("install", i.instance.as_deref(), false)?,
		Update => service::manage("update", None, false)?,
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
					Run(s) => launch(s.load()?, false, None).await,
					Check(s) => launch(s.load()?, true, None).await,
					Doctor { settings, url } => launch(settings.load()?, true, Some(url)).await,
					Health(s) => health(s.load()?).await,
					_ => unreachable!(),
				}
			})?;
		}
	}
	Ok(())
}

async fn health(cfg: Config) -> Result<()> {
	let mut addrs = Vec::new();
	if let Some(s) = cfg.server {
		addrs.push(s.listen)
	}
	if let Some(s) = cfg.mirror {
		addrs.push(s.listen)
	}
	for l in [cfg.socks, cfg.http, cfg.metrics].into_iter().flatten() {
		addrs.push(l.listen)
	}
	ensure!(
		!addrs.is_empty() || !cfg.tunnels.is_empty(),
		"no local listener"
	);
	for t in cfg.tunnels {
		proxy::tunnel_health(t.listen)?;
	}
	for addr in addrs {
		proxy::healthcheck(addr).await?;
	}
	Ok(())
}

async fn launch(mut cfg: Config, check: bool, doctor: Option<url::Url>) -> Result<()> {
	// Диагностика не должна публиковать обратные порты на удалённом сервере.
	if doctor.is_some() {
		for upstream in &mut cfg.upstreams {
			if let config::Upstream::Ssh(s) = upstream {
				s.reverse.clear();
				s.pool.min_connections = 0;
			}
		}
	}
	let net = net::Network::new(cfg.upstreams, cfg.metrics.is_some())?;
	if let Some(m) = &cfg.mirror {
		proxy::tls_check(&m.tls)?;
	}
	for l in [&cfg.http, &cfg.metrics].into_iter().flatten() {
		proxy::tls_check(&l.tls)?;
	}
	if check {
		println!("configuration OK");
		if let Some(url) = doctor {
			net.doctor(&url).await?;
		}
		return Ok(());
	}
	let mut jobs = JoinSet::new();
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
	if let Some(m) = cfg.mirror {
		jobs.spawn(proxy::listener(
			m.listen,
			m.tls.clone(),
			proxy::App::Mirror(mirror::Gateway::new(m, cache)),
			net.clone(),
		));
	}
	if let Some(s) = cfg.server {
		jobs.spawn(ssh::serve(s, net.shutdown.clone(), net.metrics.clone()));
	}
	if let Some(s) = cfg.socks {
		jobs.spawn(proxy::socks(s, net.clone()));
	}
	if let Some(h) = cfg.http {
		jobs.spawn(proxy::listener(
			h.listen,
			h.tls,
			proxy::App::Http(h.auth),
			net.clone(),
		));
	}
	for t in cfg.tunnels {
		jobs.spawn(proxy::tunnel(t, net.clone()));
	}
	net.start();
	let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
	tokio::select! {
		_ = term.recv() => {},
		result = tokio::signal::ctrl_c() => result?,
		exit = jobs.join_next(), if !jobs.is_empty() => {
			let listener = exit.context("no task")??;
			listener?;
			bail!("listener stopped");
		}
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
		_ = tokio::signal::ctrl_c() => {},
		_ = term.recv() => {},
	}
	Ok(())
}
