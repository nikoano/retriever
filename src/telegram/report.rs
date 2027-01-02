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
	for suffix in [
		t("Б", "B", "B"),
		t("КиБ", "KiB", "KiB"),
		t("МиБ", "MiB", "MiB"),
		t("ГиБ", "GiB", "GiB"),
		t("ТиБ", "TiB", "TiB"),
		t("ПиБ", "PiB", "PiB"),
		t("ЭиБ", "EiB", "EiB"),
	] {
		if n < 1024. {
			return format!("{n:.1} {suffix}");
		}
		n /= 1024.;
	}
	tr!("{n:.1} ЗиБ", "{n:.1} ZiB", "{n:.1} ZiB")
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

// Для всех администраторов проверка сертификатов выполняется один раз.
// Смена языка не должна создавать новую ошибку или отменять прежнюю.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Problem {
	Expired(String),
	Expiring(String, String),
	Missing(String),
	Upstream(&'static str, String),
	Reverse(String),
	SmartDns,
	GeoIp,
}
impl Problem {
	pub(super) fn text(&self) -> String {
		match self {
			Self::Expired(label) => tr!(
				"{label} · сертификат истёк",
				"{label} · certificate expired",
				"{label} · 证书已过期"
			),
			Self::Expiring(label, until) => tr!(
				"{label} · срок истекает {until} UTC",
				"{label} · expires {until} UTC",
				"{label} · 将于 {until} UTC 到期"
			),
			Self::Missing(label) => tr!(
				"{label} · сертификат недоступен",
				"{label} · certificate unavailable",
				"{label} · 证书不可用"
			),
			Self::Upstream(kind, name) => tr!(
				"Последняя попытка через {kind} {name} завершилась ошибкой",
				"Last attempt via {kind} {name} failed",
				"上次通过 {kind} {name} 的尝试失败"
			),
			Self::Reverse(name) => tr!(
				"Обратный порт SSH {name} не готов",
				"Reverse SSH port {name} is not ready",
				"反向 SSH 端口 {name} 尚未就绪"
			),
			Self::SmartDns => t(
				"Ошибка обновления списков SmartDNS",
				"SmartDNS list refresh failed",
				"SmartDNS 列表刷新失败",
			)
			.to_owned(),
			Self::GeoIp => t(
				"Ошибка обновления GeoIP",
				"GeoIP refresh failed",
				"GeoIP 刷新失败",
			)
			.to_owned(),
		}
	}
}

// При потере связи храним последнее изменение каждой причины, без очереди одинаковых сообщений.
#[derive(Default)]
pub(super) struct Alerts {
	current: Vec<Problem>,
	pending: BTreeMap<Problem, Change>,
	agents: instances::Changes,
}

enum Change {
	Raised,
	Cleared,
	// Продолжение уже отправленной части сообщения остаётся на том же языке.
	Remaining(String),
}

impl Alerts {
	fn observe(&mut self, current: &[Problem]) {
		for problem in current.iter().filter(|s| !self.current.contains(s)) {
			self.pending.insert(problem.clone(), Change::Raised);
		}
		for problem in self.current.iter().filter(|s| !current.contains(s)) {
			self.pending.insert(problem.clone(), Change::Cleared);
		}
		if current != self.current {
			self.current = current.to_vec();
		}
	}

	fn notification(&self) -> Option<(usize, Option<String>, Page)> {
		// В заголовке могут появиться предупреждение о пробе и отсчёт до отката.
		let mut left = MESSAGE_CHARS - 256;
		let mut lines = Vec::new();
		for (problem, change) in &self.pending {
			let mut line = match change {
				Change::Raised => format!("⚠️ {}", problem.text()),
				Change::Cleared => tr!(
					"✅ Снято предупреждение · {}",
					"✅ Alert cleared · {}",
					"✅ 警报已解除 · {}",
					problem.text()
				),
				Change::Remaining(tail) => tail.clone(),
			};
			let len = line.chars().count() + usize::from(!lines.is_empty());
			if len > left {
				if lines.is_empty() {
					let tail = line.split_off(line.char_indices().nth(left).unwrap().0);
					return Some((0, Some(tail), Page::new(line).home()));
				}
				break;
			}
			left -= len;
			lines.push(line);
		}
		(!lines.is_empty()).then(|| (lines.len(), None, Page::new(lines.join("\n")).home()))
	}
	fn delivered(&mut self, count: usize, tail: Option<String>) {
		for _ in 0..count {
			self.pending.pop_first();
		}
		if let Some(tail) = tail {
			self.pending
				.first_entry()
				.unwrap()
				.insert(Change::Remaining(tail));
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
			.map(|v| {
				tr!(
					"\nДоступна новая версия Retriever {v}",
					"\nRetriever {v} is available",
					"\nRetriever {v} 可用"
				)
			})
			.unwrap_or_default();
		let menu = Page::new(tr!(
			"Retriever {} · {} д. {} ч. {} мин.\nВыходы · {}\nПодключений · {active}\nПолучено {} · отправлено {}{update}",
			"Retriever {} · {} d {} h {} min\nUpstreams · {}\nConnections · {active}\nReceived {} · sent {}{update}",
			"Retriever {} · {} 天 {} 小时 {} 分\n出口 · {}\n连接 · {active}\n已接收 {} · 已发送 {}{update}",
			env!("CARGO_PKG_VERSION"),
			age / 86400,
			age / 3600 % 24,
			age / 60 % 60,
			if exits.is_empty() { t("нет", "none", "无") } else { &exits },
			binary_size(rx),
			binary_size(tx)
		))
		.row([(t("📊 Статистика", "📊 Statistics", "📊 统计"), "stats"), (t("🔍 Диагностика", "🔍 Diagnostics", "🔍 诊断"), "diagnose")])
		.row([("🌐 SmartDNS","smartdns"), ("📡 DNS","dns")])
		.row([(t("📥 Входы", "📥 Listeners", "📥 监听器"), "listeners"), (t("🔀 Выходы", "🔀 Upstreams", "🔀 出口"), "upstreams")])
		.row([(t("📦 Зеркало", "📦 Mirror", "📦 镜像"), "mirror"), (t("QR-код", "QR code", "二维码"), "draft-qr")])
		.row([(t("🔐 Сертификаты", "🔐 Certificates", "🔐 证书"), "tls"), (t("⚙️ Настройки", "⚙️ Settings", "⚙️ 设置"), "config")]);
		if self.hub().is_some() {
			menu.row([(t("🖥 Экземпляры", "🖥 Instances", "🖥 实例"), "instances")])
		} else {
			menu
		}
	}

	pub(super) async fn stats(&self) -> Page {
		let (total, active, errors, rx, tx, hits, misses) = self.net.metrics.totals();
		let (requests, selected, failed) = self.net.metrics.dns_totals();
		let rss = crate::dashboard::rss().map_or_else(
			|| t("нет данных", "no data", "暂无数据").to_owned(),
			binary_size,
		);
		let udp = self.net.metrics.udp_totals();
		Page::new(tr!(
			"С момента запуска служб\nПодключений · {total}, активных {active}, ошибок {errors}\nПолучено {} · отправлено {}\nПамять RSS · {rss}\nКеш · попаданий {hits}, промахов {misses}\nDNS · запросов {requests}, через SNI {selected}, ошибок {failed}\nUDP · активных ассоциаций {}\nДатаграммы ↓ {} ({})  ↑ {} ({})",
			"Since service startup\nConnections · {total}, active {active}, errors {errors}\nReceived {} · sent {}\nRSS memory · {rss}\nCache · hits {hits}, misses {misses}\nDNS · requests {requests}, via SNI {selected}, errors {failed}\nUDP · active associations {}\nDatagrams ↓ {} ({})  ↑ {} ({})",
			"自服务启动以来\n连接 · 总计 {total}，活跃 {active}，错误 {errors}\n已接收 {} · 已发送 {}\nRSS 内存 · {rss}\n缓存 · 命中 {hits}，未命中 {misses}\nDNS · 请求 {requests}，通过 SNI {selected}，错误 {failed}\nUDP · 活跃关联 {}\n数据报 ↓ {} ({})  ↑ {} ({})",
			binary_size(rx),
			binary_size(tx),
			udp.active,
			udp.packets_in,
			binary_size(udp.rx),
			udp.packets_out,
			binary_size(udp.tx)
		))
		.row([(t("Входы", "Listeners", "监听器"), "stats-in-0"), (t("Выходы", "Upstreams", "出口"), "stats-out-0")])
		.row([(t("Обновить", "Refresh", "刷新"), "stats")])
		.back("menu")
	}
	pub(super) fn mirror(&self) -> Page {
		let Some(origin) = self.info.mirror() else {
			return Page::new(t("Зеркало выключено", "Mirror disabled", "镜像已禁用")).back("menu");
		};
		let Ok(_access) = self.control.as_ref().map(|c| c.cache_guard()).transpose() else {
			return Page::new(t(
				"Кеш занят, попробуйте ещё раз после переключения служб.",
				"Cache busy. Try again after services finish switching.",
				"缓存正忙。请在服务切换完成后重试。",
			))
			.back("menu");
		};
		if let Some(c) = self.cache.as_ref().and_then(std::sync::Weak::upgrade) {
			let (files, bytes, pending) = c.stats();
			let (_, _, _, _, _, hits, misses) = self.net.metrics.totals();
			Page::new(tr!(
				"{origin}\nКеш · {}\nФайлов {files} · записывается {pending}\nПопаданий {hits} · промахов {misses}",
				"{origin}\nCache · {}\nFiles {files} · writing {pending}\nHits {hits} · misses {misses}",
				"{origin}\n缓存 · {}\n文件 {files} · 正在写入 {pending}\n命中 {hits} · 未命中 {misses}",
				binary_size(bytes)
			))
				.row([(t("Очистить кеш зеркала", "Clear mirror cache", "清除镜像缓存"), "purge")])
		.back("menu")
		} else {
			Page::new(tr!(
				"{origin}\nДисковый кеш выключен",
				"{origin}\nDisk cache disabled",
				"{origin}\n磁盘缓存已禁用"
			))
			.back("menu")
		}
	}

	pub(super) fn smart(&self) -> Page {
		if let Some(rules) = &self.rules {
			Page::new(rules.status())
				.row([(t("Источники", "Sources", "数据源"), "sources")])
				.row([(t("Обновить списки", "Refresh lists", "刷新列表"), "refresh")])
				.row([(
					t("Проверить домен", "Check domain", "检查域名"),
					"smart-diagnose",
				)])
				.back("menu")
		} else {
			Page::new(if self.info.smart_domain.is_some() {
				t(
					"Только DNS, без SNI-прокси",
					"DNS only, no SNI proxy",
					"仅 DNS，无 SNI 代理",
				)
			} else {
				t("SmartDNS выключен", "SmartDNS disabled", "SmartDNS 已禁用")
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
			return Page::new(t(
				"Используются только настройки и встроенные профили. Обновляемых источников нет.",
				"Only the configuration and built-in profiles are in use. No sources to refresh.",
				"仅使用配置和内置规则集，没有可刷新的数据源。",
			))
			.back("smartdns");
		}
		const SIZE: usize = 6;
		let pages = lines.len().div_ceil(SIZE);
		let page = page.min(pages - 1);
		let text = lines.chunks(SIZE).nth(page).unwrap().join("\n\n");
		let mut result = Page::new(tr!(
			"Источники · {}/{}\n\n{text}",
			"Sources · {}/{}\n\n{text}",
			"数据源 · {}/{}\n\n{text}",
			page + 1,
			pages
		));
		let mut navigation = Vec::new();
		if page > 0 {
			navigation.push((
				t("← Предыдущие", "← Previous", "← 上一页").to_string(),
				format!("sources-{}", page - 1),
			));
		}
		if page + 1 < pages {
			navigation.push((
				t("Далее →", "Next →", "下一页 →").to_string(),
				format!("sources-{}", page + 1),
			));
		}
		if !navigation.is_empty() {
			result.rows.push(navigation);
		}
		result.back("smartdns")
	}

	pub(super) fn dns(&self) -> Page {
		let (requests, selected, failed) = self.net.metrics.dns_totals();
		Page::new(tr!(
			"Запросов DNS · {requests}\nОтветов по правилам прокси · {selected}\nОшибок SERVFAIL · {failed}\n\n{}",
			"DNS requests · {requests}\nResponses by proxy rules · {selected}\nSERVFAIL errors · {failed}\n\n{}",
			"DNS 请求 · {requests}\n按代理规则应答 · {selected}\nSERVFAIL 错误 · {failed}\n\n{}",self.net.dns_status()))
			.row([(t("Очистить кеш DNS", "Clear DNS cache", "清除 DNS 缓存"), "clear-dns")])
		.back("menu")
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
			(t("Входы", "Listeners", "监听器"), view.listeners.len())
		} else {
			(t("Выходы", "Upstreams", "出口"), view.upstreams.len())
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
					"ok" => t("успех", "success", "成功"),
					"error" => t("ошибка", "error", "错误"),
					"backoff" => t("пауза", "backoff", "退避中"),
					_ => t("простой", "idle", "空闲"),
				};
				page.text
					.push_str(&format!("\n\n{} · {} · {}", exit.name, exit.kind, status));
				if let Some(ssh) = &exit.ssh {
					page.text.push_str(&tr!(
						"\nСессий {}/{} · каналов {} · очередь {}\nУстанавливается {} · обрывов {} · сбоев {}\nRTT {} мкс · открытие канала {} мкс",
						"\nSessions {}/{} · channels {} · queue {}\nConnecting {} · disconnects {} · failures {}\nRTT {} µs · channel open {} µs",
						"\n会话 {}/{} · 通道 {} · 队列 {}\n正在连接 {} · 断开 {} · 失败 {}\nRTT {} 微秒 · 打开通道 {} 微秒",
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
							tr!(
								"Переподключить SSH · {}",
								"Reconnect SSH · {}",
								"重新连接 SSH · {}",
								exit.name
							),
							format!("ssh-{revision:x}-{i:x}"),
						)]);
					}
				}
				&exit.traffic
			};
			page.text.push_str(&tr!(
				"\nАктивных {} · всего {} · ошибок {}\n↓ {}  ↑ {}",
				"\nActive {} · total {} · errors {}\n↓ {}  ↑ {}",
				"\n活跃 {} · 总计 {} · 错误 {}\n↓ {}  ↑ {}",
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
			_ => t("нет ответа HTTP", "no HTTP response", "无 HTTP 响应").to_owned(),
		};
		Ok((
			ips,
			tr!(
				"Выход {} · {target} · TLS за {ms} мс · {http}",
				"Upstream {} · {target} · TLS in {ms} ms · {http}",
				"出口 {} · {target} · TLS 耗时 {ms} 毫秒 · {http}",
				route.upstream_name(index)
			),
		))
	}

	fn explain(&self, host: &str, ips: &[IpAddr], status: &str) -> Page {
		let mut text = tr!(
			"🔍 {host}\nС сервера Retriever\n{status}",
			"🔍 {host}\nFrom the Retriever server\n{status}",
			"🔍 {host}\n从 Retriever 服务器发起\n{status}"
		);
		let own = self.info.smart_domain.as_deref() == Some(host);
		if !own && let Some(rules) = self.rules {
			if ips.is_empty() {
				if rules.uses_ip() && rules.domain(host).is_none() {
					text.push_str(t(
						"\nБез IP невозможно определить маршрут",
						"\nCannot determine the route without an IP address",
						"\n没有 IP 地址，无法确定路由",
					));
				} else {
					text.push_str(&tr!(
						"\nМаршрут · {}",
						"\nRoute · {}",
						"\n路由 · {}",
						rules.explain(host, None)
					));
				}
			} else {
				let decision = rules.route_for(host, ips);
				text.push_str(&tr!(
					"\nМаршрут · {decision}",
					"\nRoute · {decision}",
					"\n路由 · {decision}"
				));
				if decision == rules::Route::Proxy
					&& let Some(ip) = self.info.smart_address
				{
					text.push_str(&tr!(
						"\nАдрес прокси · {ip}",
						"\nProxy address · {ip}",
						"\n代理地址 · {ip}"
					));
				}
				for ip in ips.iter().take(6) {
					text.push_str(&format!("\n\n{ip}\n{}", rules.explain(host, Some(*ip))));
				}
				if ips.len() > 6 {
					text.push_str(t(
						"\nПоказаны первые 6 адресов. Решение учитывает все IP.",
						"\nShowing the first 6 addresses. All IPs were considered.",
						"\n仅显示前 6 个地址。路由决策已考虑所有 IP。",
					));
				}
			}
		} else {
			if own {
				text.push_str(t(
					"\nМаршрут · direct — имя сервера SmartDNS",
					"\nRoute · direct — SmartDNS server domain",
					"\n路由 · direct（SmartDNS 服务器域名）",
				));
			} else if self.info.smart_domain.is_some() {
				text.push_str(t(
					"\nБез подмены адресов",
					"\nNo address rewriting",
					"\n未改写地址",
				));
			}
			for ip in ips.iter().take(8) {
				text.push_str(&format!("\n{ip}"));
			}
		}
		Page::new(text)
			.row([(t("Проверить повторно", "Check again", "再次检查"), "again")])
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
				Ok(Ok(ips)) => (
					ips,
					t(
						"DNS доступен, проверить TLS не удалось",
						"DNS available, TLS check failed",
						"DNS 可用，TLS 检查失败",
					)
					.to_owned(),
				),
				_ => (
					Vec::new(),
					t(
						"Нет подтверждённого соединения DNS/TLS",
						"DNS/TLS connection could not be verified",
						"无法确认 DNS/TLS 连接",
					)
					.to_owned(),
				),
			},
		};
		self.explain(host, &ips, &status)
	}
}
impl Bot {
	pub(super) async fn certificates(&self) -> (String, Vec<Problem>) {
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
						alerts.push(Problem::Expired(label.clone()));
					} else if left <= 7 * 86400 {
						alerts.push(Problem::Expiring(label.clone(), until.clone()));
					}
					tr!(
						"{label}\nДо {until} UTC · {}",
						"{label}\nUntil {until} UTC · {}",
						"{label}\n有效期至 {until} UTC · {}",
						if left <= 0 {
							t("истёк", "expired", "已过期").to_owned()
						} else {
							tr!("осталось {} д.", "{} days left", "剩余 {} 天", left / 86400)
						}
					)
				}
				_ => {
					alerts.push(Problem::Missing(label.clone()));
					tr!(
						"{label}\nСертификат недоступен",
						"{label}\nCertificate unavailable",
						"{label}\n证书不可用"
					)
				}
			};
			lines.push(caption);
		}
		let text = if lines.is_empty() {
			t(
				"Нет настроенных сертификатов",
				"No certificates configured",
				"未配置证书",
			)
			.to_owned()
		} else {
			tr!(
				"Сертификаты на диске\n\n{}",
				"Certificates on disk\n\n{}",
				"磁盘上的证书\n\n{}",
				lines.join("\n\n")
			)
		};
		(text, alerts)
	}

	async fn alerts(&self) -> Vec<Problem> {
		let mut alerts = self.certificates().await.1;
		for (index, (kind, stats, pool)) in self.net.upstream_stats().enumerate() {
			if stats.last.load(Relaxed) == 2 {
				alerts.push(Problem::Upstream(
					kind,
					self.net.upstream_name(index).to_owned(),
				));
			}
			if pool.is_some_and(|p| !p.reverse_ready()) {
				alerts.push(Problem::Reverse(self.net.upstream_name(index).to_owned()));
			}
		}
		if let Some(rules) = &self.rules {
			if rules.refresh_failed() {
				alerts.push(Problem::SmartDns);
			}
			if rules.geo_refresh_failed() {
				alerts.push(Problem::GeoIp);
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
			self.language(admin)
				.scope(async {
					let state = notified.entry(admin).or_default();
					state.agents.observe(revision, &agents);
					if let Some((batch, page)) = state.agents.notification()
						&& self.send(admin, page).await.is_ok()
					{
						state.agents.sent(&batch);
					}
					state.observe(&current);
					while let Some((count, tail, page)) = state.notification() {
						if self.send(admin, page).await.is_err() {
							break;
						}
						state.delivered(count, tail);
					}
				})
				.await;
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
