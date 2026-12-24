use crate::{
	DEFAULT_URL,
	net::{Network, doctor::Probe},
	smart_dns::rules::{self, Route, Rules},
};
use anyhow::{Context, Result, ensure};
use std::{net::IpAddr, sync::Arc, time::Duration};
use tokio::time::timeout;
use url::Url;

const LIMIT: usize = 1500;

fn host(domain: &str) -> Option<String> {
	let name = rules::normalize(domain)?;
	match name.rsplit('.').next()? {
		"localhost" | "localdomain" | "local" | "internal" | "lan" | "home" | "corp" | "arpa"
		| "onion" | "invalid" | "test" | "example" | "alt" => None,
		_ => Some(name),
	}
}

pub(crate) fn valid_domain(domain: &str) -> bool {
	host(domain).is_some()
}

fn lines(mut heading: String, rows: impl Iterator<Item = String>) -> String {
	for row in rows {
		if heading.len() + 1 + row.len() + "\n…".len() > LIMIT {
			heading.push_str("\n…");
			break;
		}
		heading.push('\n');
		heading.push_str(&row);
	}
	heading
}

fn summary(net: &Network, probes: &[Probe]) -> String {
	let (labels, routes) = net.describe_checks(probes);
	let good = probes.iter().filter(|p| p.passed()).count();
	let checks = labels
		.into_iter()
		.zip(probes)
		.map(|(label, probe)| match &probe.response {
			Ok(code) => format!("{label} · HTTP {}", code.as_u16()),
			Err(_) => format!("{label} · нет ответа"),
		});
	let listeners = routes.into_iter().map(|(listener, via)| {
		format!(
			"{listener} → {}",
			via.as_deref().unwrap_or("нет доступного выхода")
		)
	});
	lines(
		format!("Doctor · успешно {good} из {}", probes.len()),
		checks.chain(listeners),
	)
}

pub(super) async fn doctor(net: &Arc<Network>) -> Result<String> {
	let url = Url::parse(DEFAULT_URL)?;
	let probes = timeout(Duration::from_secs(35), net.probes(&url))
		.await
		.context("Истекло время проверки Doctor")?
		.map_err(|_| anyhow::anyhow!("Не удалось выполнить Doctor"))?;
	ensure!(!probes.is_empty(), "Нет выходов для проверки");
	Ok(summary(net, &probes))
}

fn decision(net: &Network, rules: Option<&Rules>, domain: &str, ips: &[IpAddr]) -> String {
	let mut text = format!("{domain} · DNS доступен");
	if let Some(rules) = rules {
		let choice = rules.route_for(domain, ips);
		let reason = if rules.domain(domain).is_some() {
			"правило домена"
		} else if rules.uses_ip() {
			"по адресам и маршруту по умолчанию"
		} else {
			"маршрут по умолчанию"
		};
		text.push_str(&format!("\nSmartDNS · {choice} · {reason}"));
		if choice == Route::Direct {
			return text;
		}
	}
	text.push_str("\nВыходы по конфигурации");
	lines(
		text,
		net.upstream_stats()
			.enumerate()
			.map(|(i, (kind, _, _))| format!("{} · {kind}", net.upstream_name(i))),
	)
}

pub(super) async fn route(
	net: &Arc<Network>,
	rules: Option<&Rules>,
	domain: &str,
	own_domain: Option<&str>,
) -> Result<String> {
	let domain = host(domain).context("Укажите публичное доменное имя")?;
	if own_domain.and_then(rules::normalize).as_deref() == Some(&domain) {
		return Ok(format!("{domain} · direct · имя сервера SmartDNS"));
	}
	// Используем только DNS и правила. Соединения с указанным администратором узлом не открываем.
	let route = net.diagnostic_route();
	let ips = timeout(Duration::from_secs(22), route.diagnose_ips(&domain))
		.await
		.context("Истекло время проверки DNS")?
		.map_err(|_| anyhow::anyhow!("Не удалось подтвердить публичный адрес"))?;
	Ok(decision(&route, rules, &domain, &ips))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::config::{Login, Proxy, Upstream};
	use tokio::{
		io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
		net::TcpListener,
	};

	#[test]
	fn only_hostnames_without_urls_or_private_suffixes() {
		assert_eq!(host("ExAmple.Org.").as_deref(), Some("example.org"));
		assert_eq!(host("пример.рф").as_deref(), Some("xn--e1afmkfd.xn--p1ai"));
		for name in [
			"",
			"one",
			"127.0.0.1",
			"127.1",
			"0x7f.1",
			"::1",
			"[::1]",
			"1.1.1.1",
			"server.LocaL.",
			"db.internal",
			"x.localhost",
			"a.home.arpa",
			"name.onion",
			"x.test",
			"https://example.org",
			"example.org/path",
			"example.org:443",
			"user@example.org",
			"example.org?x",
			"s%2eexample.org",
			"bad\nname.org",
			"example.org#fragment",
		] {
			assert!(!valid_domain(name), "{name:?}");
		}
	}

	#[tokio::test]
	async fn doctor_only_requests_the_fixed_target_and_drops_errors() -> Result<()> {
		let proxy = TcpListener::bind("127.0.0.1:0").await?;
		let address = proxy.local_addr()?.to_string();
		let network = Network::new(
			vec![Upstream::Http(Proxy {
				address: address.clone(),
				auth: Some(Login {
					username: "fixture".into(),
					password: "secret".into(),
				}),
				https_relay: None,
				turn_relay: None,
				ca_file: None,
			})],
			false,
			false,
			false,
			&Default::default(),
		)?;
		let deny = async {
			let (socket, _) = proxy.accept().await?;
			let mut socket = BufReader::new(socket);
			let mut first = String::new();
			socket.read_line(&mut first).await?;
			assert_eq!(first, "CONNECT registry-1.docker.io:443 HTTP/1.1\r\n");
			socket
				.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 6\r\n\r\nsecret")
				.await?;
			Ok::<_, anyhow::Error>(())
		};
		let (result, ()) = timeout(Duration::from_secs(4), async {
			tokio::try_join!(doctor(&network), deny)
		})
		.await??;
		assert!(result.contains("0 из 1"));
		assert!(!result.contains("secret") && !result.contains(&address));
		Ok(())
	}

	#[test]
	fn many_probes_are_limited_and_401_is_reachable() -> Result<()> {
		let network = Network::new(
			(0..100).map(|_| Upstream::Direct).collect(),
			false,
			false,
			false,
			&Default::default(),
		)?;
		let probes = network
			.upstream_stats()
			.enumerate()
			.map(|(i, (kind, _, _))| Probe {
				kind,
				response: if i == 0 {
					Ok(hyper::StatusCode::UNAUTHORIZED)
				} else {
					Err(anyhow::anyhow!("secret"))
				},
			})
			.collect::<Vec<_>>();
		let reply = summary(&network, &probes);
		assert!(reply.len() <= LIMIT && reply.ends_with('…'));
		assert!(reply.contains("1 из 100") && reply.contains("HTTP 401"));
		assert!(!reply.contains("secret"));
		Ok(())
	}

	#[tokio::test]
	async fn route_observes_domain_and_address_precedence_without_disclosure() -> Result<()> {
		let network = Network::new(vec![], false, false, true, &Default::default())?;
		let config = noyalib::from_str(
			"proxy: {cidrs: ['1.1.1.0/24']}\ndirect: {domains: ['example.org']}",
		)?;
		let rules = Rules::load(config, network.clone()).await?;
		let ips = ["8.8.8.8".parse()?, "1.1.1.1".parse()?];
		let proxied = decision(&network, Some(&rules), "example.com", &ips);
		assert!(proxied.contains("proxy"));
		assert!(!proxied.contains("1.1.1.") && !proxied.contains("8.8.8.8"));
		assert!(decision(&network, Some(&rules), "example.org", &ips).contains("direct"));
		assert!(
			route(&network, None, "Dns.Example.Org.", Some("dns.example.org"))
				.await?
				.contains("direct")
		);
		assert!(route(&network, None, "example.com", None).await.is_err());
		assert!(doctor(&network).await.is_err());
		Ok(())
	}
}
