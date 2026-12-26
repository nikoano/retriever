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

pub(super) fn domain(input: &str) -> Option<String> {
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

fn binary_size(value: u64) -> String {
	let mut n = value as f64;
	for suffix in ["Б", "КиБ", "МиБ", "ГиБ"] {
		if n < 1024. {
			return format!("{n:.1} {suffix}");
		}
		n /= 1024.;
	}
	format!("{n:.1} ТиБ")
}

async fn expiration(tls: &Tls) -> Result<(String, i64)> {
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
	pending: BTreeMap<String, bool>,
}

impl Alerts {
	fn observe(&mut self, current: &[String]) {
		for problem in current.iter().filter(|s| !self.current.contains(s)) {
			self.pending.insert(problem.clone(), true);
		}
		for problem in self.current.iter().filter(|s| !current.contains(s)) {
			self.pending.insert(problem.clone(), false);
		}
		if current != self.current {
			self.current = current.to_vec();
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
			.map(|(kind, _, _)| kind)
			.collect::<Vec<_>>()
			.join(", ");
		Page::new(format!(
			"Retriever {} · {} д. {} ч. {} мин.\nВыходы · {}\nПодключений · {active}\nПолучено {} · отправлено {}",
			env!("CARGO_PKG_VERSION"),age/86400,age/3600%24,age/60%60,if exits.is_empty(){"нет"}else{&exits},binary_size(rx),binary_size(tx)
		)).row([("📊 Статистика","stats"),("🔍 Диагностика","diagnose")])
		.row([("🌐 SmartDNS","smartdns"),("📡 DNS","dns")])
		.row([("📦 Зеркало","mirror"),("🔀 Выходы","upstreams")])
		.row([("🔐 Сертификаты","tls"),("⚙️ Настройки","config")])
	}

	pub(super) async fn stats(&self) -> Page {
		let (total, active, errors, rx, tx, hits, misses) = self.net.metrics.totals();
		let (requests, selected, failed) = self.net.metrics.dns_totals();
		let rss = tokio::fs::read_to_string("/proc/self/status")
			.await
			.ok()
			.and_then(|s| {
				s.lines()
					.find(|line| line.starts_with("VmRSS:"))?
					.split_whitespace()
					.nth(1)?
					.parse::<u64>()
					.ok()
			})
			.map_or_else(|| "нет данных".to_owned(), |kib| binary_size(kib * 1024));
		Page::new(format!("С момента запуска служб\nПодключений · {total}, активных {active}, ошибок {errors}\nПолучено {} · отправлено {}\nПамять RSS · {rss}\nКеш · попаданий {hits}, промахов {misses}\nDNS · запросов {requests}, через SNI {selected}, ошибок {failed}",binary_size(rx),binary_size(tx))).row([("Обновить","stats")]).home()
	}
	pub(super) fn mirror(&self) -> Page {
		let Some(origin) = &self.info.mirror else {
			return Page::new("Зеркало выключено").home();
		};
		let Ok(_access) = self.control.as_ref().map(|c| c.cache_guard()).transpose() else {
			return Page::new("Кеш занят, попробуйте ещё раз после переключения служб.").home();
		};
		if let Some(c) = self.cache.as_ref().and_then(std::sync::Weak::upgrade) {
			let (files, bytes, pending) = c.stats();
			let (_, _, _, _, _, hits, misses) = self.net.metrics.totals();
			Page::new(format!("{origin}\nКеш · {}\nФайлов {files} · записывается {pending}\nПопаданий {hits} · промахов {misses}",binary_size(bytes)))
				.row([("Очистить кеш зеркала","purge")]).home()
		} else {
			Page::new(format!("{origin}\nДисковый кеш выключен")).home()
		}
	}

	pub(super) fn smart(&self) -> Page {
		if let Some(rules) = &self.rules {
			Page::new(rules.status())
				.row([("Источники", "sources")])
				.row([("Обновить списки", "refresh")])
				.row([("Проверить домен", "diagnose")])
				.home()
		} else {
			Page::new(if self.info.smart_domain.is_some() {
				"Только DNS, без SNI-прокси"
			} else {
				"SmartDNS выключен"
			})
			.home()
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
			.row([("SmartDNS", "smartdns")])
			.home();
		}
		const SIZE: usize = 6;
		let pages = lines.len().div_ceil(SIZE);
		let page = page.min(pages - 1);
		let text = lines.chunks(SIZE).nth(page).unwrap().join("\n\n");
		let mut result = Page::new(format!("Источники · {}/{}\n\n{text}", page + 1, pages));
		let mut navigation = Vec::new();
		if page > 0 {
			navigation.push(("← Назад".to_string(), format!("sources-{}", page - 1)));
		}
		if page + 1 < pages {
			navigation.push(("Далее →".to_string(), format!("sources-{}", page + 1)));
		}
		if !navigation.is_empty() {
			result.rows.push(navigation);
		}
		result.row([("SmartDNS", "smartdns")]).home()
	}

	pub(super) fn dns(&self) -> Page {
		let (requests, selected, failed) = self.net.metrics.dns_totals();
		Page::new(format!("Запросов DNS · {requests}\nОтветов по правилам прокси · {selected}\nОшибок SERVFAIL · {failed}\n\n{}",self.net.dns_status()))
			.row([("Очистить кеш DNS","clear-dns")]).home()
	}

	pub(super) fn exits(&self) -> Page {
		let mut page = Page::new("Исходящие подключения".to_owned());
		for (i, (kind, stats, ssh)) in self.net.upstream_stats().enumerate() {
			let num = i + 1;
			let last = match stats.last.load(Relaxed) {
				1 => "успех",
				2 => "ошибка",
				_ => "нет данных",
			};
			page.text.push_str(&format!(
				"\n\n№{num} {kind} · последняя попытка: {last}\nУспешных {} · ошибок {}",
				stats.success.load(Relaxed),
				stats.errors.load(Relaxed)
			));
			if let Some(pool) = ssh {
				let s = pool.stats();
				page.text.push_str(&format!(
					"\nСессий {} · каналов {} · очередь {}\nОбрывов {} · RTT {} мкс",
					s.connections.load(Relaxed),
					s.channels.load(Relaxed),
					s.queued.load(Relaxed),
					s.disconnects.load(Relaxed),
					s.rtt_us.load(Relaxed)
				));
				page.rows.push(vec![(
					format!("Переподключить SSH №{num}"),
					format!("ssh-{i}"),
				)]);
			}
		}
		page.row([("Обновить", "upstreams")]).home()
	}

	async fn probe(&self, host: &str) -> Result<(Vec<IpAddr>, String)> {
		let start = Instant::now();
		let rules = self
			.rules
			.as_deref()
			.filter(|_| self.info.smart_domain.as_deref() != Some(host));
		let forbidden = self
			.info
			.smart_address
			.into_iter()
			.chain(self.info.smart_ipv6.map(IpAddr::V6))
			.collect::<Vec<_>>();
		let (ips, target, index, stream) = timeout(
			Duration::from_secs(30),
			self.net.diagnose(host, rules, &forbidden),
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
			format!("Выход №{} · {target} · TLS за {ms} мс · {http}", index + 1),
		))
	}

	pub(super) fn explain(&self, host: &str, ips: &[IpAddr], status: &str) -> Page {
		let mut text = format!("🔍 {host}\nС сервера Retriever\n{status}");
		let own = self.info.smart_domain.as_deref() == Some(host);
		if !own && let Some(rules) = &self.rules {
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
			.home()
	}

	pub(super) async fn diagnose(&self, host: &str) -> Page {
		let (ips, status) = match self.probe(host).await {
			Ok(report) => report,
			Err(_) => match timeout(Duration::from_secs(22), self.net.diagnose_ips(host)).await {
				Ok(Ok(ips)) => (ips, "DNS доступен, проверить TLS не удалось".to_owned()),
				_ => (
					Vec::new(),
					"Нет подтверждённого соединения DNS/TLS".to_owned(),
				),
			},
		};
		self.explain(host, &ips, &status)
	}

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
					"Последняя попытка через {kind} №{} завершилась ошибкой",
					index + 1
				));
			}
			if pool.is_some_and(|p| !p.reverse_ready()) {
				alerts.push(format!("Обратный порт SSH №{} не готов", index + 1));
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
		for &admin in &self.admins {
			let state = notified.entry(admin).or_default();
			state.observe(&current);
			if state.pending.is_empty() {
				continue;
			}
			let changes: Vec<_> = state
				.pending
				.iter()
				.map(|(problem, active)| {
					if *active {
						format!("⚠️ {problem}")
					} else {
						format!("✅ Снято предупреждение · {problem}")
					}
				})
				.collect();
			if self
				.send(admin, Page::new(changes.join("\n")).home())
				.await
				.is_ok()
			{
				state.pending.clear();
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
