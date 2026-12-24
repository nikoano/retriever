// Отдельный формат для Desktop. Публикуются только явно заданные адреса, без конфигурации служб.
use super::{HubConfig, identifier, valid_token};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use url::Url;

pub const PATH: &str = "/v1/services";
pub const MAX_SERVICES: usize = 128;
pub const MAX_BYTES: usize = 128 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
	Mirror,
	Proxy,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Service {
	pub name: String,
	#[serde(rename = "type")]
	pub kind: Kind,
	pub url: String,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
	pub services: Vec<Service>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Reader {
	pub name: String,
	pub token: String,
	pub services: Vec<String>,
}

fn address(raw: &str) -> Result<Url> {
	let invalid =
		|| anyhow::anyhow!("expected a service origin without paths, credentials or parameters");
	let url = Url::parse(raw).map_err(|_| invalid())?;
	let authority = raw
		.strip_suffix('/')
		.unwrap_or(raw)
		.split_once("://")
		.ok_or_else(invalid)?
		.1;
	ensure!(
		raw.len() <= 512
			&& !authority.is_empty()
			&& authority
				.bytes()
				.all(|c| c.is_ascii_alphanumeric() || b".-_:[]".contains(&c))
			&& !authority.ends_with(':')
			&& url.port() != Some(0)
			&& url
				.host_str()
				.is_some_and(|h| !matches!(h, "0.0.0.0" | "[::]" | "." | ".."))
			&& url.username().is_empty()
			&& url.password().is_none()
			&& matches!(url.path(), "" | "/")
			&& url.query().is_none()
			&& url.fragment().is_none()
			&& raw.starts_with(&format!("{}://", url.scheme())),
		invalid()
	);
	Ok(url)
}

pub fn endpoint(origin: &str, token: &str) -> Result<Url> {
	let url = address(origin)?;
	ensure!(url.scheme() == "https", "Hub requires an HTTPS origin");
	ensure!(valid_token(token), "invalid catalog token");
	Ok(url.join(PATH)?)
}

fn names(services: &[Service]) -> Result<HashSet<&str>> {
	ensure!(services.len() <= MAX_SERVICES, "too many Hub services");
	let mut names = HashSet::new();
	let mut unique = HashSet::new();
	for service in services {
		ensure!(
			identifier(&service.name, 64)
				&& !matches!(service.name.as_str(), "." | "..")
				&& unique.insert(service.name.to_ascii_lowercase()),
			"invalid or duplicate Hub service name"
		);
		let url = address(&service.url)?;
		ensure!(
			matches!(url.scheme(), "http" | "https")
				|| (service.kind == Kind::Proxy
					&& matches!(url.scheme(), "socks5" | "socks5h")
					&& url.port().is_some()),
			"invalid protocol for Hub service"
		);
		names.insert(service.name.as_str());
	}
	Ok(names)
}

impl Catalog {
	pub fn decode(body: &[u8]) -> Result<Self> {
		ensure!(body.len() <= MAX_BYTES, "Hub catalog is too large");
		let catalog: Self =
			serde_json::from_slice(body).map_err(|_| anyhow::anyhow!("invalid Hub catalog"))?;
		names(&catalog.services)?;
		Ok(catalog)
	}
}

impl HubConfig {
	pub(super) fn validate_readers<'a>(&'a self, tokens: &mut HashSet<&'a String>) -> Result<()> {
		let available = names(&self.services)?;
		let mut readers = HashSet::new();
		ensure!(
			self.readers.len() <= super::MAX_CLIENTS,
			"too many Hub readers"
		);
		for r in &self.readers {
			ensure!(
				identifier(&r.name, 32)
					&& !matches!(r.name.as_str(), "." | "..")
					&& readers.insert(r.name.to_ascii_lowercase()),
				"invalid or duplicate Hub reader name"
			);
			ensure!(
				valid_token(&r.token) && tokens.insert(&r.token),
				"Hub readers need unique bearer tokens, separate from agents"
			);
			let mut granted = HashSet::new();
			ensure!(
				r.services
					.iter()
					.all(|name| available.contains(name.as_str()) && granted.insert(name)),
				"unknown or duplicate service in Hub reader grants"
			);
		}
		Ok(())
	}
}
