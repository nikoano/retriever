use super::{Entry, Origin, Route, Snapshot};
use anyhow::{Result, ensure};

macro_rules! profiles {
	($($group:literal => [$($name:literal),+]),+ $(,)?) => {
		const PROFILES: &[(&str, &str, &str)] = &[
			$($(($group, $name, include_str!(concat!("profiles/", $name, ".txt"))),)+)+
		];
	}
}

profiles! {
	"ai" => ["openai", "anthropic", "gemini", "grok", "perplexity"],
	"social" => ["instagram", "facebook", "twitter", "reddit"],
	"messengers" => ["telegram", "discord", "whatsapp"],
	"streaming" => ["youtube", "spotify", "netflix", "twitch", "tiktok"],
	"development" => ["github", "docker", "jetbrains"],
	"russian-services" => ["russian-services"],
}

pub(super) fn add(snapshot: &mut Snapshot, profile: &str, route: Route) -> Result<()> {
	let mut found = false;
	for &(group, name, text) in PROFILES {
		if profile == name || profile == group {
			found = true;
			let origin = Origin::Profile(name);
			snapshot.parse(text, Entry { route, origin })?;
		}
	}
	ensure!(found, "unknown SmartDNS profile");
	Ok(())
}
