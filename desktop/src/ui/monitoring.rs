use super::*;
use crate::controller::Listener;
use gpui_kit::component::chart::AreaChart;
use retriever_core::engine::{Sample, SshView};

const BLUE: u32 = 0x4888da;

pub(super) fn bytes(count: u64) -> String {
	let mut n = count as f64;
	for unit in ["B", "KiB", "MiB", "GiB", "TiB"] {
		if n < 1024.0 || unit == "TiB" {
			return if n < 10. && unit != "B" {
				format!("{n:.1} {unit}")
			} else {
				format!("{n:.0} {unit}")
			};
		}
		n /= 1024.;
	}
	unreachable!()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Metric {
	Traffic,
	Active,
	Cpu,
	Memory,
}
impl Metric {
	fn value(self, n: f64) -> String {
		match self {
			Self::Traffic => format!("{}/s", bytes(n as u64)),
			Self::Active => format!("{n:.0}"),
			Self::Cpu => format!("{n:.1}%"),
			Self::Memory => bytes(n as u64),
		}
	}
}

struct PointValue {
	time: String,
	first: f64,
	second: f64,
}

fn elapsed(secs: u64) -> String {
	format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
}

fn latency(us: u64) -> String {
	if us == 0 {
		"—".into()
	} else {
		format!("{:.1} ms", us as f64 / 1000.)
	}
}

fn points(history: &[Sample], metric: Metric) -> Vec<PointValue> {
	let end = history.last().map_or(0, |p| p.at_ms / 1000);
	let hours = history
		.first()
		.is_some_and(|p| end.saturating_sub(p.at_ms / 1000) >= 3600);
	history
		.iter()
		.filter_map(|s| {
			let first = match metric {
				Metric::Traffic => s.rx_per_sec as f64,
				Metric::Active => s.active as f64,
				Metric::Cpu => s.cpu_percent?,
				Metric::Memory => s.rss_bytes? as f64,
			};
			let ago = end.saturating_sub(s.at_ms / 1000);
			Some(PointValue {
				time: if hours {
					format!("−{}", elapsed(ago))
				} else {
					format!("−{}:{:02}", ago / 60, ago % 60)
				},
				first,
				second: if metric == Metric::Traffic {
					s.tx_per_sec as f64
				} else {
					0.
				},
			})
		})
		.collect()
}

impl Desktop {
	fn headline(&self) -> Div {
		let p = self.colors;
		let sample = self.state.history.current();
		let totals = &self.state.stats.totals;
		let errors = totals.errors;
		let mut line = row();
		for (icon_name, label, value, tone) in [
			(
				"arrow-down",
				self.t("Входящий", "Download", "下载"),
				Metric::Traffic.value(sample.rx_per_sec as f64),
				p.accent,
			),
			(
				"arrow-up",
				self.t("Исходящий", "Upload", "上传"),
				Metric::Traffic.value(sample.tx_per_sec as f64),
				BLUE,
			),
			(
				"network",
				self.t("Соединения", "Active", "活跃连接"),
				totals.active.to_string(),
				p.text,
			),
			(
				"circle-alert",
				self.t("Ошибки", "Errors", "错误"),
				errors.to_string(),
				if errors > 0 { p.error } else { p.text },
			),
		] {
			line = line.child(
				p.panel()
					.p(px(14.))
					.flex_1()
					.gap(px(8.))
					.child(
						row()
							.child(icon(icon_name).size(px(16.)).text_color(rgb(tone)))
							.child(p.note(label)),
					)
					.child(title(value).text_size(px(21.)).text_color(rgb(tone))),
			);
		}
		line
	}

	fn listener(&self, i: usize, l: &Listener, cx: &Context<Self>) -> Div {
		let p = self.colors;
		let addr = l.https_address().unwrap_or_else(|| l.listen.clone());
		let name = l.name.clone();
		let mut entry = p
			.line()
			.child(
				column()
					.flex_1()
					.child(
						div()
							.truncate()
							.font_weight(FontWeight::SEMIBOLD)
							.child(l.name.clone()),
					)
					.child(p.note(l.kind.to_uppercase())),
			)
			.child(
				row()
					.w(px(208.))
					.gap(px(3.))
					.child(
						column()
							.flex_1()
							.child(div().truncate().child(addr.clone()))
							.when(addr != l.listen, |col| {
								col.child(p.note(l.listen.clone()).truncate())
							}),
					)
					.child(tool(
						cx,
						("copy", i),
						self.t("Копировать адрес", "Copy address", "复制地址"),
						"copy",
						move |this, _, cx| {
							cx.write_to_clipboard(ClipboardItem::new_string(addr.clone()));
							this.message = this
								.t("Адрес скопирован", "Address copied", "地址已复制")
								.into();
						},
					)),
			)
			.child(
				column()
					.flex_1()
					.child(div().truncate().child(if l.via.is_empty() {
						"—".to_string()
					} else {
						l.via.join(" → ")
					}))
					.child(
						p.note(format!("↓ {}   ↑ {}", bytes(l.rx), bytes(l.tx)))
							.truncate(),
					),
			);
		if self.page == Page::Home {
			entry = entry.child(
				Switch::new(("toggle", i))
					.checked(l.enabled)
					.accessibility_label(name.clone())
					.disabled(self.state.busy || self.state.temporary || self.state.options.vpn)
					.color(rgb(TEAL))
					.on_change(cx.listener(move |this, _, _, cx| {
						this.send(Command::Toggle(name.clone()));
						cx.notify();
					})),
			);
		} else {
			entry = entry.child(
				column()
					.items_end()
					.child(format!("{} / {}", l.active, l.total))
					.child(
						p.note(format!(
							"{} {}",
							self.t("Ошибки", "Errors", "错误"),
							l.errors
						))
						.when(l.errors > 0, |s| s.text_color(rgb(p.error))),
					),
			);
		}
		entry
	}

	fn routes(&self, cx: &Context<Self>) -> Div {
		let p = self.colors;
		let summary = self.page == Page::Home;
		let n = self.state.listeners.len();
		let mut head = row()
			.child(title(self.t("Входы", "Listeners", "入口")))
			.child(p.tag(n.to_string(), false))
			.child(space());
		if summary {
			head = head.child(
				button(
					cx,
					"add",
					self.t("Добавить", "Add listener", "添加入口"),
					"plus",
					|this, w, cx| {
						this.wizard = None;
						this.go(Page::Setup, w, cx);
					},
				)
				.small(),
			);
		} else {
			head = head.child(p.note(self.t("Активных / всего", "Active / total", "活跃 / 总计")));
		}
		let mut inputs = p.panel().child(head);
		if n == 0 {
			inputs = inputs.child(p.note(self.t(
				"Локальные порты не настроены",
				"No local ports configured",
				"尚未配置本地端口",
			)));
		}
		for (i, l) in self.state.listeners.iter().enumerate() {
			inputs = inputs.child(self.listener(i, l, cx));
		}
		let mut exits = p.panel().child(
			row()
				.child(title(self.t("Выходы", "Upstreams", "出口")))
				.child(p.tag(self.state.stats.upstreams.len().to_string(), false))
				.child(space())
				.child(
					button(
						cx,
						"doctor",
						self.t("Диагностика", "Run doctor", "诊断"),
						"network",
						|this, w, cx| {
							this.send(Command::Doctor);
							this.go(Page::Logs, w, cx);
						},
					)
					.small()
					.disabled(self.state.busy),
				),
		);
		for (i, e) in self.state.stats.upstreams.iter().enumerate() {
			let (ok, label) = match e.status.as_str() {
				"ok" => (true, self.t("Доступен", "Available", "可用")),
				"error" => (false, self.t("Ошибка", "Error", "错误")),
				"backoff" => (false, self.t("Пауза", "Retrying", "重试中")),
				_ => (false, self.t("Простой", "Idle", "空闲")),
			};
			let ssh = e.kind.eq_ignore_ascii_case("ssh");
			let mut line = p
				.line()
				.child(
					column()
						.flex_1()
						.child(
							div()
								.truncate()
								.font_weight(FontWeight::SEMIBOLD)
								.child(e.name.clone()),
						)
						.child(p.note(e.kind.to_uppercase())),
				)
				.child(
					column()
						.flex_1()
						.child(format!(
							"↓ {}   ↑ {}",
							bytes(e.traffic.rx),
							bytes(e.traffic.tx)
						))
						.child(p.note(format!(
							"{} {}",
							self.t("Ошибки", "Errors", "错误"),
							e.traffic.errors
						))),
				)
				.child(
					p.tag(label, ok)
						.when(e.status == "error", |s| s.text_color(rgb(p.error))),
				);
			if !summary {
				line = line.child(
					column()
						.items_end()
						.child(format!("{} / {}", e.traffic.active, e.traffic.total))
						.child(p.note(self.t(
							"Активных / попыток",
							"Active / attempts",
							"活跃 / 尝试",
						))),
				);
			}
			if ssh {
				let latency = latency(e.ssh.as_ref().map_or(0, |s| s.rtt_us));
				let info = format!(
					"{} {}   ·   {} {}",
					self.t("Сессий", "Sessions", "会话"),
					e.ssh.as_ref().map_or(0, |s| s.connections),
					self.t("Каналов", "Channels", "通道"),
					e.ssh.as_ref().map_or(0, |s| s.channels)
				);
				let name = e.name.clone();
				line = line
					.when(summary, |line| {
						line.child(
							column()
								.items_end()
								.w(px(175.))
								.child(latency)
								.child(p.note(info)),
						)
					})
					.child(
						tool(
							cx,
							("ssh", i),
							self.t("Переподключить", "Reconnect", "重新连接"),
							"rotate-cw",
							move |this, _, _| {
								this.ask(
									format!(
										"{} · {name}",
										this.t(
											"Переподключить SSH?",
											"Reconnect SSH?",
											"重新连接 SSH？"
										)
									),
									this.t(
										"Активные соединения могут прерваться.",
										"Active connections may be interrupted.",
										"活跃连接可能会中断。",
									),
									Pending::Run(Command::Reconnect(i)),
								);
							},
						)
						.disabled(self.state.busy || !self.state.running),
					);
			}
			exits = exits.child(line);
		}
		column()
			.gap(px(14.))
			.child(inputs)
			.when(!self.state.stats.upstreams.is_empty(), |c| c.child(exits))
	}

	fn vpn_overview(&self, cx: &Context<Self>) -> Div {
		let p = self.colors;
		let o = &self.state.options;
		let listener = if o.vpn_listener.is_empty() {
			let mut candidates = self.vpn_listeners();
			let first = candidates.next();
			first.filter(|_| candidates.next().is_none())
		} else {
			self.vpn_listeners().find(|l| l.name == o.vpn_listener)
		};
		let name = listener.map_or_else(
			|| {
				if o.vpn_listener.is_empty() {
					self.t("Автовыбор", "Automatic", "自动选择").to_owned()
				} else {
					o.vpn_listener.clone()
				}
			},
			|l| l.name.clone(),
		);
		let mut panel = p.panel().child(
			row()
				.child(title(self.t(
					"Системный VPN",
					"System-wide VPN",
					"全局 VPN",
				)))
				.child(space())
				.child(
					p.tag(self.status_label(), self.state.vpn_active)
						.when(self.state.vpn_blocked, |tag| tag.text_color(rgb(p.error))),
				),
		);
		let mut scope = column()
			.bg(rgb(p.tint))
			.rounded(px(7.))
			.p(px(12.))
			.gap(px(6.))
			.child(title(self.vpn_mode_label(o.vpn_mode)))
			.child(self.vpn_policy(o.vpn_mode));
		if o.vpn_mode != SplitMode::All {
			for (label, list) in [
				(self.t("Приложения", "Applications", "应用"), &o.vpn_apps),
				(
					self.t("Домены и подсети", "Domains and subnets", "域名和网段"),
					&o.vpn_targets,
				),
			] {
				let entries = list
					.lines()
					.map(str::trim)
					.filter(|s| !s.is_empty())
					.collect::<Vec<_>>();
				if !entries.is_empty() {
					scope = scope.child(
						row()
							.child(div().child(format!("{label} · {}", entries.len())))
							.child(div().flex_1().truncate().child(entries.join(", "))),
					);
				}
			}
			scope = scope.child(p.note(self.vpn_uncertain()));
		}
		panel = panel.child(scope).child(
			row()
				.child(div().child(self.t(
					"Основной вход VPN",
					"Default VPN listener",
					"VPN 默认入口",
				)))
				.child(div().flex_1().truncate().child(name))
				.when_some(listener, |line, l| {
					line.child(p.note(l.via.join(" → ")).truncate())
				}),
		);
		if !o.vpn_routes.trim().is_empty() {
			panel = panel.child(
				column()
					.gap(px(4.))
					.child(p.note(self.t(
						"Дополнительные входы VPN",
						"Additional VPN listeners",
						"其他 VPN 入口",
					)))
					.child(o.vpn_routes.clone()),
			);
		}
		if cfg!(target_os = "macos") {
			panel = panel.child(p.note(self.t(
				"Системный DNS туннеля использует DoH через выбранный выход.",
				"Tunnel DNS uses DoH through the selected upstream.",
				"隧道 DNS 通过所选上游使用 DoH。",
			)));
		} else {
			panel = panel.child(p.note(self.t(
			"DNS использует DoH с учётом правил по доменам. При обрыве туннеля Kill Switch блокирует трафик до отключения VPN или выхода из приложения.",
			"DNS uses DoH and follows domain rules. If the tunnel drops, the kill switch blocks traffic until you disconnect the VPN or quit the app.",
			"DNS 通过 DoH 解析，遵循域名规则。隧道中断时，断网保护会阻断流量，直到您断开 VPN 或退出应用。",
		)));
		}
		if self.vpn_session() {
			return panel
				.when(!cfg!(target_os = "macos"), |pnl| pnl.child(row().child(p.tag(self.t("Kill Switch включён", "Kill switch on", "断网保护已开启"), true))))
				.child(p.note(self.t(
					"Локальные порты и Telegram не запущены. Чтобы сменить профиль, открыть инструменты или изменить настройки, отключите VPN.",
					"Local ports and Telegram are off. Disconnect the VPN to switch profiles, use tools or change settings.",
					"本地端口和 Telegram 未启动。请先断开 VPN 再切换配置文件、使用工具或更改设置。",
				)))
				.child(row().child(button(
					cx,
					"vpn-log",
					self.t("Открыть журнал", "Open activity log", "打开日志"),
					"square-terminal",
					|this, w, cx| this.go(Page::Logs, w, cx),
				)));
		}
		if listener.is_none() {
			panel = panel.child(div().text_color(rgb(p.error)).child(self.t(
				"Укажите в настройках включённый вход SOCKS5, HTTP(S) или mixed из текущего профиля.",
				"In Settings, choose an enabled SOCKS5, HTTP(S) or mixed listener from this profile.",
				"请在设置中选择当前配置中已启用的 SOCKS5、HTTP(S) 或 mixed 入口。",
			)));
		}
		panel.child(row().child(button(
			cx,
			"vpn-settings",
			self.t("Настройки VPN", "VPN settings", "VPN 设置"),
			"settings",
			|this, w, cx| this.go(Page::Settings, w, cx),
		)))
	}

	pub(super) fn home(&self, cx: &Context<Self>) -> Div {
		if RunState::of(&self.state) == RunState::VpnRecovery {
			return self.colors.panel()
				.child(title(self.t("Восстановление после сбоя VPN", "VPN recovery", "VPN 恢复")))
				.child(self.colors.note(self.t(
					"Для восстановления прежних настроек профиль не нужен. Если восстановление не удаётся, проверьте журнал и права доступа к сети.",
					"No profile is needed to restore the previous network settings. If recovery fails, check the activity log and network permissions.",
					"恢复之前的网络设置不需要配置文件。如果无法恢复，请查看日志和网络权限。",
				)))
				.child(row().child(button(cx,"vpn-recovery-log",self.t("Открыть журнал","Open activity log","打开日志"),"square-terminal",|this,w,cx|this.go(Page::Logs,w,cx))));
		}
		if self.state.yaml.is_empty() && !self.state.running {
			return self
				.colors
				.panel()
				.child(title(self.t(
					"Профиль пока пуст",
					"Empty profile",
					"配置文件为空",
				)))
				.child(self.colors.note(self.t(
					"Выберите сценарий или откройте конфигурацию из файла.",
					"Choose a setup or open a configuration file.",
					"请选择方案或打开配置文件。",
				)))
				.child(
					row()
						.child(
							button(
								cx,
								"setup",
								self.t("Перейти к мастеру", "Open setup", "设置向导"),
								"arrow-right",
								|this, w, cx| this.go(Page::Setup, w, cx),
							)
							.primary(),
						)
						.child(button(
							cx,
							"open",
							self.t("Импорт YAML", "Import YAML", "导入 YAML"),
							"folder-open",
							Self::open_file,
						)),
				);
		}
		if self.state.options.vpn || self.vpn_session() {
			return self.vpn_overview(cx);
		}
		column()
			.gap(px(15.))
			.child(self.headline())
			.child(self.routes(cx))
	}

	pub(super) fn stats(&self, cx: &Context<Self>) -> Div {
		let p = self.colors;
		let metrics = [
			(self.t("Трафик", "Traffic", "流量"), Metric::Traffic),
			(self.t("Соединения", "Connections", "连接"), Metric::Active),
			("CPU", Metric::Cpu),
			("RSS", Metric::Memory),
		];
		let mut controls = row().flex_wrap();
		for (i, (label, _)) in metrics.iter().copied().enumerate() {
			controls = controls.child(
				button(cx, ("metric", i), label, "", move |this, _, _| {
					this.chart = i
				})
				.small()
				.ghost()
				.when(i == self.chart, |b| b.primary()),
			);
		}
		controls = controls.child(space());
		for (i, (seconds, label)) in [
			(60, self.t("1 мин", "1m", "1 分钟")),
			(300, self.t("5 мин", "5m", "5 分钟")),
			(3600, self.t("1 ч", "1h", "1 小时")),
			(86400, self.t("24 ч", "24h", "24 小时")),
		]
		.into_iter()
		.enumerate()
		{
			controls = controls.child(
				button(cx, ("range", i), label, "", move |this, _, _| {
					this.period = seconds
				})
				.small()
				.ghost()
				.when(seconds == self.period, |b| b.primary()),
			);
		}
		let (label, metric) = metrics[self.chart];
		let data = points(&self.state.history.samples(self.period), metric);
		let totals = &self.state.stats.totals;
		let current = self.state.history.current();
		let mut panel = p.panel().child(controls).child(
			row()
				.flex_wrap()
				.child(p.note(format!(
					"{}   ↓ {}   ↑ {}",
					self.t("Всего", "Total", "总计"),
					bytes(totals.rx),
					bytes(totals.tx)
				)))
				.child(p.note(format!(
					"·   {} {}",
					self.t("Подключений", "Connections", "连接"),
					totals.total
				)))
				.child(space())
				.child(p.note(format!(
						"CPU  {}    RSS  {}",
						current
							.cpu_percent
							.map_or_else(|| "—".into(), |n| Metric::Cpu.value(n)),
						current.rss_bytes.map_or_else(|| "—".into(), bytes)
					))),
		);

		if data.len() < 2 {
			panel = panel.child(
				p.note(self.t(
					"Для графика нужно два замера.",
					"Waiting for two samples.",
					"正在等待两次采样。",
				))
				.py(px(20.)),
			);
		} else {
			let peak = data
				.iter()
				.fold(1_f64, |max, d| max.max(d.first).max(d.second));
			let last = data.last().unwrap();
			let down = self.t("Приём", "Download", "接收");
			let up = self.t("Передача", "Upload", "发送");
			let traffic = metric == Metric::Traffic;
			let mut legend = row().child(p.tag(
				format!(
					"{}   {}",
					if traffic { down } else { label },
					metric.value(last.first)
				),
				true,
			));
			if traffic {
				legend = legend.child(
					p.tag(format!("{}   {}", up, metric.value(last.second)), false)
						.text_color(rgb(BLUE)),
				);
			}
			let mut plot = AreaChart::new(data)
				.id(("chart", self.chart))
				.accessibility_label(label)
				.appear(false)
				.x(|d| d.time.clone())
				.x_tick_count(5)
				.grid(true)
				.y_axis(true)
				.y_domain(0., peak)
				.y_tick_count(4)
				.y_tick_format(move |n| metric.value(n))
				.y(|d| d.first)
				.name(if traffic { down } else { label })
				.stroke(rgb(TEAL))
				.fill(rgba(0x0f938626))
				.linear()
				.tooltip_value(move |_, _, n| metric.value(n).into());
			if traffic {
				plot = plot
					.y(|d| d.second)
					.name(up)
					.stroke(rgb(BLUE))
					.fill(rgba(0x4888da1c))
					.linear();
			}
			panel = panel
				.child(legend)
				.child(div().w_full().h(px(205.)).child(plot));
		}
		column()
			.gap(px(15.))
			.child(self.headline())
			.child(panel)
			.child(self.routes(cx))
			.when(self.state.running, |body| body.child(self.details(cx)))
	}

	fn pool(&self, name: &str, ssh: &SshView) -> Div {
		let p = self.colors;
		let mut block = p.panel().child(
			row()
				.child(title(self.t("Пул SSH", "SSH pool", "SSH 连接池")))
				.child(p.tag(name.to_owned(), true)),
		);
		let fields = [
			(
				self.t("Сессии", "Sessions", "会话"),
				format!("{} / {}", ssh.connections, ssh.max_connections),
			),
			(
				self.t("Установка", "Handshakes", "握手中"),
				ssh.handshakes.to_string(),
			),
			(
				self.t("Каналы", "Channels", "通道"),
				ssh.channels.to_string(),
			),
			(self.t("Очередь", "Queued", "排队"), ssh.queued.to_string()),
			("RTT", latency(ssh.rtt_us)),
			(
				self.t("Открытие канала", "Channel open", "通道建立"),
				latency(ssh.open_us),
			),
			(
				self.t("Обрывы", "Disconnects", "断开次数"),
				ssh.disconnects.to_string(),
			),
			(
				self.t("Сбои", "Failures", "失败次数"),
				ssh.failures.to_string(),
			),
		];
		for group in fields.chunks(4) {
			let mut line = p.line();
			for (label, value) in group {
				line = line.child(column().flex_1().child(p.note(*label)).child(value.clone()));
			}
			block = block.child(line);
		}
		block
	}

	fn details(&self, cx: &Context<Self>) -> Div {
		const PAGE: usize = 12;
		let p = self.colors;
		let stats = &self.state.stats;
		let mut body = column().gap(px(15.));
		let pools = stats
			.upstreams
			.iter()
			.filter_map(|u| Some((u.name.as_str(), u.ssh.as_ref()?)));
		let mut count = 0;
		for (name, ssh) in pools.clone() {
			body = body.child(self.pool(name, ssh));
			count += ssh.sessions.len();
		}
		if count > 0 {
			let last = (count - 1) / PAGE;
			let page = self.session_page.min(last);
			let mut head = row()
				.child(title(self.t("Сессии SSH", "SSH sessions", "SSH 会话")))
				.child(p.tag(count.to_string(), false))
				.child(space());
			if last > 0 {
				head = head
					.child(
						button(
							cx,
							"sessions-prev",
							self.t("Назад", "Previous", "上一页"),
							"",
							move |this, _, _| this.session_page = page.saturating_sub(1),
						)
						.small()
						.disabled(page == 0),
					)
					.child(p.note(format!("{} / {}", page + 1, last + 1)))
					.child(
						button(
							cx,
							"sessions-next",
							self.t("Далее", "Next", "下一页"),
							"",
							move |this, _, _| this.session_page = page + 1,
						)
						.small()
						.disabled(page == last),
					);
			}
			let header = row()
				.child(
					p.note(self.t("Выход / ID", "Upstream / ID", "出口 / ID"))
						.flex_1(),
				)
				.child(
					p.note(self.t("Время / каналы", "Age / channels", "时长 / 通道"))
						.flex_1(),
				)
				.child(
					p.note(self.t("Приём / передача", "Received / sent", "接收 / 发送"))
						.flex_1(),
				)
				.child(
					p.note(self.t("RTT / открытие", "RTT / open", "RTT / 建立"))
						.flex_1(),
				);
			let mut sessions = p.panel().child(head).child(header);
			for (name, s) in pools
				.flat_map(|(name, ssh)| ssh.sessions.iter().map(move |s| (name, s)))
				.skip(page * PAGE)
				.take(PAGE)
			{
				sessions = sessions.child(
					p.line()
						.child(
							column()
								.flex_1()
								.child(div().truncate().child(name.to_owned()))
								.child(p.note(format!("#{}", s.id))),
						)
						.child(
							column()
								.flex_1()
								.child(elapsed(s.age_secs))
								.child(p.note(s.channels.to_string())),
						)
						.child(
							column()
								.flex_1()
								.child(bytes(s.rx))
								.child(p.note(bytes(s.tx))),
						)
						.child(
							column()
								.flex_1()
								.child(latency(s.rtt_us))
								.child(p.note(latency(s.open_us))),
						),
				);
			}
			body = body.child(sessions);
		}
		if !self.state.certificates.is_empty() {
			let mut panel = p.panel().child(title(self.t(
				"Сертификаты TLS",
				"TLS certificates",
				"TLS 证书",
			)));
			for cert in &self.state.certificates {
				let remaining = match cert.days_left {
					None => self.t("Недоступен", "Unavailable", "不可用").into(),
					Some(days) if days < 0 => self.t("Истёк", "Expired", "已过期").into(),
					Some(days) => format!(
						"{}  {}",
						self.t("Осталось дней", "Days left", "剩余天数"),
						days
					),
				};
				panel = panel.child(
					p.line()
						.child(
							column()
								.flex_1()
								.child(div().truncate().child(cert.listener.clone()))
								.child(p.note(cert.source)),
						)
						.child(
							column()
								.flex_1()
								.child(cert.expires.clone().unwrap_or_else(|| "—".into()))
								.child(p.note(self.t(
									"До (UTC)",
									"Expires (UTC)",
									"到期时间 (UTC)",
								))),
						)
						.child(
							p.tag(remaining, false)
								.when(cert.days_left.is_none_or(|days| days < 7), |tag| {
									tag.text_color(rgb(p.error))
								}),
						),
				);
			}
			body = body.child(panel);
		}
		let card = |heading: &'static str, lines: &[(&'static str, String)]| {
			let mut card = p.panel().flex_1().gap(px(10.)).child(title(heading));
			for (label, value) in lines {
				card = card.child(
					row()
						.flex_wrap()
						.child(p.note(*label))
						.child(space())
						.child(value.clone()),
				);
			}
			card
		};
		let dns = &stats.dns;
		let udp = &stats.udp;
		let cache = self.t("Кеш зеркала", "Mirror cache", "镜像缓存");
		body.child(
			row()
				.items_start()
				.child(card(
					"SmartDNS",
					&[
						(
							self.t("Запросы", "Queries", "查询"),
							dns.requests.to_string(),
						),
						(
							self.t("Через прокси", "Proxied", "代理解析"),
							dns.proxied.to_string(),
						),
						("SERVFAIL", dns.errors.to_string()),
					],
				))
				.child(card(
					"SOCKS5 · UDP",
					&[
						(
							self.t("Ассоциации", "Associations", "关联"),
							udp.active.to_string(),
						),
						(
							self.t("Датаграммы ↓ / ↑", "Packets ↓ / ↑", "数据报 ↓ / ↑"),
							format!("{} / {}", udp.packets_in, udp.packets_out),
						),
						(self.t("Получено", "Received", "接收"), bytes(udp.rx)),
						(self.t("Отправлено", "Sent", "发送"), bytes(udp.tx)),
					],
				))
				.child(if let Some(c) = &stats.cache {
					card(
						cache,
						&[
							(self.t("Файлы", "Files", "文件"), c.files.to_string()),
							(self.t("Занято", "Storage", "已用空间"), bytes(c.bytes)),
							(
								self.t("Записывается", "Writes", "写入中"),
								c.pending.to_string(),
							),
							(self.t("Попадания", "Hits", "命中"), c.hits.to_string()),
							(self.t("Промахи", "Misses", "未命中"), c.misses.to_string()),
						],
					)
				} else {
					card(
						cache,
						&[(
							self.t("Состояние", "State", "状态"),
							self.t("Выключен", "Disabled", "已关闭").into(),
						)],
					)
				}),
		)
	}

	pub(super) fn logs(&self, cx: &Context<Self>) -> Div {
		let p = self.colors;
		let mut panel = p.panel().child(
			row()
				.child(
					button(
						cx,
						"diagnose",
						self.t("Диагностика", "Run doctor", "诊断"),
						"network",
						|this, _, _| this.send(Command::Doctor),
					)
					.disabled(self.state.busy || self.state.yaml.is_empty() || self.vpn_session()),
				)
				.child(space())
				.child(
					button(
						cx,
						"copy-log",
						self.t("Копировать", "Copy", "复制"),
						"copy",
						|this, _, cx| {
							cx.write_to_clipboard(ClipboardItem::new_string(
								this.state.logs.join("\n"),
							));
							this.message = this
								.t("Журнал скопирован", "Log copied", "日志已复制")
								.into();
						},
					)
					.disabled(self.state.logs.is_empty()),
				)
				.child(
					button(
						cx,
						"clear-log",
						self.t("Очистить", "Clear", "清空"),
						"",
						|this, _, _| this.send(Command::ClearLog),
					)
					.disabled(self.state.logs.is_empty()),
				),
		);
		if self.state.logs.is_empty() {
			panel = panel.child(p.note(self.t(
				"Здесь появятся события и результаты диагностики.",
				"Activity and diagnostics appear here.",
				"事件和诊断结果将在此显示。",
			)));
		}
		for (i, line) in self.state.logs.iter().rev().enumerate() {
			panel = panel.child(
				p.line().child(
					div()
						.text_size(px(13.))
						.id(("log", i))
						.role(Role::Label)
						.aria_label(line.clone())
						.child(line.clone()),
				),
			);
		}
		panel
	}
}

#[cfg(test)]
mod tests {
	use super::{Metric, Sample, points};
	#[test]
	fn chart_uses_elapsed_time_and_distinguishes_missing_readings_from_zero() {
		let history = [0, 300, 3600, 86100].map(|i| Sample {
			at_ms: i * 1000,
			rx_per_sec: i,
			tx_per_sec: 2 * i,
			active: i,
			rss_bytes: Some(i),
			..Default::default()
		});
		let traffic = points(&history, Metric::Traffic);
		assert_eq!(traffic[0].time, "−23:55:00");
		assert_eq!(traffic[2].time, "−22:55:00");
		assert_eq!((traffic[3].first, traffic[3].second), (86100., 172200.));
		assert_eq!(points(&history[..2], Metric::Active)[0].time, "−5:00");
		assert_eq!(points(&history, Metric::Memory)[0].first, 0.);
		assert!(points(&history, Metric::Cpu).is_empty());
		assert!(points(&[], Metric::Memory).is_empty());
	}
}
