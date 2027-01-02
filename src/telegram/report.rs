use super::*;
use crate::{config::Tls, net, proxy::CertificateCache, smart_dns::rules};
use axum::body::Body;
use hyper::{Request, header};
use std::{collections::BTreeMap, sync::atomic::Ordering::Relaxed};
use tokio_rustls::rustls::pki_types::{CertificateDer, pem::PemObject};
use tokio_rustls_acme::{
	CertCache,
	acme::{LETS_ENCRYPT_PRODUCTION_DIRECTORY, LETS_ENCRYPT_STAGING_DIRECTORY},
};
use url::Url;
use x509_parser::prelude::{ASN1Time, parse_x509_certificate};

pub(crate) fn domain(input: &str) -> Option<String> {
	if input.chars().any(|c| c.is_whitespace() || c.is_control()) || input.len() > 4096 {
		return None;
	}
	if !input.contains("://") {
		return rules::normalize(input);
	}
	let url = Url::parse(input).ok()?;
	if !matches!(url.scheme(), "http" | "https")
		|| !url.username().is_empty()
		|| url.password().is_some()
		|| url.port().is_some()
	{
		return None;
	}
	rules::normalize(url.host_str()?)
}

pub(super) fn binary_size(value: impl Into<u128>) -> String {
	let mut n = value.into() as f64;
	for suffix in ["Б", "КиБ", "МиБ", "ГиБ", "ТиБ", "ПиБ", "ЭиБ"] {
		if n < 1024. {
			return format!("{n:.1} {suffix}");
		}
		n /= 1024.;
	}
	format!("{n:.1} ЗиБ")
}

pub(crate) async fn expiration(tls: &Tls) -> Result<(String, i64)> {
	let pem = Zeroizing::new(match tls {
		Tls::Off => anyhow::bail!("no certificate"),
		Tls::Manual { cert, .. } => tokio::fs::read(cert).await?,
		Tls::Auto {
			domain,
			directory,
			staging,
		} => {
			let url = if *staging {
				LETS_ENCRYPT_STAGING_DIRECTORY
			} else {
				LETS_ENCRYPT_PRODUCTION_DIRECTORY
			};
			CertificateCache(directory.clone())
				.load_cert(&[domain.to_ascii_lowercase()], url)
				.await?
				.context("pending ACME certificate")?
		}
	});
	let leaf = CertificateDer::from_pem_slice(&pem)?;
	let (_, cert) =
		parse_x509_certificate(&leaf).map_err(|_| anyhow::anyhow!("invalid certificate"))?;
	let until = cert.validity().not_after;
	Ok((
		until.to_datetime().date().to_string(),
		until.timestamp() - ASN1Time::now().timestamp(),
	))
}

// При потере связи храним последнее изменение каждой причины, без очереди одинаковых сообщений.
#[derive(Default)]
pub(super) struct Alerts {
	current: Vec<String>,
	pending: BTreeMap<String, String>,
	agents: instances::Changes,
}

impl Alerts {
	fn observe(&mut self, current: &[String]) {
		for problem in current.iter().filter(|s| !self.current.contains(s)) {
			self.pending
				.insert(problem.clone(), format!("⚠️ {problem}"));
		}
		for problem in self.current.iter().filter(|s| !current.contains(s)) {
			self.pending.insert(
				problem.clone(),
				format!("✅ Снято предупреждение · {problem}"),
			);
		}
		if current != self.current {
			self.current = current.to_vec();
		}
	}

	fn notification(&self) -> Option<(usize, Page)> {
		// В заголовке могут появиться предупреждение о пробе и отсчёт до отката.
		let mut left = MESSAGE_CHARS - 256;
		let mut lines = Vec::new();
		for line in self.pending.values() {
			let len = line.chars().count() + usize::from(!lines.is_empty());
			if len > left {
				if lines.is_empty() {
					let part: String = line.chars().take(left).collect();
					return Some((part.len(), Page::new(part).home()));
				}
				break;
			}
			left -= len;
			lines.push(line.as_str());
		}
		let bytes = lines.iter().map(|line| line.len()).sum();
		(!lines.is_empty()).then(|| (bytes, Page::new(lines.join("\n")).home()))
	}

	fn delivered(&mut self, mut bytes: usize) {
		while bytes > 0
			&& let Some(mut item) = self.pending.first_entry()
		{
			if bytes < item.get().len() {
				item.get_mut().drain(..bytes);
				break;
			}
			bytes -= item.get().len();
			item.remove();
		}
	}
}

impl Bot {
	pub(super) fn menu(&self) -> Page {
		let age = self.started.elapsed().as_secs();
		let (_, active, _, rx, tx, _, _) = self.net.metrics.totals();
		let exits = self
			.net
			.upstream_stats()
			.enumerate()
			.map(|(i, (kind, _, _))| format!("{} ({})", self.net.upstream_name(i), kind))
			.collect::<Vec<_>>()
			.join(", ");
		let update = self
			.control
			.as_ref()
			.and_then(|c| c.current())
			.and_then(|v| v.net.metrics.available_update.lock().unwrap().clone())
			.map(|v| format!("\nДоступна новая версия Retriever {v}"))
			.unwrap_or_default();
		let menu=Page::new(format!(
			"Retriever {} · {} д. {} ч. {} мин.\nВыходы · {}\nПодключений · {active}\nПолучено {} · отправлено {}{update}",
			env!("CARGO_PKG_VERSION"),age/86400,age/3600%24,age/60%60,if exits.is_empty(){"нет"}else{&exits},binary_size(rx),binary_size(tx)
		)).row([("📊 Статистика","stats"),("🔍 Диагностика","diagnose")])
		.row([("🌐 SmartDNS","smartdns"),("📡 DNS","dns")])
		.row([("📥 Входы","listeners"),("🔀 Выходы","upstreams")])
		.row([("📦 Зеркало","mirror"),("QR-код","draft-qr")])
		.row([("🔐 Сертификаты","tls"),("⚙️ Настройки","config")]);
		if self.hub().is_some() {
			menu.row([("🖥 Экземпляры", "instances")])
		} else {
			menu
		}
	}

	pub(super) async fn stats(&self) -> Page {
		let (total, active, errors, rx, tx, hits, misses) = self.net.metrics.totals();
		let (requests, selected, failed) = self.net.metrics.dns_totals();
		let rss = crate::dashboard::rss().map_or_else(|| "нет данных".to_owned(), binary_size);
		let udp = self.net.metrics.udp_totals();
		Page::new(format!(
			"С момента запуска служб\nПодключений · {total}, активных {active}, ошибок {errors}\nПолучено {} · отправлено {}\nПамять RSS · {rss}\nКеш · попаданий {hits}, промахов {misses}\nDNS · запросов {requests}, через SNI {selected}, ошибок {failed}\nUDP · активных ассоциаций {}\nДатаграммы ↓ {} ({})  ↑ {} ({})",
			binary_size(rx),binary_size(tx),udp.active,udp.packets_in,binary_size(udp.rx),udp.packets_out,binary_size(udp.tx)
		)).row([("Входы","stats-in-0"),("Выходы","stats-out-0")]).row([("Обновить","stats")]).back("menu")
	}
	pub(super) fn mirror(&self) -> Page {
		let Some(origin) = &self.info.mirror else {
			return Page::new("Зеркало выключено").back("menu");
		};
		let Ok(_access) = self.control.as_ref().map(|c| c.cache_guard()).transpose() else {
			return Page::new("Кеш занят, попробуйте ещё раз после переключения служб.")
				.back("menu");
		};
		if let Some(c) = self.cache.as_ref().and_then(std::sync::Weak::upgrade) {
			let (files, bytes, pending) = c.stats();
			let (_, _, _, _, _, hits, misses) = self.net.metrics.totals();
			Page::new(format!("{origin}\nКеш · {}\nФайлов {files} · записывается {pending}\nПопаданий {hits} · промахов {misses}",binary_size(bytes)))
				.row([("Очистить кеш зеркала","purge")]).back("menu")
		} else {
			Page::new(format!("{origin}\nДисковый кеш выключен")).back("menu")
		}
	}

	pub(super) fn smart(&self) -> Page {
		if let Some(rules) = &self.rules {
			Page::new(rules.status())
				.row([("Источники", "sources")])
				.row([("Обновить списки", "refresh")])
				.row([("Проверить домен", "smart-diagnose")])
				.back("menu")
		} else {
			Page::new(if self.info.smart_domain.is_some() {
				"Только DNS, без SNI-прокси"
			} else {
				"SmartDNS выключен"
			})
			.back("menu")
		}
	}

	pub(super) fn sources(&self, page: usize) -> Page {
		let Some(rules) = &self.rules else {
			return self.smart();
		};
		let lines = rules.source_status();
		if lines.is_empty() {
			return Page::new(
				"Используются только настройки и встроенные профили. Обновляемых источников нет.",
			)
			.back("smartdns");
		}
		const SIZE: usize = 6;
		let pages = lines.len().div_ceil(SIZE);
		let page = page.min(pages - 1);
		let text = lines.chunks(SIZE).nth(page).unwrap().join("\n\n");
		let mut result = Page::new(format!("Источники · {}/{}\n\n{text}", page + 1, pages));
		let mut navigation = Vec::new();
		if page > 0 {
			navigation.push(("← Предыдущие".to_string(), format!("sources-{}", page - 1)));
		}
		if page + 1 < pages {
			navigation.push(("Далее →".to_string(), format!("sources-{}", page + 1)));
		}
		if !navigation.is_empty() {
			result.rows.push(navigation);
		}
		result.back("smartdns")
	}

	pub(super) fn dns(&self) -> Page {
		let (requests, selected, failed) = self.net.metrics.dns_totals();
		Page::new(format!("Запросов DNS · {requests}\nОтветов по правилам прокси · {selected}\nОшибок SERVFAIL · {failed}\n\n{}",self.net.dns_status()))
			.row([("Очистить кеш DNS","clear-dns")]).back("menu")
	}

	pub(super) fn ports(&self, inputs: bool, offset: usize, from_stats: bool) -> Page {
		let view = crate::metrics::snapshot(&self.net, None);
		let key = match (inputs, from_stats) {
			(true, true) => "stats-in",
			(false, true) => "stats-out",
			(true, false) => "listeners",
			(false, false) => "upstreams",
		};
		Self::port_table(
			&view,
			inputs,
			offset,
			Some(self.generation.unwrap_or_default()),
			|n| format!("{key}-{n}"),
		)
		.back(if from_stats { "stats" } else { "menu" })
	}

	pub(super) fn port_table(
		view: &crate::metrics::Snapshot,
		inputs: bool,
		offset: usize,
		reconnect: Option<u64>,
		key: impl Fn(usize) -> String,
	) -> Page {
		let (title, n) = if inputs {
			("Входы", view.listeners.len())
		} else {
			("Выходы", view.upstreams.len())
		};
		let step = if reconnect.is_some() { 4 } else { 3 };
		let start = if offset < n { offset } else { 0 };
		let end = n.min(start + step);
		let mut page = Page::new(format!("{title} · {n}"));
		for i in start..end {
			let traffic = if inputs {
				let entry = &view.listeners[i];
				page.text.push_str(&format!(
					"\n\n{} · {} · {}",
					entry.name, entry.kind, entry.listen
				));
				if !entry.via.is_empty() {
					let via = entry.via.join(" → ");
					page.text.push_str(&format!(
						"\n→ {}",
						via.chars().take(180).collect::<String>()
					));
					if via.len() > 180 {
						page.text.push('…');
					}
				}
				&entry.traffic
			} else {
				let exit = &view.upstreams[i];
				let status = match exit.status.as_str() {
					"ok" => "успех",
					"error" => "ошибка",
					"backoff" => "пауза",
					_ => "простой",
				};
				page.text
					.push_str(&format!("\n\n{} · {} · {}", exit.name, exit.kind, status));
				if let Some(ssh) = &exit.ssh {
					page.text.push_str(&format!(
						"\nСессий {}/{} · каналов {} · очередь {}\nУстанавливается {} · обрывов {} · сбоев {}\nRTT {} мкс · открытие канала {} мкс",
						ssh.connections,
						ssh.max_connections,
						ssh.channels,
						ssh.queued,
						ssh.handshakes,
						ssh.disconnects,
						ssh.failures,
						ssh.rtt_us,
						ssh.open_us
					));
					if let Some(revision) = reconnect {
						page.rows.push(vec![(
							format!("Переподключить SSH · {}", exit.name),
							format!("ssh-{revision:x}-{i:x}"),
						)]);
					}
				}
				&exit.traffic
			};
			page.text.push_str(&format!(
				"\nАктивных {} · всего {} · ошибок {}\n↓ {}  ↑ {}",
				traffic.active,
				traffic.total,
				traffic.errors,
				binary_size(traffic.rx),
				binary_size(traffic.tx)
			));
		}
		page.paged(start, n, step, key)
	}

	fn diagnostic(&self) -> Diagnostic<'_> {
		Diagnostic {
			net: &self.net,
			rules: self.rules.as_deref(),
			info: &self.info,
		}
	}
	#[cfg(test)]
	pub(super) fn explain(&self, host: &str, ips: &[IpAddr], status: &str) -> Page {
		self.diagnostic().explain(host, ips, status)
	}
	pub(super) async fn diagnose(&self, host: &str) -> Page {
		self.diagnostic().page(host).await
	}
}

pub(crate) struct Diagnostic<'a> {
	pub net: &'a Arc<Network>,
	pub rules: Option<&'a Rules>,
	pub info: &'a Info,
}

impl Diagnostic<'_> {
	async fn probe(&self, host: &str) -> Result<(Vec<IpAddr>, String)> {
		let start = Instant::now();
		let route = self.net.diagnostic_route();
		let rules = self
			.rules
			.filter(|_| self.info.smart_domain.as_deref() != Some(host));
		let forbidden = self
			.info
			.smart_address
			.into_iter()
			.chain(self.info.smart_ipv6.map(IpAddr::V6))
			.collect::<Vec<_>>();
		let (ips, target, index, stream) = timeout(
			Duration::from_secs(30),
			route.diagnose(host, rules, &forbidden),
		)
		.await??;
		let ms = start.elapsed().as_millis();
		let req = Request::head("/")
			.header(header::HOST, host)
			.header(header::CONNECTION, "close")
			.body(Body::empty())?;
		let http = match timeout(Duration::from_secs(10), net::exchange(stream, req)).await {
			Ok(Ok(reply)) => format!("HTTP {}", reply.status()),
			_ => "нет ответа HTTP".to_owned(),
		};
		Ok((
			ips,
			format!(
				"Выход {} · {target} · TLS за {ms} мс · {http}",
				route.upstream_name(index)
			),
		))
	}

	fn explain(&self, host: &str, ips: &[IpAddr], status: &str) -> Page {
		let mut text = format!("🔍 {host}\nС сервера Retriever\n{status}");
		let own = self.info.smart_domain.as_deref() == Some(host);
		if !own && let Some(rules) = self.rules {
			if ips.is_empty() {
				if rules.uses_ip() && rules.domain(host).is_none() {
					text.push_str("\nБез IP невозможно определить маршрут");
				} else {
					text.push_str(&format!("\nМаршрут · {}", rules.explain(host, None)));
				}
			} else {
				let decision = rules.route_for(host, ips);
				text.push_str(&format!("\nМаршрут · {decision}"));
				if decision == rules::Route::Proxy
					&& let Some(ip) = self.info.smart_address
				{
					text.push_str(&format!("\nАдрес прокси · {ip}"));
				}
				for ip in ips.iter().take(6) {
					text.push_str(&format!("\n\n{ip}\n{}", rules.explain(host, Some(*ip))));
				}
				if ips.len() > 6 {
					text.push_str("\nПоказаны первые 6 адресов. Решение учитывает все IP.");
				}
			}
		} else {
			if own {
				text.push_str("\nМаршрут · direct — имя сервера SmartDNS");
			} else if self.info.smart_domain.is_some() {
				text.push_str("\nБез подмены адресов");
			}
			for ip in ips.iter().take(8) {
				text.push_str(&format!("\n{ip}"));
			}
		}
		Page::new(text)
			.row([("Проверить повторно", "again")])
			.back("diagnose")
	}

	pub(crate) async fn page(&self, host: &str) -> Page {
		let (ips, status) = match self.probe(host).await {
			Ok(report) => report,
			Err(_) => match timeout(
				Duration::from_secs(22),
				self.net.diagnostic_route().diagnose_ips(host),
			)
			.await
			{
				Ok(Ok(ips)) => (ips, "DNS доступен, проверить TLS не удалось".to_owned()),
				_ => (
					Vec::new(),
					"Нет подтверждённого соединения DNS/TLS".to_owned(),
				),
			},
		};
		self.explain(host, &ips, &status)
	}
}
impl Bot {
	pub(super) async fn certificates(&self) -> (String, Vec<String>) {
		let mut lines = Vec::new();
		let mut alerts = Vec::new();
		for (name, tls) in &self.info.certs {
			let label = match tls {
				Tls::Off => continue,
				Tls::Auto {
					domain, staging, ..
				} => format!(
					"{name} · {domain} · ACME{}",
					if *staging { " staging" } else { "" }
				),
				Tls::Manual { .. } => format!("{name} · PEM"),
			};
			let caption = match timeout(Duration::from_secs(2), expiration(tls)).await {
				Ok(Ok((until, left))) => {
					if left <= 0 {
						alerts.push(format!("{label} · сертификат истёк"));
					} else if left <= 7 * 86400 {
						alerts.push(format!("{label} · срок истекает {until} UTC"));
					}
					format!(
						"{label}\nДо {until} UTC · {}",
						if left <= 0 {
							"истёк".to_owned()
						} else {
							format!("осталось {} д.", left / 86400)
						}
					)
				}
				_ => {
					alerts.push(format!("{label} · сертификат недоступен"));
					format!("{label}\nСертификат недоступен")
				}
			};
			lines.push(caption);
		}
		let text = if lines.is_empty() {
			"Нет настроенных сертификатов".to_owned()
		} else {
			format!("Сертификаты на диске\n\n{}", lines.join("\n\n"))
		};
		(text, alerts)
	}

	async fn alerts(&self) -> Vec<String> {
		let mut alerts = self.certificates().await.1;
		for (index, (kind, stats, pool)) in self.net.upstream_stats().enumerate() {
			if stats.last.load(Relaxed) == 2 {
				alerts.push(format!(
					"Последняя попытка через {kind} {} завершилась ошибкой",
					self.net.upstream_name(index)
				));
			}
			if pool.is_some_and(|p| !p.reverse_ready()) {
				alerts.push(format!(
					"Обратный порт SSH {} не готов",
					self.net.upstream_name(index)
				));
			}
		}
		if let Some(rules) = &self.rules {
			if rules.refresh_failed() {
				alerts.push("Ошибка обновления списков SmartDNS".to_owned());
			}
			if rules.geo_refresh_failed() {
				alerts.push("Ошибка обновления GeoIP".to_owned());
			}
		}
		alerts
	}

	pub(super) async fn notify_changes(&self, notified: &mut HashMap<i64, Alerts>) {
		let current = self.alerts().await;
		let (revision, agents) = self
			.hub()
			.map(|(revision, h)| (Some(revision), h.instances()))
			.unwrap_or_default();
		for &admin in &self.admins {
			let state = notified.entry(admin).or_default();
			state.agents.observe(revision, &agents);
			if let Some((batch, page)) = state.agents.notification()
				&& self.send(admin, page).await.is_ok()
			{
				state.agents.sent(&batch);
			}
			state.observe(&current);
			while let Some((bytes, page)) = state.notification() {
				if self.send(admin, page).await.is_err() {
					break;
				}
				state.delivered(bytes);
			}
		}
	}

	pub(super) async fn watch(self: &Arc<Self>) {
		let mut notified = HashMap::new();
		loop {
			sleep(Duration::from_secs(60)).await;
			if self.control.as_ref().is_none_or(|c| c.current().is_some()) {
				self.snapshot().notify_changes(&mut notified).await;
			}
		}
	}
}
