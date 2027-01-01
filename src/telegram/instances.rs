use super::{Bot, Page, report::binary_size};
use crate::{
	dashboard::Sample,
	management::{Hub, Instance, Report},
};
use std::{collections::BTreeMap, sync::Arc};

const PER_PAGE: usize = 6;

fn elapsed(seconds: u64) -> String {
	match seconds {
		0..60 => format!("{seconds} с"),
		60..3600 => format!("{} мин. {} с", seconds / 60, seconds % 60),
		3600..86400 => format!("{} ч. {} мин.", seconds / 3600, seconds % 3600 / 60),
		_ => format!("{} д. {} ч.", seconds / 86400, seconds % 86400 / 3600),
	}
}

fn status(instance: &Instance) -> (&'static str, &'static str) {
	match instance.state {
		"online" => ("🟢", "в сети"),
		"idle" => ("💤", "простой"),
		"stale" => ("🟡", "данные устарели"),
		"offline" => ("🔴", "нет связи"),
		_ => ("⚪", "ожидается первый отчёт"),
	}
}

fn last_seen(instance: &Instance) -> String {
	let (icon, label) = status(instance);
	let seen = instance
		.last_seen_secs
		.map(|s| format!(" · {} назад", elapsed(s)))
		.unwrap_or_default();
	format!("{icon} {} · {label}{seen}", instance.name)
}

impl Page {
	pub(super) fn paged(
		mut self,
		start: usize,
		n: usize,
		step: usize,
		mut key: impl FnMut(usize) -> String,
	) -> Self {
		let mut nav = Vec::new();
		if start > 0 {
			nav.push(("← Предыдущие".into(), key(start.saturating_sub(step))));
		}
		nav.push(("Обновить".into(), key(start)));
		if start + step < n {
			nav.push(("Далее →".into(), key(start + step)));
		}
		self.rows.push(nav);
		self
	}
}

impl Bot {
	pub(super) fn hub(&self) -> Option<(u64, Arc<Hub>)> {
		let view = self.control.as_ref()?.current()?;
		Some((view.generation, view.hub.clone()?))
	}

	pub(super) fn instances(&self, key: &str) -> Page {
		let Some((revision, hub)) = self.hub() else {
			return Page::new("Мониторинг клиентов на этом сервере выключен.").back("menu");
		};
		self.instance_page(&hub, revision, key)
	}

	pub(super) fn instance_page(&self, hub: &Hub, revision: u64, key: &str) -> Page {
		// Список клиентов фиксирован в пределах поколения настроек Hub.
		let list = hub.instances();
		let stale =
			|| Page::new("Список экземпляров изменился. Откройте его заново.").back("instances");
		if key.is_empty() {
			return self.overview(&list, revision, 0);
		}
		let mut parts = key.split('-');
		let index = |field: Option<&str>| u32::from_str_radix(field?, 16).ok().map(|n| n as usize);
		if parts.next().and_then(|v| u64::from_str_radix(v, 16).ok()) != Some(revision) {
			return stale();
		}
		let (Some(target), Some(tab), Some(start), None) = (
			parts.next(),
			parts.next(),
			index(parts.next()),
			parts.next(),
		) else {
			return stale();
		};
		if target == "all" && tab == "m" {
			return self.overview(&list, revision, start);
		}
		let Some(i) = index(Some(target)) else {
			return stale();
		};
		let Some(instance) = list.get(i) else {
			return stale();
		};
		let key =
			|section: &str, offset: usize| format!("i-{revision:x}-{i:x}-{section}-{offset:x}");
		let remote = hub.remote(&instance.name);
		let role = remote.as_ref().map_or("только чтение", |state| {
			state.capabilities.role.as_str()
		});
		let head = format!("Клиент · {role}\n{}", last_seen(instance));
		let back = |page: Page| {
			let list = list_key(revision, i / PER_PAGE * PER_PAGE);
			if tab == "m" {
				page.back(&list)
			} else {
				page.row([("Все экземпляры", &list)]).back(&key("m", 0))
			}
		};
		let Some((report, history)) =
			hub.details(&instance.name, if tab == "m" { 3600 } else { 0 })
		else {
			return back(Page::new(head).row([("Обновить", &key("m", 0))]));
		};
		let nav = |offset| key(tab, offset);
		let mut page = match tab {
			"m" => summary(&report, &history)
				.row([("Входы", &key("in", 0)), ("Выходы", &key("out", 0))])
				.row([
					("Сессии SSH", &key("ssh", 0)),
					("Сертификаты", &key("tls", 0)),
				])
				.row([("Обновить", &key("m", 0))]),
			"in" | "out" => Self::port_table(&report.metrics, tab == "in", start, None, nav),
			"ssh" => sessions(&report, start, nav),
			"tls" => certificates(&report, start, nav),
			_ => return stale(),
		};
		page.text = format!("{head}\n\n{}", page.text);
		if tab == "m" && remote.is_some() {
			page = page.row([("Управление клиентом", &format!("agent-{revision:x}-{i:x}"))]);
		}
		back(page)
	}

	fn overview(&self, list: &[Instance], revision: u64, start: usize) -> Page {
		let (_, local_active, _, local_rx, local_tx, _, _) = self.net.metrics.totals();
		let start = if start < list.len() {
			start / PER_PAGE * PER_PAGE
		} else {
			0
		};
		let mut rx = 0u128;
		let mut tx = 0u128;
		let mut fresh = 0;
		let mut seen = 0;
		for instance in list {
			if matches!(instance.state, "online" | "idle") {
				fresh += 1;
			}
			if instance.last_seen_secs.is_some() {
				seen += 1;
				rx += u128::from(instance.rx);
				tx += u128::from(instance.tx);
			}
		}
		let mut page = Page::new(format!(
			"Локальный Hub · {} · {} · активных {local_active}\n↓ {}  ↑ {}\n\nКлиенты · {} · свежих отчётов {fresh}\nТрафик по последним отчётам ({seen})\n↓ {}  ↑ {}",
			env!("CARGO_PKG_VERSION"), std::env::consts::OS, binary_size(local_rx), binary_size(local_tx),
			list.len(), binary_size(rx), binary_size(tx)
		))
		.row([("Статистика сервера", "stats")]);
		for (i, instance) in list.iter().enumerate().skip(start).take(PER_PAGE) {
			page.text.push_str(&format!("\n\n{}", last_seen(instance)));
			if let (Some(os), Some(version)) = (&instance.os, &instance.version) {
				page.text.push_str(&format!(
					"\n{os} · {version} · активных {} · ошибок {}",
					instance.active, instance.errors
				));
			}
			page.rows.push(vec![(
				format!("{} {}", status(instance).0, instance.name),
				format!("i-{revision:x}-{i:x}-m-0"),
			)]);
		}
		page.paged(start, list.len(), PER_PAGE, |p| list_key(revision, p))
			.back("menu")
	}
}

fn list_key(revision: u64, start: usize) -> String {
	format!("i-{revision:x}-all-m-{start:x}")
}

fn summary(report: &Report, history: &[Sample]) -> Page {
	let metrics = &report.metrics;
	let t = &metrics.totals;
	let dns = &metrics.dns;
	let udp = &metrics.udp;
	let current = &report.current;
	let cpu = current
		.cpu_percent
		.map_or_else(|| "—".into(), |v| format!("{v:.1}%"));
	let rss = current.rss_bytes.map_or_else(|| "—".into(), binary_size);
	let trial = if report.temporary {
		"⚠️ Временная конфигурация клиента\n"
	} else {
		""
	};
	let partial = if report.partial {
		"⚠️ Показана часть данных из-за размера отчёта.\n"
	} else {
		""
	};
	let mut text = format!(
		"{trial}{partial}Retriever {} · {} {}\nВремя работы · {}\nCPU {cpu} · RSS {rss}\nВходов {} · выходов {}\nПодключений {} · активных {} · ошибок {}\nТрафик ↓ {}  ↑ {}\nСкорость ↓ {}/с  ↑ {}/с\nDNS · запросов {}, через прокси {}, ошибок {}\nUDP · ассоциаций {} · датаграммы ↓ {} ↑ {}",
		report.version,
		report.os,
		report.arch,
		elapsed(report.uptime_secs),
		metrics.listeners.len(),
		metrics.upstreams.len(),
		t.total,
		t.active,
		t.errors,
		binary_size(t.rx),
		binary_size(t.tx),
		binary_size(current.rx_per_sec),
		binary_size(current.tx_per_sec),
		dns.requests,
		dns.proxied,
		dns.errors,
		udp.active,
		udp.packets_in,
		udp.packets_out,
	);
	if let Some(c) = &metrics.cache {
		text.push_str(&format!(
			"\nКеш · {} · файлов {}, в работе {}\nПопаданий {} · промахов {}",
			binary_size(c.bytes),
			c.files,
			c.pending,
			c.hits,
			c.misses
		));
	} else {
		text.push_str("\nКеш зеркала выключен");
	}
	if history.len() > 1 {
		text.push_str(&format!(
			"\n\nСкорость за час до последнего отчёта\n↓ {}\n↑ {}",
			sparkline(history, |s| s.rx_per_sec),
			sparkline(history, |s| s.tx_per_sec)
		));
	}
	Page::new(text)
}

fn sparkline(history: &[Sample], value: fn(&Sample) -> u64) -> String {
	let peak = history.iter().map(value).max().unwrap_or_default();
	let graph = history
		.chunks(history.len().div_ceil(22).max(1))
		.map(|chunk| {
			let n = chunk.iter().map(value).max().unwrap_or_default();
			let level = (u128::from(n) * 7 / u128::from(peak.max(1))) as usize;
			['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'][level]
		})
		.collect::<String>();
	format!("{graph} {}/с", binary_size(peak))
}

fn sessions(report: &Report, start: usize, key: impl Fn(usize) -> String) -> Page {
	let pools = report
		.metrics
		.upstreams
		.iter()
		.filter_map(|u| Some((&u.name, u.ssh.as_ref()?)));
	let n = pools
		.clone()
		.map(|(_, pool)| pool.sessions.len())
		.sum::<usize>();
	let start = if start < n { start } else { 0 };
	let mut page = Page::new(format!("Сессии SSH · {n}"));
	for (name, s) in pools
		.flat_map(|(name, pool)| pool.sessions.iter().map(move |s| (name, s)))
		.skip(start)
		.take(PER_PAGE)
	{
		page.text.push_str(&format!(
			"\n\n{name} · #{} · {}\nКаналов {} · RTT {} мкс · открытие {} мкс\n↓ {}  ↑ {}",
			s.id,
			elapsed(s.age_secs),
			s.channels,
			s.rtt_us,
			s.open_us,
			binary_size(s.rx),
			binary_size(s.tx)
		));
	}
	page.paged(start, n, PER_PAGE, key)
}

fn certificates(report: &Report, start: usize, key: impl Fn(usize) -> String) -> Page {
	let certs = &report.certificates;
	let start = if start < certs.len() { start } else { 0 };
	let mut page = Page::new(format!("Сертификаты · {}", certs.len()));
	for c in certs.iter().skip(start).take(PER_PAGE) {
		let state = match c.days_left {
			Some(left) if left < 0 => "истёк".to_owned(),
			Some(left) => format!("осталось {left} д."),
			None => "срок неизвестен".to_owned(),
		};
		page.text.push_str(&format!(
			"\n\n{} · {}\n{} · {state}",
			c.listener,
			c.source,
			c.expires.as_deref().unwrap_or("—")
		));
	}
	page.paged(start, certs.len(), PER_PAGE, key)
}

#[derive(Default)]
struct Presence {
	known: Option<bool>,
	changed: bool,
	pending: Option<bool>,
}

impl Presence {
	fn observe(&mut self, state: &str) {
		let online = match state {
			"online" | "idle" => true,
			"offline" => false,
			_ => {
				self.changed = false;
				return;
			}
		};
		let Some(last) = self.known else {
			self.known = Some(online);
			return;
		};
		if last == online {
			self.changed = false;
		} else if self.changed {
			self.known = Some(online);
			self.pending = Some(online);
			self.changed = false;
		} else {
			self.changed = true;
		}
	}
}

#[derive(Default)]
pub(super) struct Changes {
	revision: Option<u64>,
	agents: BTreeMap<String, Presence>,
}

impl Changes {
	pub(super) fn observe(&mut self, revision: Option<u64>, agents: &[Instance]) {
		if self.revision != revision {
			self.agents.clear();
			self.revision = revision;
		}
		for agent in agents {
			self.agents
				.entry(agent.name.clone())
				.or_default()
				.observe(agent.state);
		}
	}

	pub(super) fn notification(&self) -> Option<(Vec<String>, Page)> {
		// Отправляем ограниченными партиями. Если Telegram недоступен, сохраняем
		// лишь последнее подтверждённое изменение для каждого клиента.
		let mut batch = Vec::new();
		let mut text = String::new();
		for (name, online) in self
			.agents
			.iter()
			.filter_map(|(k, v)| Some((k, v.pending?)))
			.take(12)
		{
			let state = if online {
				"🟢 связь восстановлена"
			} else {
				"🔴 нет связи"
			};
			text.push_str(&format!("Клиент {name} · {state}\n"));
			batch.push(name.clone());
		}
		(!batch.is_empty()).then(|| {
			(
				batch,
				Page::new(text).row([("Экземпляры", "instances")]).home(),
			)
		})
	}

	pub(super) fn sent(&mut self, batch: &[String]) {
		for name in batch {
			if let Some(item) = self.agents.get_mut(name) {
				item.pending = None;
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn presence_changes_need_two_stable_checks() {
		let hub = Hub::fixture(&["laptop"]);
		let mut agents = hub.instances();
		let mut notified = Changes::default();
		for state in [
			"never", "idle", "stale", "offline", "online", "offline", "stale", "offline",
		] {
			agents[0].state = state;
			notified.observe(Some(1), &agents);
			assert!(notified.notification().is_none());
		}
		notified.observe(Some(1), &agents);
		let (ids, page) = notified.notification().unwrap();
		assert!(page.text.contains("laptop · 🔴 нет связи"));
		assert!(notified.notification().is_some());
		notified.sent(&ids);
		notified.observe(Some(1), &agents);
		assert!(notified.notification().is_none());
		agents[0].state = "idle";
		notified.observe(Some(1), &agents);
		assert!(notified.notification().is_none());
		agents[0].state = "online";
		notified.observe(Some(1), &agents);
		assert!(
			notified
				.notification()
				.unwrap()
				.1
				.text
				.contains("связь восстановлена")
		);
		notified.observe(Some(2), &agents);
		assert!(notified.notification().is_none());
	}

	#[test]
	fn hourly_chart_limits_width_and_handles_empty_or_large_counters() {
		let data = vec![Sample::default(); 120];
		assert!(sparkline(&data, |s| s.rx_per_sec).contains("0.0 Б/с"));
		assert!(sparkline(&data, |_| u64::MAX).starts_with('█'));
		assert_eq!(elapsed(86461), "1 д. 0 ч.");
	}
}
