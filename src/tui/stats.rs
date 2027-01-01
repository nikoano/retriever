use super::{
	Ui,
	ui::{moved, page},
};
use anyhow::{Context, Result, ensure};
use crossterm::event::KeyCode;
use ratatui::{
	Frame,
	layout::{Constraint, Layout},
	style::{Color, Stylize},
	text::Line,
	widgets::{List, ListState, Paragraph, Tabs},
};
use retriever_core::engine::{Certificate, Sample, Snapshot};
use serde::Deserialize;
use std::{
	net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
	path::Path,
	time::{Duration, Instant},
};
use tokio_util::task::AbortOnDropHandle;
use url::Url;

const RANGES: [&str; 4] = ["1m", "5m", "1h", "24h"];
const TABS: [&str; 6] = [
	"1 Обзор",
	"2 Входы",
	"3 Выходы",
	"4 SSH",
	"5 Сервисы",
	"6 Hub",
];
const HUB: usize = TABS.len() - 1;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Agent {
	name: String,
	state: String,
	last_seen_secs: Option<u64>,
	os: Option<String>,
	version: Option<String>,
	active: u64,
	errors: u64,
	rx: u64,
	tx: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Report {
	refresh_ms: u64,
	history_secs: u64,
	instances: Option<Vec<Agent>>,
	instance: Option<String>,
	current: Option<Sample>,
	#[serde(flatten)]
	details: Option<Details>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Details {
	version: String,
	os: Option<String>,
	arch: Option<String>,
	partial: Option<bool>,
	uptime_secs: u64,
	temporary: bool,
	history: Series,
	certificates: Vec<Certificate>,
	#[serde(flatten)]
	stats: Snapshot,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Series {
	range_secs: u64,
	samples: Vec<Sample>,
}

impl Report {
	fn agent(&self) -> Option<&Agent> {
		let name = self.instance.as_ref()?;
		self.instances.as_ref()?.iter().find(|a| a.name == *name)
	}

	fn decode(data: &[u8], agent: Option<&str>) -> Result<Self> {
		let report: Self = serde_json::from_slice(data).context("Неверный ответ панели")?;
		ensure!(
			report.instance.as_deref() == agent && (agent.is_none() || report.agent().is_some()),
			"Панель вернула другой экземпляр"
		);
		ensure!(
			(report.current.is_some() && report.details.is_some())
				|| (agent.is_some() && report.current.is_none() && report.details.is_none()),
			"Неполный ответ панели"
		);
		Ok(report)
	}
}

fn address(doc: &noyalib::Value) -> Option<String> {
	let dashboard = doc.get("dashboard")?;
	let mut listen: SocketAddr = dashboard.get("listen")?.as_str()?.parse().ok()?;
	if listen.ip().is_unspecified() {
		listen.set_ip(if listen.is_ipv4() {
			IpAddr::V4(Ipv4Addr::LOCALHOST)
		} else {
			IpAddr::V6(Ipv6Addr::LOCALHOST)
		});
	}
	let tls = dashboard.get("tls");
	match tls.and_then(|t| t.get("mode")).and_then(|v| v.as_str()) {
		Some("auto") => {
			let host = tls?.get("domain")?.as_str()?;
			Some(format!("https://{host}:{}", listen.port()))
		}
		Some("manual") => Some(format!("https://{listen}")),
		_ => Some(format!("http://{listen}")),
	}
}

fn endpoint(input: &str) -> Result<Url> {
	let mut url = Url::parse(input).context("Нужен адрес панели со схемой http:// или https://")?;
	ensure!(
		matches!(url.scheme(), "http" | "https")
			&& url.username().is_empty()
			&& url.password().is_none()
			&& url.query().is_none()
			&& url.fragment().is_none()
			&& matches!(url.path(), "/" | "/stats" | "/stats.json"),
		"Нужен адрес панели без логина, пароля и параметров"
	);
	url.set_path("/stats.json");
	Ok(url)
}

async fn fetch(request: reqwest::RequestBuilder, agent: Option<String>) -> Result<Option<Report>> {
	const MAX: usize = 4 * 1024 * 1024;
	let mut response = request.send().await.context("Нет связи с панелью")?;
	let status = response.status();
	if status == reqwest::StatusCode::UNAUTHORIZED {
		return Ok(None);
	}
	ensure!(status.is_success(), "Панель · HTTP {status}");
	let mut data = Vec::new();
	while let Some(chunk) = response.chunk().await? {
		ensure!(data.len() + chunk.len() <= MAX, "Ответ панели больше 4 МиБ");
		data.extend_from_slice(&chunk);
	}
	Report::decode(&data, agent.as_deref()).map(Some)
}

pub(super) fn bytes(n: u64) -> String {
	let mut value = n as f64;
	for unit in ["Б", "КиБ", "МиБ", "ГиБ", "ТиБ", "ПиБ"] {
		if value < 1024.0 {
			return format!("{value:.1} {unit}");
		}
		value /= 1024.0;
	}
	format!("{value:.1} ЭиБ")
}

fn duration(s: u64) -> String {
	match s {
		0..60 => format!("{s} с"),
		60..3600 => format!("{} мин {} с", s / 60, s % 60),
		3600..86400 => format!("{} ч {} мин", s / 3600, s / 60 % 60),
		_ => format!("{} д {} ч", s / 86400, s / 3600 % 24),
	}
}

fn clean(s: &str) -> String {
	s.chars().filter(|c| !c.is_control()).collect()
}

fn chart(history: &Series, end: u64, width: usize, value: fn(&Sample) -> Option<f64>) -> String {
	let span = history.range_secs.clamp(1, 86400) * 1000;
	let mut columns: Vec<Option<f64>> = vec![None; width.max(1)];
	for sample in &history.samples {
		let Some(age) = end.checked_sub(sample.at_ms) else {
			continue;
		};
		if age < span
			&& let Some(n) = value(sample)
		{
			let col = columns.len() - 1 - (age * columns.len() as u64 / span) as usize;
			columns[col] = Some(n.max(columns[col].unwrap_or_default()));
		}
	}
	let peak = columns.iter().flatten().copied().fold(0.0, f64::max);
	columns
		.into_iter()
		.map(|column| match column {
			None => ' ',
			Some(0.0) => '·',
			Some(n) => {
				['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'][((n / peak * 7.0).round() as usize).min(7)]
			}
		})
		.collect()
}

fn overview(report: &Report, details: &Details, p: Sample, width: u16) -> Vec<Line<'static>> {
	let t = &details.stats.totals;
	let mut lines = vec![
		Line::from(format!(
			"v{}  {} {}   Время работы {}{}",
			clean(&details.version),
			clean(details.os.as_deref().unwrap_or("")),
			clean(details.arch.as_deref().unwrap_or("")),
			duration(details.uptime_secs),
			if details.temporary {
				"   Временная конфигурация"
			} else {
				""
			}
		)),
		Line::from(format!(
			"Подключения   {} активных   {} всего   Ошибки {}",
			t.active, t.total, t.errors
		)),
		Line::from(format!("Трафик   ↓ {}    ↑ {}", bytes(t.rx), bytes(t.tx))),
		Line::default(),
	];
	let h = &details.history;
	let history = report.history_secs != 0 && h.range_secs != 0;
	if history {
		lines.push(
			Line::from(format!(
				"За {}  ·  пик в столбце  ·  пробелы без замеров",
				duration(h.range_secs)
			))
			.dark_gray(),
		);
	}
	let mut row = |label: String, color: Color, value: fn(&Sample) -> Option<f64>| {
		lines.push(Line::from(label).fg(color).bold());
		if history {
			lines.push(Line::from(chart(h, p.at_ms, usize::from(width), value)).fg(color));
		}
	};
	row(
		format!("↓ Получено   {}/с", bytes(p.rx_per_sec)),
		Color::Cyan,
		|p| Some(p.rx_per_sec as f64),
	);
	row(
		format!("↑ Отправлено {}/с", bytes(p.tx_per_sec)),
		Color::Green,
		|p| Some(p.tx_per_sec as f64),
	);
	row(
		format!("Активные     {}", p.active),
		Color::White,
		|p| Some(p.active as f64),
	);
	row(
		format!(
			"CPU          {}",
			p.cpu_percent.map_or("—".into(), |n| format!("{n:.1}%"))
		),
		Color::Yellow,
		|p| p.cpu_percent,
	);
	row(
		format!("RSS          {}", p.rss_bytes.map_or("—".into(), bytes)),
		Color::Magenta,
		|p| p.rss_bytes.map(|n| n as f64),
	);
	lines
}

fn rows(report: &Report, page: usize) -> Vec<String> {
	let mut items = Vec::new();
	if page == HUB {
		if let Some(agents) = &report.instances {
			items.push("Локальный Hub".into());
			for a in agents {
				let ago = a.last_seen_secs.map_or("нет отчётов".into(), |s| {
					format!("{} назад", duration(s))
				});
				items.push(format!(
					"{}   {}   {}   {}   {}\n  Активные {}   Ошибки {}   ↓ {}   ↑ {}",
					clean(&a.name),
					clean(&a.state),
					ago,
					clean(a.os.as_deref().unwrap_or("")),
					clean(a.version.as_deref().unwrap_or("")),
					a.active,
					a.errors,
					bytes(a.rx),
					bytes(a.tx)
				));
			}
		}
		return items;
	}
	let Some(d) = &report.details else {
		return items;
	};
	let s = &d.stats;
	macro_rules! traffic {
		($t:expr) => {
			format!(
				"Активные {}   Всего {}   Ошибки {}   ↓ {}   ↑ {}",
				$t.active,
				$t.total,
				$t.errors,
				bytes($t.rx),
				bytes($t.tx)
			)
		};
	}
	match page {
		1 => {
			for entry in &s.listeners {
				let via = if entry.via.is_empty() {
					String::new()
				} else {
					format!(" → {}", clean(&entry.via.join(" → ")))
				};
				items.push(format!(
					"{}   {}   {}{}\n  {}",
					clean(&entry.name),
					clean(&entry.kind),
					clean(&entry.listen),
					via,
					traffic!(entry.traffic)
				));
			}
		}
		2 => {
			for exit in &s.upstreams {
				items.push(format!(
					"{}   {}   {}\n  {}",
					clean(&exit.name),
					clean(&exit.kind),
					clean(&exit.status),
					traffic!(exit.traffic)
				));
			}
		}
		3 => {
			for exit in &s.upstreams {
				let Some(pool) = &exit.ssh else { continue };
				let name = clean(&exit.name);
				items.push(format!(
					concat!(
						"{}   Сессии {}/{}   Каналы {}   Очередь {}   Установка {}\n",
						"  RTT {} мкс   Открытие {} мкс   Обрывы {}   Сбои {}"
					),
					name,
					pool.connections,
					pool.max_connections,
					pool.channels,
					pool.queued,
					pool.handshakes,
					pool.rtt_us,
					pool.open_us,
					pool.disconnects,
					pool.failures
				));
				for session in &pool.sessions {
					items.push(format!(
						"  {name} #{}   {}   Каналы {}   ↓ {}   ↑ {}\n    RTT {} мкс   Открытие {} мкс",
						session.id,
						duration(session.age_secs),
						session.channels,
						bytes(session.rx),
						bytes(session.tx),
						session.rtt_us,
						session.open_us
					));
				}
			}
		}
		4 => {
			let (dns, udp) = (&s.dns, &s.udp);
			items.push(format!(
				"DNS   Запросы {}   Через прокси {}   Ошибки {}",
				dns.requests, dns.proxied, dns.errors
			));
			items.push(format!(
				"UDP   Активные {}   Датаграммы ↓ {} ↑ {}   ↓ {}   ↑ {}",
				udp.active,
				udp.packets_in,
				udp.packets_out,
				bytes(udp.rx),
				bytes(udp.tx)
			));
			if let Some(c) = &s.cache {
				items.push(format!(
					"Кеш   {} файлов   {}   Запись {}   Попадания {}   Промахи {}",
					c.files,
					bytes(c.bytes),
					c.pending,
					c.hits,
					c.misses
				));
			}
			for cert in &d.certificates {
				items.push(format!(
					"TLS   {}   {}   До {}   Дней {}",
					clean(&cert.listener),
					cert.source,
					clean(cert.expires.as_deref().unwrap_or("—")),
					cert.days_left.map_or("—".into(), |n| n.to_string())
				));
			}
		}
		_ => (),
	}
	items
}

#[derive(Default)]
struct Panel {
	page: usize,
	period: usize,
	agent: Option<String>,
	report: Option<Report>,
	rows: Vec<String>,
	list: ListState,
	step: usize,
	last: usize,
	message: String,
}

impl Panel {
	fn reload_rows(&mut self) {
		self.rows = self
			.report
			.as_ref()
			.map(|r| rows(r, self.page))
			.unwrap_or_default();
		if self.page != 0 {
			self.last = self.rows.len().saturating_sub(1);
			self.list.select(Some(
				self.list.selected().unwrap_or_default().min(self.last),
			));
		}
	}

	fn change_page(&mut self, page: usize) {
		self.page = page;
		self.list = ListState::default();
		self.reload_rows();
	}

	fn draw(&mut self, frame: &mut Frame) {
		use Constraint::{Fill, Length};
		let instance = self
			.agent
			.as_deref()
			.map(clean)
			.unwrap_or_else(|| "Панель".into());
		let range = RANGES[self.period];
		let label = format!("{instance}   {range}   {}", clean(&self.message));
		let area = page(
			frame,
			&label,
			"Tab раздел   ←→ период   ↑↓ выбор   Enter открыть   r обновить   Esc назад",
		);
		let [tabs, note, body] = Layout::vertical([Length(1), Length(1), Fill(1)]).areas(area);
		self.step = usize::from(body.height / 2).max(1);
		frame.render_widget(
			Tabs::new(TABS)
				.select(self.page)
				.padding("", "")
				.highlight_style(ratatui::style::Style::new().black().on_cyan()),
			tabs,
		);
		let Some(report) = &self.report else { return };
		if let Some(a) = report.agent() {
			let age = a.last_seen_secs.map_or("Нет отчётов".into(), |n| {
				format!("Отчёт {} назад", duration(n))
			});
			let stale = if matches!(a.state.as_str(), "offline" | "stale") {
				" · Данные устарели"
			} else {
				""
			};
			let partial = if report
				.details
				.as_ref()
				.is_some_and(|d| d.partial == Some(true))
			{
				" · Неполный отчёт"
			} else {
				""
			};
			frame.render_widget(
				Line::from(format!("{} · {age}{stale}{partial}", clean(&a.state))).yellow(),
				note,
			);
		}
		if self.page == 0
			&& let (Some(details), Some(p)) = (&report.details, report.current)
		{
			let lines = overview(report, details, p, body.width);
			self.last = lines.len().saturating_sub(body.height.into());
			let skip = self.list.selected().unwrap_or_default().min(self.last);
			self.list.select(Some(skip));
			frame.render_widget(Paragraph::new(lines).scroll((skip as u16, 0)), body);
		} else if self.rows.is_empty() {
			let text = if self.page == HUB {
				"Панель без Hub. Для списка агентов нужен management.hub."
			} else if report.current.is_none() {
				"Ожидание первого отчёта агента."
			} else {
				"Нет данных в этом разделе."
			};
			frame.render_widget(
				Paragraph::new(text).wrap(ratatui::widgets::Wrap { trim: false }),
				body,
			);
		} else if body.height >= 2 {
			let list = List::new(self.rows.iter().map(String::as_str))
				.highlight_symbol(" ❯ ")
				.highlight_style(ratatui::style::Style::new().black().on_cyan());
			frame.render_stateful_widget(list, body, &mut self.list);
		}
	}

	fn key(&mut self, ui: &mut Ui, key: KeyCode) -> Result<bool> {
		let row = self.list.selected().unwrap_or_default();
		match key {
			KeyCode::Char(n @ '1'..='6') => self.change_page((n as u8 - b'1') as usize),
			KeyCode::Tab => self.change_page((self.page + 1) % TABS.len()),
			KeyCode::BackTab => self.change_page((self.page + TABS.len() - 1) % TABS.len()),
			KeyCode::Enter if self.page == HUB && !self.rows.is_empty() => {
				let agent = row
					.checked_sub(1)
					.and_then(|i| self.report.as_ref()?.instances.as_ref()?.get(i))
					.map(|a| a.name.clone());
				if self.agent != agent {
					self.agent = agent;
					self.report = None;
					self.change_page(0);
					return Ok(true);
				}
				self.change_page(0);
			}
			KeyCode::Enter => {
				if let Some(item) = self.rows.get(row) {
					ui.show(TABS[self.page], item)?;
				}
			}
			KeyCode::Left | KeyCode::Right => {
				self.period = (self.period
					+ if key == KeyCode::Right {
						1
					} else {
						RANGES.len() - 1
					})
					% RANGES.len();
				self.report = None;
				self.rows.clear();
				return Ok(true);
			}
			KeyCode::Char('r') => return Ok(true),
			code => self
				.list
				.select(Some(moved(code, row, self.last, self.step))),
		}
		Ok(self.page == HUB && self.report.is_none() && self.agent.take().is_some())
	}
}

pub(super) fn local(
	ui: &mut Ui,
	client: &mut retriever_core::local::Client,
	agent: Option<String>,
) -> Result<()> {
	let mut panel = Panel {
		agent,
		period: 1,
		message: "Локальный процесс · каждые 2 с".into(),
		..Panel::default()
	};
	let mut due = Instant::now();
	loop {
		if Instant::now() >= due {
			let mut query = format!("range={}", RANGES[panel.period]);
			if let Some(name) = &panel.agent {
				query.push_str("&instance=");
				query.push_str(name);
			}
			let data = ui
				.block_on(client.call(retriever_core::local::Request::Statistics(query)))?
				.text()?;
			panel.report = Some(Report::decode(data.as_bytes(), panel.agent.as_deref())?);
			panel.reload_rows();
			due = Instant::now() + Duration::from_secs(2);
		}
		ui.draw(|f| panel.draw(f))?;
		if let Some(k) = ui.key(Some(due.saturating_duration_since(Instant::now())))? {
			if matches!(k.code, KeyCode::Esc | KeyCode::Char('q')) {
				return Ok(());
			}
			if panel.key(ui, k.code)? {
				due = Instant::now();
			}
		}
	}
}

pub(super) fn run(ui: &mut Ui, config: &Path, hub: bool) -> Result<()> {
	let default = retriever_core::document(Some(config), &[], false)
		.ok()
		.and_then(|doc| address(&doc));
	let title = if default.is_some() {
		"Адрес панели статистики"
	} else {
		"Нужна включённая панель dashboard · адрес HTTP(S)"
	};
	let Some(input) = ui.input(
		title,
		default.as_deref().unwrap_or("http://127.0.0.1:9091"),
		false,
	)?
	else {
		return Ok(());
	};
	let url = endpoint(&input)?;
	let client = reqwest::Client::builder()
		.no_proxy()
		.redirect(reqwest::redirect::Policy::none())
		.timeout(Duration::from_secs(10))
		.build()?;
	let mut auth: Option<(String, String)> = None;
	let mut panel = Panel {
		page: if hub { HUB } else { 0 },
		period: 1,
		..Panel::default()
	};
	let mut due = Instant::now();
	let mut pending: Option<AbortOnDropHandle<Result<Option<Report>>>> = None;
	loop {
		if pending.as_ref().is_some_and(|p| p.is_finished()) {
			let result = ui.block_on(pending.take().unwrap())?;
			match result {
				Ok(Some(report)) => {
					let interval = report.refresh_ms.clamp(1000, 86_400_000);
					due = Instant::now() + Duration::from_millis(interval);
					panel.message = format!("Обновление каждые {} с", interval as f64 / 1000.0);
					panel.report = Some(report);
					panel.reload_rows();
				}
				Ok(None) => {
					let hint = if auth.is_some() {
						"Неверные данные · логин"
					} else {
						"Логин панели (можно оставить пустым)"
					};
					let Some(user) = ui.input(&format!("{hint} · {url}"), "", false)? else {
						return Ok(());
					};
					ensure!(!user.contains(':'), "В имени недопустимо двоеточие");
					let hint = if url.scheme() == "http" {
						"Пароль панели · передаётся по HTTP без шифрования"
					} else {
						"Пароль панели"
					};
					let Some(pw) = ui.input(&format!("{hint} · {url}"), "", true)? else {
						return Ok(());
					};
					auth = Some((user, pw));
				}
				Err(e) => {
					panel.message = format!("Ошибка обновления · {e}");
					due = Instant::now() + Duration::from_secs(5);
				}
			}
		}
		if pending.is_none() && Instant::now() >= due {
			let mut target = url.clone();
			target
				.query_pairs_mut()
				.append_pair("range", RANGES[panel.period]);
			if let Some(name) = &panel.agent {
				target.query_pairs_mut().append_pair("instance", name);
			}
			let mut req = client.get(target);
			if let Some((user, pw)) = &auth {
				req = req.basic_auth(user, Some(pw));
			}
			pending = Some(AbortOnDropHandle::new(
				ui.runtime.spawn(fetch(req, panel.agent.clone())),
			));
			panel.message = "Обновление…".into();
		}
		ui.draw(|f| panel.draw(f))?;
		let delay = if pending.is_some() {
			Duration::from_millis(100)
		} else {
			due.saturating_duration_since(Instant::now())
		};
		if let Some(k) = ui.key(Some(delay))? {
			if matches!(k.code, KeyCode::Esc | KeyCode::Char('q')) {
				return Ok(());
			}
			if panel.key(ui, k.code)? {
				pending = None;
				due = Instant::now();
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	#[test]
	fn panel_address_does_not_include_credentials() -> Result<()> {
		let yaml =
			noyalib::from_str("dashboard:\n  listen: '[::]:9091'\n  auth: {password: secret}\n")?;
		assert_eq!(address(&yaml).as_deref(), Some("http://[::1]:9091"));
		let yaml = noyalib::from_str(
			"dashboard:\n  listen: '0.0.0.0:9091'\n  tls: {mode: auto, domain: hub.example.org}\n",
		)?;
		assert_eq!(
			address(&yaml).as_deref(),
			Some("https://hub.example.org:9091")
		);
		assert_eq!(
			endpoint("https://hub.example.org/stats")?.as_str(),
			"https://hub.example.org/stats.json"
		);
		for input in [
			"ftp://host",
			"http://name:password@host",
			"http://host/?token=secret",
			"http://host/v1/control",
		] {
			assert!(endpoint(input).is_err());
		}
		Ok(())
	}

	#[test]
	fn chart_keeps_peak_and_distinguishes_gaps_from_zero() {
		let history = Series {
			range_secs: 60,
			samples: [(9000, 0), (12_000, 900), (15_000, 0), (60_000, 128)]
				.into_iter()
				.map(|(at_ms, rx_per_sec)| Sample {
					at_ms,
					rx_per_sec,
					..Sample::default()
				})
				.collect(),
		};
		assert_eq!(
			chart(&history, 60_000, 6, |s| Some(s.rx_per_sec as f64)),
			"·█   ▂"
		);
	}

	#[test]
	fn decodes_local_and_remote_dashboard_data() -> Result<()> {
		let mut raw = serde_json::to_value(Snapshot::default())?;
		raw.as_object_mut().unwrap().extend(
			json!({
				"refreshMs":5000,"historySecs":300,
				"current":Sample::default(), "version":"test", "uptimeSecs":42,
				"temporary":false, "history":{"rangeSecs":300, "stepSecs":1,"samples":[]},
				"certificates":[{"listener":"mirror","source":"ACME","daysLeft":50,"expires":null}]
			})
			.as_object()
			.unwrap()
			.clone(),
		);
		let local = Report::decode(&serde_json::to_vec(&raw)?, None)?;
		assert!(rows(&local, 4).iter().any(|r| r.contains("ACME")));
		assert!(Report::decode(&serde_json::to_vec(&raw)?, Some("branch")).is_err());
		raw["instances"] = json!([{"name":"branch","state":"offline","lastSeenSecs":30,"rx":1024,"tx":0,"errors":0,"active":0}]);
		raw["instance"] = json!("branch");
		raw["partial"] = json!(true);
		raw["arch"] = json!("x86_64");
		raw["os"] = json!("linux");
		let remote = Report::decode(&serde_json::to_vec(&raw)?, Some("branch"))?;
		assert_eq!(rows(&remote, HUB).len(), 2);
		assert_eq!(remote.agent().unwrap().state, "offline");
		let mut panel = Panel {
			agent: remote.instance.clone(),
			report: Some(remote),
			..Panel::default()
		};
		let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24))?;
		for (page, expected) in [
			(0, "Данные устарели"),
			(0, "Неполный отчёт"),
			(4, "ACME"),
			(HUB, "branch   offline"),
		] {
			panel.change_page(page);
			terminal.draw(|frame| panel.draw(frame))?;
			let text: String = terminal
				.backend()
				.buffer()
				.content()
				.iter()
				.map(|c| c.symbol())
				.collect();
			assert!(text.contains(expected), "{text}");
		}
		Ok(())
	}

	#[test]
	fn agent_before_first_report_has_no_metrics() -> Result<()> {
		let response = serde_json::to_vec(&json!({
			"refreshMs":1000,"historySecs":0, "instance":"new","current":null,
			"instances":[{"name":"new","state":"never","rx":0,"tx":0,"active":0,"errors":0}]
		}))?;
		let report = Report::decode(&response, Some("new"))?;
		assert!(report.details.is_none());
		assert!(rows(&report, 4).is_empty());
		assert!(Report::decode(&response, Some("other")).is_err());
		Ok(())
	}
}
