use super::*;
use crate::{config::Tls, packages::Sources};
use ipnet::IpNet;
use serde::{Deserialize, Deserializer, de::Error};
use std::{
	collections::{BTreeMap, HashSet},
	net::SocketAddr,
	path::PathBuf,
};
use tokio_rustls::TlsConnector;

use crate::config::fields::{FORMATS, WRITABLE};

#[derive(Deserialize, Hash)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Repository {
	url: String,
	pub(crate) host: Option<String>,
	pub(crate) port: Option<u16>,
	#[serde(default)]
	auth: Auth,
	#[serde(default)]
	push: bool,
	token_url: Option<String>,
	upload_url: Option<String>,
	#[serde(default)]
	allowed_ips: Vec<IpNet>,
	pub(crate) ca: Option<PathBuf>,
	#[serde(skip)]
	connector: crate::config::Prepared<TlsConnector>,
}

#[derive(Deserialize, Hash)]
#[serde(tag = "mode", rename_all = "lowercase", deny_unknown_fields)]
enum Auth {
	Anonymous {},
	Service {
		username: Option<String>,
		password: Option<String>,
		token: Option<String>,
	},
	Passthrough {},
}

impl Default for Auth {
	fn default() -> Self {
		Self::Anonymous {}
	}
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Entry {
	Legacy(String),
	Dedicated(Box<Repository>),
}

impl<'de> Deserialize<'de> for Sources {
	fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
		let groups = BTreeMap::<String, BTreeMap<String, Entry>>::deserialize(deserializer)?;
		let mut sources = Self::default();
		for (format, entries) in groups {
			if !FORMATS.split_whitespace().any(|name| name == format) {
				return Err(D::Error::custom("unknown mirror source format"));
			}
			for (name, entry) in entries {
				if !packages::valid_name(&name) {
					return Err(D::Error::custom("invalid mirror source name"));
				}
				match entry {
					Entry::Legacy(url) => {
						let map = match format.as_str() {
							"helm" => &mut sources.helm,
							"fixed" => &mut sources.fixed,
							_ => {
								return Err(D::Error::custom(
									"repository needs url and either host or port",
								));
							}
						};
						map.insert(name, url);
					}
					Entry::Dedicated(def) => {
						sources.repositories.insert((format.clone(), name), *def);
					}
				}
			}
		}
		Ok(sources)
	}
}

pub(super) enum Access {
	Anonymous,
	Service(header::HeaderValue),
	Passthrough,
}
pub(super) struct Endpoint {
	pub format: String,
	pub public: Url,
	pub base: Url,
	pub token_url: Option<Url>,
	pub upload_url: Option<Url>,
	pub access: Access,
	pub push: bool,
	pub allowed_ips: Vec<IpNet>,
	pub tls: TlsConnector,
	pub port: Option<u16>,
}

fn https(raw: &str) -> Result<Url> {
	let url = Url::parse(raw)?;
	ensure!(
		url.scheme() == "https"
			&& url.host().is_some()
			&& url.username().is_empty()
			&& url.password().is_none()
			&& url.port() != Some(0)
			&& url.query().is_none()
			&& url.fragment().is_none()
			&& url.as_str().trim_end_matches('/') == raw.trim_end_matches('/')
			&& safe_path(url.path()),
		"expected canonical HTTPS source URL without credentials or query"
	);
	Ok(url)
}

pub(super) fn safe_path(path: &str) -> bool {
	path.starts_with('/') && packages::safe_path(path)
}

impl Repository {
	fn endpoint(&self, format: &str, mirror: &Mirror) -> Result<Endpoint> {
		let mut public = Url::parse(&mirror.public_url)?;
		ensure!(
			public.scheme() == "https" && !matches!(mirror.tls, Tls::Off),
			"dedicated repositories require mirror TLS and HTTPS publicUrl"
		);
		match (&self.host, self.port) {
			(Some(host), None) => {
				ensure!(
					matches!(mirror.tls, Tls::Manual { .. }),
					"mirror source hosts require a manual certificate covering all names"
				);
				ensure!(
					host.contains('.')
						&& !host.ends_with('.')
						&& host.len() <= 253
						&& host.split('.').all(|label| !label.is_empty()
							&& label.len() <= 63
							&& !label.starts_with('-')
							&& !label.ends_with('-')
							&& label.bytes().all(|c| c.is_ascii_lowercase()
								|| c.is_ascii_digit()
								|| c == b'-')),
					"host must be a DNS name in lowercase"
				);
				public.set_host(Some(host))?;
				ensure!(
					matches!(public.host(),Some(url::Host::Domain(d)) if d==host),
					"invalid source hostname"
				);
			}
			(None, Some(port)) if port > 0 => public
				.set_port(Some(port))
				.map_err(|_| anyhow::anyhow!("invalid port"))?,
			_ => bail!("set exactly one of host or port"),
		}
		let mut base = https(&self.url)?;
		if !base.path().ends_with('/') {
			base = Url::parse(&format!("{base}/"))?;
		}
		ensure!(
			format != "oci" || base.path() == "/",
			"OCI needs a registry origin without /v2"
		);
		ensure!(
			self.token_url.is_none() || format == "oci",
			"tokenUrl is only for OCI"
		);
		ensure!(
			self.upload_url.is_none() || format == "pypi" && self.push,
			"uploadUrl is only for PyPI publishing"
		);
		let token_url = self.token_url.as_deref().map(https).transpose()?;
		let upload_url = self.upload_url.as_deref().map(https).transpose()?;
		ensure!(
			!self.push
				|| matches!(self.auth, Auth::Passthrough { .. }) && WRITABLE.contains(&format),
			"push needs passthrough and a writable format"
		);
		ensure!(
			self.allowed_ips.iter().all(|v| v.prefix_len() > 0),
			"unrestricted address ranges are not allowed"
		);
		let access = match &self.auth {
			Auth::Anonymous {} => Access::Anonymous,
			Auth::Passthrough {} => Access::Passthrough,
			Auth::Service {
				username,
				password,
				token,
			} => {
				ensure!(
					mirror.auth.enabled,
					"service sources require mirror authentication"
				);
				let mut value = match (username, password, token) {
					(Some(user), Some(pass), None)
						if !user.is_empty() && !user.contains(':') && !pass.is_empty() =>
					{
						net::basic(&crate::config::Login {
							username: user.clone(),
							password: pass.clone(),
						})
					}
					(None, None, Some(token)) if !token.trim().is_empty() => {
						if matches!(format, "cargo" | "gems") {
							token.clone()
						} else {
							format!("Bearer {token}")
						}
					}
					_ => bail!("service credentials require username + password or token"),
				}
				.parse::<header::HeaderValue>()?;
				value.set_sensitive(true);
				Access::Service(value)
			}
		};
		if self.connector.get().is_none() {
			let _ = self.connector.set(net::client_tls(self.ca.as_deref())?);
		}
		Ok(Endpoint {
			format: format.to_owned(),
			public,
			base,
			token_url,
			upload_url,
			access,
			push: self.push,
			allowed_ips: self.allowed_ips.clone(),
			tls: self.connector.get().unwrap().clone(),
			port: self.port,
		})
	}
}

impl Mirror {
	pub(crate) fn addresses(&self) -> String {
		std::iter::once(self.listen.to_string())
			.chain(self.additional_ports().map(|addr| addr.to_string()))
			.chain(self.hostnames().map(str::to_owned))
			.collect::<Vec<_>>()
			.join(", ")
	}

	pub(crate) fn writable(&self) -> usize {
		self.sources
			.repositories
			.values()
			.filter(|repo| repo.push)
			.count()
	}
	pub(crate) fn additional_ports(&self) -> impl Iterator<Item = SocketAddr> + '_ {
		self.sources
			.repositories
			.values()
			.filter_map(|r| r.port.map(|port| SocketAddr::new(self.listen.ip(), port)))
	}
	pub(crate) fn hostnames(&self) -> impl Iterator<Item = &str> {
		self.sources
			.repositories
			.values()
			.filter_map(|r| r.host.as_deref())
	}

	pub(crate) fn validate_repositories(&self) -> Result<()> {
		let _ = self.endpoints()?;
		Ok(())
	}
	pub(super) fn endpoints(&self) -> Result<Vec<Endpoint>> {
		let mut addresses = HashSet::from([self.public_url.clone()]);
		let mut result = Vec::new();
		for ((format, name), def) in &self.sources.repositories {
			let endpoint = def
				.endpoint(format, self)
				.with_context(|| format!("mirror.sources.{format}.{name}"))?;
			ensure!(
				addresses.insert(endpoint.public.origin().ascii_serialization()),
				"duplicate mirror hostname or port"
			);
			result.push(endpoint);
		}
		for ep in &result {
			for target in std::iter::once(&ep.base)
				.chain(ep.token_url.iter())
				.chain(ep.upload_url.iter())
			{
				ensure!(
					!addresses.contains(&target.origin().ascii_serialization()),
					"repository points back to the mirror"
				);
			}
		}
		Ok(result)
	}
}
