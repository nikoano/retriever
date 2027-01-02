use super::{Route, normalize};
use crate::{language::t, tr};
use anyhow::{Context, Result, ensure};
use ipnet::IpNet;
use std::{
	collections::{BTreeSet, HashMap},
	fmt,
	hash::Hash,
	net::IpAddr,
};

const LIMIT: usize = 100_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Origin {
	Explicit,
	File(usize),
	Source(usize),
	Profile(&'static str),
}

impl fmt::Display for Origin {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::Explicit => f.write_str(t("конфигурация", "configuration", "配置")),
			Self::File(i) => f.write_str(&tr!("файл №{i}", "file #{i}", "文件 #{i}")),
			Self::Source(i) => f.write_str(&tr!(
				"HTTPS-источник №{i}",
				"HTTPS source #{i}",
				"HTTPS 来源 #{i}"
			)),
			Self::Profile(name) => {
				f.write_str(&tr!("профиль {name}", "profile {name}", "配置 {name}"))
			}
		}
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Entry {
	pub(super) route: Route,
	pub(super) origin: Origin,
}

impl Entry {
	fn priority(self) -> (u8, bool) {
		let level = match self.origin {
			Origin::Explicit => 2,
			Origin::File(_) => 1,
			Origin::Source(_) | Origin::Profile(_) => 0,
		};
		(level, self.route == Route::Direct)
	}

	fn insert<K: Eq + Hash>(self, map: &mut HashMap<K, Entry>, key: K) {
		map.entry(key)
			.and_modify(|previous| {
				if self.priority() > previous.priority() {
					*previous = self;
				}
			})
			.or_insert(self);
	}
}

#[derive(Default, Debug, PartialEq, Eq)]
pub(super) struct Snapshot {
	pub(super) domains: HashMap<String, Entry>,
	pub(super) cidrs: HashMap<IpNet, Entry>,
	prefixes: BTreeSet<u8>,
	pub(super) countries: HashMap<String, Entry>,
}

impl Snapshot {
	pub(super) fn check(&self, default: Route) -> Result<()> {
		ensure!(
			!(self.domains.is_empty() && self.cidrs.is_empty() && self.countries.is_empty()),
			"empty smartDns.rules"
		);
		if default == Route::Proxy {
			ensure!(
				self.domains
					.values()
					.chain(self.cidrs.values())
					.chain(self.countries.values())
					.any(|entry| entry.route == Route::Direct),
				"smartDns.rules.default: proxy requires effective direct rules"
			);
		}
		Ok(())
	}

	pub(super) fn add_domain(&mut self, rule: &str, entry: Entry) -> Result<()> {
		let mut name = normalize(rule.strip_prefix("*.").unwrap_or(rule))
			.context("expected a domain or *.domain")?;
		// Внутренний префикс точки оставляет корневой домен вне правила *.example.org.
		if rule.starts_with("*.") {
			name.insert(0, '.');
		}
		entry.insert(&mut self.domains, name);
		ensure!(self.domains.len() <= LIMIT, "too many SmartDNS domains");
		Ok(())
	}

	pub(super) fn add_network(&mut self, text: &str, entry: Entry) -> Result<()> {
		let network = match text.parse::<IpAddr>() {
			Ok(ip) => IpNet::from(ip.to_canonical()),
			Err(_) => {
				let ipnet = text.parse::<IpNet>().context("expected IP or CIDR")?;
				if let IpNet::V6(v6) = ipnet
					&& let Some(v4) = v6.addr().to_ipv4_mapped()
				{
					let prefix = v6
						.prefix_len()
						.checked_sub(96)
						.context("invalid mapped IPv4 prefix")?;
					IpNet::new(v4.into(), prefix)?
				} else {
					ipnet
				}
			}
		};
		self.prefixes.insert(network.prefix_len());
		entry.insert(&mut self.cidrs, network.trunc());
		ensure!(self.cidrs.len() <= LIMIT, "too many SmartDNS networks");
		Ok(())
	}

	pub(super) fn parse(&mut self, text: &str, entry: Entry) -> Result<()> {
		let mut valid = false;
		for (i, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
			let line = line.split('#').next().unwrap().trim();
			if line.is_empty() {
				continue;
			}
			if line.contains('/') || line.parse::<IpAddr>().is_ok() {
				self.add_network(line, entry)
			} else {
				self.add_domain(line, entry)
			}
			.with_context(|| format!("invalid SmartDNS rule on line {}", i + 1))?;
			valid = true;
		}
		ensure!(valid, "empty SmartDNS rule list");
		Ok(())
	}

	pub(super) fn domain(&self, host: &str) -> Option<(&str, Entry)> {
		// Для a.b.org порядок поиска: a.b.org, *.b.org, b.org и далее по границам меток.
		let host = normalize(host)?;
		std::iter::once(0)
			.chain(host.match_indices('.').flat_map(|(i, _)| [i, i + 1]))
			.find_map(|at| self.domains.get_key_value(&host[at..]))
			.map(|(key, entry)| (key.as_str(), *entry))
	}

	pub(super) fn cidr(&self, ip: IpAddr) -> Option<(IpNet, Entry)> {
		let ip = ip.to_canonical();
		// Число проверок зависит только от набора длин префикса, а не от количества сетей.
		self.prefixes.iter().rev().find_map(|&prefix| {
			let key = IpNet::new(ip, prefix).ok()?.trunc();
			self.cidrs.get(&key).map(|entry| (key, *entry))
		})
	}
}
