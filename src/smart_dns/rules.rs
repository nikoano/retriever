use crate::{language::t, tr};
mod history;
mod profiles;
mod snapshot;
mod sources;
#[cfg(test)]
mod tests;

use super::geo;
use crate::net::Network;
use anyhow::Result;
pub(crate) use history::age;
use serde::Deserialize;
use snapshot::{Entry, Origin, Snapshot};
use std::{
	fmt,
	net::IpAddr,
	path::PathBuf,
	sync::{Arc, RwLock},
	time::{Duration, SystemTime},
};
use tokio::{sync::Mutex, time::sleep};
use url::Host;

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Route {
	#[default]
	Direct,
	Proxy,
}

impl fmt::Display for Route {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str(match self {
			Self::Direct => "direct",
			Self::Proxy => "proxy",
		})
	}
}

#[derive(Default, Deserialize, Hash)]
#[serde(default, deny_unknown_fields)]
struct Group {
	profiles: Vec<String>,
	domains: Vec<String>,
	files: Vec<PathBuf>,
	sources: Vec<String>,
	cidrs: Vec<String>,
	countries: Vec<String>,
}

#[derive(Deserialize, Hash)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Config {
	default: Route,
	direct: Group,
	proxy: Group,
	#[serde(rename = "geoIp")]
	pub geo_ip: geo::Config,
	#[serde(with = "awhile::serde")]
	refresh_interval: Duration,
	directory: PathBuf,
}

impl Default for Config {
	fn default() -> Self {
		Self {
			default: Route::Direct,
			direct: Group::default(),
			proxy: Group::default(),
			geo_ip: geo::Config::default(),
			refresh_interval: Duration::from_secs(6 * 3600),
			directory: "./smartdns".into(),
		}
	}
}

impl Config {
	pub fn proxy_default(&self) -> bool {
		self.default == Route::Proxy
	}
	fn uses_countries(&self) -> bool {
		!self.direct.countries.is_empty() || !self.proxy.countries.is_empty()
	}
	fn dynamic(&self) -> bool {
		[&self.direct, &self.proxy]
			.into_iter()
			.any(|g| !g.files.is_empty() || !g.sources.is_empty())
	}
}

// Host::parse нормализует IDN, но допускает экранирование URL, которого в DNS и SNI быть не должно.
pub fn normalize(host: &str) -> Option<String> {
	if host.is_empty()
		|| host.len() > 1024
		|| host.contains('%')
		|| host.chars().any(char::is_control)
	{
		return None;
	}
	let Host::Domain(mut name) = Host::parse(host).ok()? else {
		return None;
	};
	if name.ends_with('.') {
		name.pop();
	}
	(name.len() <= 253
		&& name.contains('.')
		&& name.split('.').all(|label| {
			!label.is_empty()
				&& label.len() <= 63
				&& !label.starts_with('-')
				&& !label.ends_with('-')
				&& label
					.bytes()
					.all(|c| c.is_ascii_alphanumeric() || c == b'-')
		}))
	.then_some(name)
}

struct State {
	snapshot: Arc<Snapshot>,
	checked: Option<SystemTime>,
	success: Option<SystemTime>,
	changed: Option<SystemTime>,
	cached: bool,
	failed: bool,
}

pub struct Rules {
	config: Arc<Config>,
	net: Arc<Network>,
	geo: Option<Arc<geo::Database>>,
	state: RwLock<State>,
	history: Arc<history::History>,
	updating: Mutex<()>,
}

impl Rules {
	pub async fn load(mut config: Config, net: Arc<Network>) -> Result<Arc<Self>> {
		let geo_config = std::mem::take(&mut config.geo_ip);
		let config = Arc::new(config);
		let history = Arc::new(history::History::new(&config));
		let (initial, cached) =
			sources::snapshot(config.clone(), &net, true, history.clone()).await?;
		let checked = (!cached).then(SystemTime::now);
		let geo = if config.uses_countries() {
			Some(geo::Database::load(geo_config, net.clone(), &config.directory).await?)
		} else {
			None
		};

		let rules = Arc::new(Self {
			config,
			net,
			geo,
			history,
			state: RwLock::new(State {
				snapshot: Arc::new(initial),
				checked,
				success: checked,
				changed: None,
				cached,
				failed: false,
			}),
			updating: Mutex::new(()),
		});
		if rules.config.dynamic() {
			let weak = Arc::downgrade(&rules);
			let stop = rules.net.shutdown.stop.clone();
			let interval = rules.config.refresh_interval;
			tokio::spawn(async move {
				let refresh = async {
					let mut delay = if cached { Duration::ZERO } else { interval };
					loop {
						sleep(delay).await;
						let Some(current) = weak.upgrade() else {
							break;
						};
						if let Err(error) = current.reload().await {
							tracing::warn!(%error,"SmartDNS refresh failed, keeping previous rules");
						}
						delay = interval;
					}
				};
				tokio::select! {
					_ = stop.cancelled()=>(),
					_ = refresh=>(),
				}
			});
		}
		Ok(rules)
	}

	async fn reload(&self) -> Result<()> {
		let _guard = self.updating.lock().await;
		let fresh = sources::snapshot(self.config.clone(), &self.net, false, self.history.clone())
			.await
			.map(|(snapshot, _)| Arc::new(snapshot));
		let old = self.current();
		let changed = fresh.as_ref().is_ok_and(|next| next != &old);
		let mut state = self.state.write().unwrap();
		state.checked = Some(SystemTime::now());
		state.failed = fresh.is_err();
		if let Ok(snapshot) = &fresh {
			state.success = state.checked;
			state.cached = false;
			if changed {
				state.changed = state.checked;
				state.snapshot = snapshot.clone();
			}
		}
		drop(state);
		fresh.map(|_| ())
	}

	pub async fn refresh(&self) -> Result<()> {
		let lists = self.reload().await;
		if let Some(db) = &self.geo {
			db.refresh().await?;
		}
		lists
	}

	fn current(&self) -> Arc<Snapshot> {
		self.state.read().unwrap().snapshot.clone()
	}

	pub fn domain(&self, host: &str) -> Option<Route> {
		self.current().domain(host).map(|(_, rule)| rule.route)
	}

	pub fn uses_ip(&self) -> bool {
		self.geo.is_some() || !self.current().cidrs.is_empty()
	}

	fn lookup(&self, host: &str, ip: Option<IpAddr>, explain: bool) -> (Route, Option<String>) {
		let current = self.current();
		if let Some((name, entry)) = current.domain(host) {
			return (
				entry.route,
				explain.then(|| {
					let wildcard = if name.starts_with('.') { "*" } else { "" };
					tr!(
						"домен {wildcard}{name}, {}",
						"domain {wildcard}{name}, {}",
						"域名 {wildcard}{name}，{}",
						entry.origin
					)
				}),
			);
		}
		if let Some(ip) = ip {
			if let Some((network, entry)) = current.cidr(ip) {
				return (
					entry.route,
					explain.then(|| {
						tr!(
							"сеть {network}, {}",
							"network {network}, {}",
							"网段 {network}，{}",
							entry.origin
						)
					}),
				);
			}
			if let Some(code) = self
				.geo
				.as_ref()
				.and_then(|db| db.country(ip.to_canonical()))
				&& let Some(entry) = current.countries.get(&code)
			{
				return (
					entry.route,
					explain.then(|| {
						tr!(
							"страна {code}, GeoIP",
							"country {code}, GeoIP",
							"国家/地区 {code}，GeoIP"
						)
					}),
				);
			}
		}
		(
			self.config.default,
			explain.then(|| t("по умолчанию", "default", "默认").to_owned()),
		)
	}

	pub fn decide(&self, host: &str, ip: Option<IpAddr>) -> Route {
		self.lookup(host, ip, false).0
	}

	pub fn route_for(&self, host: &str, ips: &[IpAddr]) -> Route {
		if let Some(route) = self.domain(host) {
			return route;
		}
		if ips.is_empty() {
			return self.config.default;
		}
		if ips
			.iter()
			.any(|ip| self.decide(host, Some(*ip)) == Route::Proxy)
		{
			Route::Proxy
		} else {
			Route::Direct
		}
	}

	pub fn explain(&self, host: &str, ip: Option<IpAddr>) -> String {
		let (route, reason) = self.lookup(host, ip, true);
		format!("{route} — {}", reason.unwrap_or_default())
	}

	pub fn refresh_failed(&self) -> bool {
		self.state.read().unwrap().failed
	}

	pub fn geo_refresh_failed(&self) -> bool {
		self.geo.as_ref().is_some_and(|db| db.refresh_failed())
	}

	pub fn source_status(&self) -> Vec<String> {
		let mut sources = self.history.statuses();
		if let Some(db) = &self.geo {
			sources.push(db.source_status());
		}
		sources
	}

	pub fn status(&self) -> String {
		let state = self.state.read().unwrap();
		let s = &state.snapshot;
		let result = if state.failed {
			t(
				"ошибка, сохранены предыдущие правила",
				"failed, previous rules retained",
				"更新失败，保留原规则",
			)
		} else if state.cached {
			t("из кеша", "cached", "来自缓存")
		} else {
			t("успешно", "success", "成功")
		};
		let mut text = tr!(
			"SmartDNS · по умолчанию {}\nДоменов {} · сетей {} · стран {}\nПроверка {} ({result}) · успех {} · изменение правил {}",
			"SmartDNS · default {}\nDomains {} · networks {} · countries {}\nChecked {} ({result}) · success {} · rules changed {}",
			"SmartDNS · 默认 {}\n域名 {} · 网段 {} · 国家/地区 {}\n检查 {}（{result}）· 成功 {} · 规则更改 {}",
			self.config.default,
			s.domains.len(),
			s.cidrs.len(),
			s.countries.len(),
			age(state.checked),
			age(state.success),
			age(state.changed)
		);
		if let Some(db) = &self.geo {
			text.push('\n');
			text.push_str(&db.status());
		}
		text
	}
}
