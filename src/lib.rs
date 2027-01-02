mod cache;
mod config;
pub mod credentials;
mod dashboard;
pub mod engine;
pub mod language;
#[cfg(target_os = "linux")]
pub mod local;
mod management;
mod metrics;
mod mirror;
mod net;
mod oci;
mod packages;
pub mod profile;
mod proxy;
pub mod qr;
#[cfg(target_os = "linux")]
mod reverse_health;
mod runtime;
mod smart_dns;
mod ssh;
mod telegram;
mod telegram_web;
pub mod tun;
mod turn;
pub mod updates;
mod vless;

use anyhow::Result;
pub use config::{Config, SAMPLE, document, fields, parse, schema};
use language::t;
pub use management::catalog;
pub use net::doctor::DEFAULT_URL;
pub use runtime::run;
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_rustls::rustls::crypto::CryptoProvider;
pub use turn::meeting;

pub trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}
pub type BoxIo = Box<dyn Io>;

fn provider() -> Arc<CryptoProvider> {
	Arc::new(tokio_rustls::rustls::crypto::aws_lc_rs::default_provider())
}

pub fn init() {
	dashboard::init_clock();
	let _ = tokio_rustls::rustls::crypto::aws_lc_rs::default_provider().install_default();
}

#[cfg(not(target_os = "linux"))]
pub async fn health(_: Config) -> Result<()> {
	anyhow::bail!(t(
		"Для health нужен procfs в Linux",
		"CLI health requires Linux procfs",
		"health 需要 Linux procfs"
	))
}

#[cfg(target_os = "linux")]
pub async fn health(cfg: Config) -> Result<()> {
	let reverse = reverse_health::address(&cfg)?;
	let mut addrs = cfg.local_listeners();
	let udp: Vec<_> = cfg
		.listeners
		.iter()
		.filter(|b| {
			matches!(
				b.kind,
				config::Input::TurnServer(_) | config::Input::TurnUdp(_)
			)
		})
		.map(|b| b.kind.listen())
		.collect();
	addrs.retain(|addr| !udp.contains(addr));
	anyhow::ensure!(
		!addrs.is_empty() || !udp.is_empty() || reverse.is_some(),
		t("Нет локальных входов", "no local listener", "无本地入站")
	);
	if let Some(address) = reverse
		&& reverse_health::check(&address).await?
	{
		return Ok(());
	}
	proxy::healthcheck(&addrs, false)?;
	proxy::healthcheck(&udp, true)
}

pub async fn check(mut cfg: Config, doctor: Option<url::Url>) -> Result<()> {
	cfg.management.check_profiles()?;
	if cfg.telegram.is_some() {
		telegram::Info::new(&cfg)?;
	}
	if doctor.is_some() {
		cfg.check_meetings()?;
		runtime::disable_forwards(&mut cfg);
	} else if let Err(error) = cfg.check_meetings() {
		eprintln!("{}: {error:#}", t("предупреждение", "warning", "警告"));
	}
	let has_upstreams = !cfg.upstreams.is_empty();
	let net = prepare(&mut cfg)?;
	println!(
		"{}",
		t("Конфигурация в порядке", "configuration OK", "配置正常")
	);
	if let Some(url) = doctor {
		let mut checked = false;
		for binding in &cfg.listeners {
			if let config::Input::TurnUdp(local) = &binding.kind {
				local.check().await?;
				println!(
					"{}",
					tr!(
						"Вход {} -> приёмник TURN доступен",
						"listener {} -> TURN receiver OK",
						"入站 {} -> TURN 接收端正常",
						binding.route.name
					)
				);
				checked = true;
			}
		}
		if has_upstreams || !checked {
			net.doctor(&url).await?;
		}
	}
	Ok(())
}
fn prepare(cfg: &mut Config) -> Result<Arc<net::Network>> {
	prepare_for(cfg, false)
}

fn prepare_for(cfg: &mut Config, managed: bool) -> Result<Arc<net::Network>> {
	if managed {
		cfg.check_meetings()?;
	}
	for (_, tls) in cfg.certificates() {
		proxy::tls_check(&tls)?;
	}
	net::Network::configured(cfg, managed)
}
