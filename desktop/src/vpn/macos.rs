use crate::controller::Options;
use anyhow::{Context, Result, ensure};
use noyalib::Value;
use retriever_core::{engine, profile, tun::SplitMode};

pub fn supported() -> bool {
	static AVAILABLE: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
		std::env::current_exe().ok().is_some_and(|path| {
			path.ancestors().nth(2).is_some_and(|contents|
				contents.join("Library/SystemExtensions/io.github.nikoano.retriever.tunnel.systemextension/Contents/MacOS/retriever-packet-tunnel").is_file())
		})
	});
	*AVAILABLE
}

pub fn validate(o: &Options) -> Result<()> {
	ensure!(
		o.vpn_mode == SplitMode::All && o.vpn_routes.trim().is_empty(),
		"Для macOS выберите полный туннель с одним выходом"
	);
	ensure!(
		!o.system_proxy && !o.system_dns,
		"Отключите системные прокси и DNS Desktop"
	);
	Ok(())
}

pub fn payload(doc: &Value, options: &Options) -> Result<String> {
	validate(options)?;
	let layout = engine::describe(doc)?;
	let mut listeners = layout.entries.iter().filter(|l| {
		matches!(l.kind, "mixed" | "socks5" | "http" | "https")
			&& (options.vpn_listener.trim().is_empty() || l.name == options.vpn_listener.trim())
	});
	let listener = listeners
		.next()
		.context("Выберите вход SOCKS5, HTTP(S) или mixed")?;
	ensure!(listeners.next().is_none(), "Выберите основной вход VPN");
	let [name] = listener.via.as_slice() else {
		anyhow::bail!("Для VPN на Mac нужен вход с одним выходом");
	};
	let index = layout
		.exits
		.iter()
		.position(|(id, _)| id == name)
		.context("Не найден выход VPN")?;
	let item = doc
		.get("upstreams")
		.and_then(Value::as_sequence)
		.and_then(|list| list.get(index))
		.context("Не найден выход VPN")?;
	let connection = profile::export(item).context(
		"Выход должен поддерживать экспорт по ссылке. Для SSH нужны встроенный ключ и serverHostKey",
	)?;
	let message = serde_json::json!({"link":connection.link, "dns":doc.get("dns")}).to_string();
	ensure!(message.len() <= 65536, "Слишком большой профиль VPN");
	Ok(message)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn only_the_selected_portable_upstream_crosses_the_boundary() -> Result<()> {
		let doc = engine::document(
			"
dns: {mode: doh}
upstreams:
 - {name: backup, type: http, address: '192.0.2.3:19000'}
 - {name: exit, type: socks5, address: '192.0.2.4:1080'}
 - {name: local, type: direct}
listeners:
 - {name: apps, type: mixed, listen: '127.0.0.1:7890', via: [exit]}
 - {name: other, type: http, listen: '127.0.0.1:7891', via: [exit, backup]}
 - {name: bypass, type: socks5, listen: '127.0.0.1:7892', via: [local]}
management: {agent: {url: 'https://hub.example.org', token: 'private-test-token'}}",
		)?;
		let mut o = Options::default();
		assert!(payload(&doc, &o).is_err());
		for invalid in ["other", "bypass", "missing"] {
			o.vpn_listener = invalid.into();
			assert!(payload(&doc, &o).is_err());
		}
		o.vpn_listener = "apps".into();
		let message = payload(&doc, &o)?;
		assert!(!message.contains("private-test-token"));
		let data: serde_json::Value = serde_json::from_str(&message)?;
		let c = profile::import(data["link"].as_str().unwrap())?;
		assert_eq!(c.label, "SOCKS5 · 192.0.2.4:1080");
		assert_eq!(data["dns"]["mode"], "doh");
		o.vpn_mode = SplitMode::Exclude;
		assert!(payload(&doc, &o).is_err());
		assert!(!supported() || cfg!(target_os = "macos"));
		Ok(())
	}
}
