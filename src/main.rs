#[cfg(target_os = "linux")]
#[path = "../shared/clients/mod.rs"]
pub mod clients;
mod service;
#[cfg(target_os = "linux")]
mod tui;
#[cfg(target_os = "linux")]
#[path = "../shared/wizard.rs"]
pub mod wizard;

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand};
use retriever_core::{self as core, Config, check, credentials};
use std::path::PathBuf;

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
	/// Process IP packets on a preconfigured Linux TUN device
	#[cfg(target_os = "linux")]
	Tun {
		#[arg(short, long, env = "RETR_CONFIG")]
		config: Option<PathBuf>,
		#[arg(long, value_name = "KEY=VALUE")]
		set: Vec<String>,
		/// Existing TUN interface, without address or route changes
		#[arg(long)]
		device: String,
		/// Local proxy listener whose upstream chain is the default route
		#[arg(long)]
		listener: String,
		/// Accepted client address ranges
		#[arg(long, required = true, value_name = "CIDR")]
		source: Vec<ipnet::IpNet>,
		/// Override the upstream chain for a domain suffix or subnet
		#[arg(long, value_name = "DOMAIN_OR_CIDR=LISTENER")]
		route: Vec<String>,
		/// Drop captured packets for this subnet
		#[arg(long, value_name = "CIDR")]
		exclude: Vec<ipnet::IpNet>,
	},
	/// Validate configuration, credentials and key files without contacting upstreams
	Check(Settings),
	/// Check local listeners and registered reverse SSH forwards
	Health(Settings),
	/// Validate settings and probe an HTTPS URL through each upstream
	Doctor {
		#[command(flatten)]
		settings: Settings,
		#[arg(long, default_value = core::DEFAULT_URL)]
		url: url::Url,
	},
	/// Print a minimal configuration
	GenerateConfig,
	/// Export Apple DNS settings from SmartDNS as an unsigned .mobileconfig
	GenerateMobileconfig {
		#[command(flatten)]
		settings: Settings,
		/// Use DNS over TLS on port 853 instead of DNS over HTTPS
		#[arg(long)]
		dot: bool,
	},
	/// Print the JSON Schema for editing Retriever YAML files
	GenerateSchema,
	/// Generate a random VLESS UUID (v4)
	Uuid,
	/// Generate a REALITY X25519 key pair and short ID as environment settings
	RealityKeypair,
	/// Generate an Ed25519 key pair for one end of a Retriever TURN tunnel
	TurnKeypair,
	Version,
	/// Show third-party license notices
	Licenses,
	Install {
		#[command(flatten)]
		target: Instance,
		/// Configure the instance interactively before starting the service
		#[cfg(target_os = "linux")]
		#[arg(short, long)]
		interactive: bool,
	},
	/// Configure Retriever and manage local services in the terminal
	#[cfg(target_os = "linux")]
	Tui(tui::Target),
	/// Create or edit Retriever YAML interactively
	#[cfg(target_os = "linux")]
	Setup {
		#[command(flatten)]
		target: tui::Target,
		#[arg(long, hide = true, requires = "config")]
		for_install: bool,
	},
	/// Configure development tools, mirrors and proxies
	#[cfg(target_os = "linux")]
	Env(tui::Target),
	/// Check for or install a stable release on all Linux service instances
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
	/// Serve the read-only dashboard at /stats, e.g. 127.0.0.1:9091
	#[arg(long)]
	dashboard_listen: Option<std::net::SocketAddr>,
	/// Time to drain active transfers on SIGTERM or Ctrl+C (default 30s)
	#[arg(long)]
	shutdown_timeout: Option<String>,
}
impl Settings {
	fn load(self) -> Result<Config> {
		core::parse(&self.document()?)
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
		if let Some(addr) = self.dashboard_listen {
			self.set.push(format!("dashboard.listen={addr}"));
		}
		if let Some(timeout) = self.shutdown_timeout {
			self.set.push(format!("shutdownTimeout={timeout}"));
		}
		core::document(self.config.as_deref(), &self.set, self.no_auth)
	}
}
fn main() -> Result<()> {
	core::init();
	use Action::*;
	let action = Cli::parse().command;
	match action {
		Uuid => println!("{}", credentials::uuid()?.as_str()),
		TurnKeypair => println!("{}", credentials::turn_keypair()?.as_str()),
		RealityKeypair => println!("{}", credentials::reality()?.as_str()),
		GenerateConfig => print!("{}", core::SAMPLE),
		GenerateSchema => println!("{}", serde_json::to_string_pretty(&core::schema())?),
		Licenses => print!("{}", include_str!("../THIRD_PARTY_NOTICES")),
		Version => println!("retriever {}", env!("CARGO_PKG_VERSION")),
		#[cfg(target_os = "linux")]
		Install {
			target,
			interactive,
		} => service::install(target.instance.as_deref(), interactive)?,
		#[cfg(not(target_os = "linux"))]
		Install { target } => service::install(target.instance.as_deref(), false)?,
		#[cfg(target_os = "linux")]
		Tui(target) => tui::run(target, tui::Mode::Home)?,
		#[cfg(target_os = "linux")]
		Setup {
			target,
			for_install,
		} => tui::run(target, tui::Mode::Setup { for_install })?,
		#[cfg(target_os = "linux")]
		Env(target) => tui::run(target, tui::Mode::Environment)?,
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
			tokio::runtime::Runtime::new()?.block_on(async {
				match other {
					GenerateMobileconfig { settings, dot } => {
						let dns = settings.load()?.smart_dns.context("smartDns required")?;
						print!("{}", dns.mobileconfig(dot)?);
						Ok(())
					}
					#[cfg(target_os = "linux")]
					Tun {
						config,
						set,
						device,
						listener,
						source,
						route,
						exclude,
					} => {
						let cfg = core::parse(&core::document(config.as_deref(), &set, false)?)?;
						core::tun::linux(cfg, &device, listener, source, route, exclude).await
					}
					#[cfg(target_os = "linux")]
					Run(s) => {
						let path = s.config.clone().unwrap_or_else(|| "config.yaml".into());
						core::local::run(s.document()?, &path).await
					}
					#[cfg(not(target_os = "linux"))]
					Run(s) => core::run(s.document()?).await,
					Check(s) => check(s.load()?, None).await,
					Doctor { settings, url } => check(settings.load()?, Some(url)).await,
					#[cfg(target_os = "linux")]
					Health(s) => {
						let path = s.config.clone().unwrap_or_else(|| "config.yaml".into());
						core::local::health(s.load()?, &path).await
					}
					#[cfg(not(target_os = "linux"))]
					Health(s) => core::health(s.load()?).await,
					_ => unreachable!(),
				}
			})?;
		}
	}
	Ok(())
}
