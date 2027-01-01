mod access;
mod clients;
mod configuration;
mod monitoring;
mod preferences;
mod tools;
mod transfer;

use crate::{
	controller::{Action as Command, Controller, State},
	wizard,
};
use configuration::Wizard;
use gpui_kit::{
	component::{
		ActiveTheme, Disableable, Icon, Sizable,
		button::{Button, ButtonVariants},
		input::{EditorState, Input, InputState},
		switch::Switch,
	},
	prelude::FluentBuilder as _,
	*,
};
use preferences::Preferences;
use retriever_core::tun::SplitMode;
use std::{sync::Arc, time::Duration};
use transfer::Transfer;

const NAVY: u32 = 0x122937;
const TEAL: u32 = 0x0f9386;
const MINT: u32 = 0x60dcbd;

#[derive(Clone, Copy)]
struct Colors {
	page: u32,
	panel: u32,
	text: u32,
	hint: u32,
	line: u32,
	accent: u32,
	tint: u32,
	error: u32,
}

impl Colors {
	fn new(cx: &App) -> Self {
		if cx.theme().is_dark() {
			Self {
				page: 0x101c25,
				panel: 0x1b2b37,
				text: 0xe9f1f3,
				hint: 0xa2b4c1,
				line: 0x304551,
				accent: MINT,
				tint: 0x163f3d,
				error: 0xff9a86,
			}
		} else {
			Self {
				page: 0xf2f6f7,
				panel: 0xffffff,
				text: 0x152f3d,
				hint: 0x546c7a,
				line: 0xdce5e9,
				accent: 0x08776c,
				tint: 0xe1f6ee,
				error: 0xb23434,
			}
		}
	}
	fn panel(self) -> Div {
		column()
			.flex_shrink_0()
			.rounded(px(11.))
			.bg(rgb(self.panel))
			.border_1()
			.border_color(rgb(self.line))
			.p(px(18.))
			.gap(px(14.))
	}
	fn note(self, label: impl Into<SharedString>) -> Div {
		div()
			.text_color(rgb(self.hint))
			.text_size(px(13.))
			.child(label.into())
	}
	fn tag(self, label: impl Into<SharedString>, active: bool) -> Div {
		div()
			.rounded(px(6.))
			.px(px(8.))
			.py(px(2.))
			.text_size(px(12.))
			.font_weight(FontWeight::MEDIUM)
			.whitespace_nowrap()
			.bg(rgb(if active { self.tint } else { self.page }))
			.text_color(rgb(if active { self.accent } else { self.hint }))
			.child(label.into())
	}
	fn line(self) -> Div {
		row()
			.min_h(px(40.))
			.border_t_1()
			.border_color(rgb(self.line))
			.pt(px(10.))
	}
}

fn column() -> Div {
	div().flex().flex_col().min_w_0()
}
fn row() -> Div {
	div().flex().items_center().min_w_0().gap(px(9.))
}
fn title(label: impl Into<SharedString>) -> Div {
	div()
		.text_size(px(16.))
		.font_weight(FontWeight::SEMIBOLD)
		.child(label.into())
}
fn space() -> Div {
	div().flex_1()
}
fn icon(name: &'static str) -> Icon {
	Icon::default().path(format!("icons/{name}.svg"))
}
fn button(
	cx: &Context<Desktop>,
	id: impl Into<ElementId>,
	name: impl Into<SharedString>,
	glyph: &'static str,
	click: impl Fn(&mut Desktop, &mut Window, &mut Context<Desktop>) + 'static,
) -> Button {
	Button::new(id)
		.label(name)
		.when(!glyph.is_empty(), |b| b.icon(icon(glyph)))
		.on_click(cx.listener(move |this, _, w, cx| {
			this.message.clear();
			click(this, w, cx);
			cx.notify();
		}))
}
fn tool(
	cx: &Context<Desktop>,
	id: impl Into<ElementId>,
	name: &'static str,
	glyph: &'static str,
	click: impl Fn(&mut Desktop, &mut Window, &mut Context<Desktop>) + 'static,
) -> Button {
	Button::new(id)
		.icon(icon(glyph))
		.ghost()
		.small()
		.tooltip(name)
		.accessibility_label(name)
		.on_click(cx.listener(move |this, _, w, cx| {
			this.message.clear();
			click(this, w, cx);
			cx.notify();
		}))
}
fn input(
	placeholder: impl Into<SharedString>,
	value: &str,
	secret: bool,
	w: &mut Window,
	cx: &mut Context<Desktop>,
) -> Entity<InputState> {
	cx.new(|cx| {
		InputState::new(w, cx)
			.placeholder(placeholder)
			.masked(secret)
			.default_value(value.to_owned())
	})
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
	Clients,
	Home,
	Stats,
	Profiles,
	Setup,
	Yaml,
	Logs,
	Tools,
	Settings,
}

const PAGES: [(Page, &str); 9] = [
	(Page::Home, "layout-dashboard"),
	(Page::Stats, "chart-pie"),
	(Page::Profiles, "folder"),
	(Page::Setup, "settings-2"),
	(Page::Yaml, "file-text"),
	(Page::Tools, "settings-2"),
	(Page::Clients, "inbox"),
	(Page::Logs, "square-terminal"),
	(Page::Settings, "settings"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RunState {
	Stopped,
	Running,
	VpnReady,
	VpnActive,
	VpnBlocked,
	VpnRecovery,
	RestoreNetwork,
}

impl RunState {
	fn of(state: &State) -> Self {
		if state.vpn_blocked && !state.running {
			Self::VpnRecovery
		} else if state.recovery_pending && !state.running {
			Self::RestoreNetwork
		} else if state.vpn_blocked {
			Self::VpnBlocked
		} else if state.vpn_active {
			Self::VpnActive
		} else if state.running {
			Self::Running
		} else if state.options.vpn {
			Self::VpnReady
		} else {
			Self::Stopped
		}
	}

	fn vpn_session(self) -> bool {
		matches!(self, Self::VpnActive | Self::VpnBlocked | Self::VpnRecovery)
	}

	fn starting(self) -> bool {
		matches!(self, Self::Stopped | Self::VpnReady)
	}

	fn can_start(state: &State, pending_vpn: bool) -> bool {
		Self::of(state).starting() && !state.busy && !state.yaml.is_empty() && !pending_vpn
	}
}

enum Pending {
	Clients,
	Template(usize, bool),
	Run(Command),
	Share(usize),
	WebLink(access::Link),
	Import,
	Export,
	Discard,
	Build,
	Trust(String, u16, String),
}

struct Question {
	heading: String,
	explanation: String,
	action: Pending,
}

// В том числе при автоматическом выборе профиля по SSID. Черновики не уходят в файл.
#[derive(Default)]
struct Drafts(std::collections::BTreeMap<String, zeroize::Zeroizing<String>>);

impl Drafts {
	fn switch(
		&mut self,
		old: &State,
		next: &State,
		edited: &str,
	) -> Option<zeroize::Zeroizing<String>> {
		if old.reset != next.reset {
			self.0.clear();
			return None;
		}
		self.0.retain(|name, _| next.profiles.contains(name));
		if edited != old.yaml && next.profiles.contains(&old.profile) {
			self.0.insert(
				old.profile.clone(),
				zeroize::Zeroizing::new(edited.to_owned()),
			);
		}
		self.0.remove(&next.profile)
	}
}

pub struct Desktop {
	clients: clients::Panel,
	drafts: Drafts,
	controller: Controller,
	state: Arc<State>,
	colors: Colors,
	logo: Arc<Image>,
	page: Page,
	focus: FocusHandle,
	editor: Entity<EditorState>,
	name: Entity<InputState>,
	transfer: Transfer,
	web: Option<usize>,
	wifi: Entity<InputState>,
	wizard: Option<Wizard>,
	preferences: Preferences,
	question: Option<Question>,
	message: String,
	period: u64,
	session_page: usize,
	chart: usize,
}

impl Desktop {
	pub fn new(controller: Controller, w: &mut Window, cx: &mut Context<Self>) -> Self {
		let state = controller.snapshot();
		let page = if state.yaml.is_empty() && RunState::of(&state).starting() {
			Page::Setup
		} else {
			Page::Home
		};
		let focus = cx.focus_handle();
		w.focus(&focus, cx);
		cx.observe_window_activation(w, |this, w, cx| {
			if !w.is_window_active() && this.transfer.showing() {
				this.transfer.hide(cx);
				cx.notify();
			}
		})
		.detach();
		let view = Self {
			clients: clients::Panel::new(&state, w, cx),
			drafts: Drafts::default(),
			page,
			focus,
			controller,
			colors: Colors::new(cx),
			logo: Arc::new(Image::from_bytes(
				ImageFormat::Svg,
				include_bytes!("../assets/retriever.svg").to_vec(),
			)),
			editor: Self::editor(&state.yaml, w, cx),
			wifi: input("SSID", &state.wifi, false, w, cx),
			name: input("", "", false, w, cx),
			transfer: Transfer::new(w, cx),
			web: None,
			preferences: Preferences::new(&state.options, w, cx),
			state,
			wizard: None,
			question: None,
			message: String::new(),
			period: 300,
			session_page: 0,
			chart: 0,
		};
		cx.spawn_in(w, async move |view, cx| {
			loop {
				cx.background_executor()
					.timer(Duration::from_millis(250))
					.await;
				if cx
					.update(|w, cx| view.update(cx, |this, cx| this.refresh(w, cx)))
					.ok()
					.and_then(Result::ok)
					.is_none()
				{
					break;
				}
			}
		})
		.detach();
		view
	}

	fn refresh(&mut self, w: &mut Window, cx: &mut Context<Self>) {
		let next = self.controller.snapshot();
		// Временный отзыв из терминала или бота не меняет ревизию профиля.
		self.hide_stale_link(cx);
		if Arc::ptr_eq(&next, &self.state) {
			return;
		}
		if next.options_reset != self.state.options_reset {
			self.clients = clients::Panel::new(&next, w, cx);
		} else if self.state.clients.hub.is_some() && next.clients.hub.is_none() {
			self.clients.clear_hub(&next, w, cx);
		}
		let switched = next.profile != self.state.profile;
		let changed = next.revision != self.state.revision;
		if switched || changed {
			self.session_page = 0;
			self.web = None;
			self.question = None;
			self.transfer.hide(cx);
			if switched || next.reset != self.state.reset {
				let draft = self
					.drafts
					.switch(&self.state, &next, &self.editor.read(cx).value());
				let text = draft.as_ref().map(|d| d.as_str()).unwrap_or(&next.yaml);
				self.editor = Self::editor(text, w, cx);
				self.wizard = None;
				self.name = input("", "", false, w, cx);
				self.transfer = Transfer::new(w, cx);
				self.message.clear();
				self.page = if draft.is_some() {
					self.message = self
						.t(
							"Восстановлен черновик YAML из памяти",
							"Restored your unsaved YAML draft",
							"已恢复内存中的 YAML 草稿",
						)
						.into();
					Page::Yaml
				} else if next.yaml.is_empty() {
					Page::Setup
				} else {
					Page::Home
				};
			} else if self.state.yaml != next.yaml && !self.dirty(cx) {
				self.editor = Self::editor(&next.yaml, w, cx);
			}
		}
		let mode = RunState::of(&next);
		if mode != RunState::of(&self.state)
			&& (mode.vpn_session() || mode == RunState::RestoreNetwork)
		{
			self.question = None;
			self.transfer.hide(cx);
			self.transfer = Transfer::new(w, cx);
			self.web = None;
			self.message.clear();
			self.page = Page::Home;
			w.focus(&self.focus, cx);
		}
		if self.state.preview.is_some() && next.preview.is_none() {
			self.transfer = Transfer::new(w, cx);
		}
		if next.wifi_changed(&self.state) {
			self.wifi = input("SSID", &next.wifi, false, w, cx);
		}
		if next.options_changed(&self.state) {
			self.preferences = Preferences::new(&next.options, w, cx);
		}
		if !Arc::ptr_eq(&self.state.clients, &next.clients) {
			self.clients.invalidate();
		}
		self.state = next;
		cx.notify();
	}

	fn t(&self, ru: &'static str, en: &'static str, zh: &'static str) -> &'static str {
		match self.preferences.options.language.as_str() {
			"en" => en,
			"zh-CN" => zh,
			_ => ru,
		}
	}
	fn label(&self, page: Page) -> &'static str {
		match page {
			Page::Home => self.t("Обзор", "Overview", "概览"),
			Page::Stats => self.t("Статистика", "Statistics", "统计"),
			Page::Profiles => self.t("Профили", "Profiles", "配置文件"),
			Page::Setup => self.t("Мастер", "Setup", "设置向导"),
			Page::Yaml => self.t("Редактор YAML", "YAML editor", "YAML 编辑器"),
			Page::Clients => self.t("Окружение", "Dev tools", "开发工具"),
			Page::Tools => self.t("Инструменты", "Tools", "工具"),
			Page::Logs => self.t("Журнал", "Activity log", "日志"),
			Page::Settings => self.t("Настройки", "Settings", "设置"),
		}
	}
	fn vpn_session(&self) -> bool {
		RunState::of(&self.state).vpn_session()
	}

	fn vpn_mode_label(&self, mode: SplitMode) -> &'static str {
		match mode {
			SplitMode::All => self.t("Всё через VPN", "Everything through VPN", "全部通过 VPN"),
			SplitMode::Include => self.t(
				"Только выбранное через VPN",
				"Only selected traffic through VPN",
				"仅所选流量通过 VPN",
			),
			SplitMode::Exclude => self.t(
				"Всё кроме выбранного через VPN",
				"Everything except selected traffic through VPN",
				"除所选流量外，全部通过 VPN",
			),
		}
	}

	fn vpn_policy(&self, mode: SplitMode) -> &'static str {
		match mode {
			SplitMode::All if cfg!(target_os = "macos") => self.t(
				"Полный туннель с системными исключениями macOS. После отключения VPN трафик может идти напрямую. Отдельного Kill Switch нет.",
				"Full tunnel with macOS system exceptions. Traffic may go directly after disconnection. No separate kill switch.",
				"全隧道保留 macOS 系统例外。VPN 断开后流量可能直连。没有独立的断网保护。",
			),
			SplitMode::All => self.t(
				"Все приложения используют VPN. Прямой выход для них закрыт.",
				"All applications use the VPN. Direct access is blocked.",
				"所有应用均通过 VPN 连接，禁止直连。",
			),
			SplitMode::Include => self.t(
				"VPN действует при совпадении приложения, домена или IP. Собственный DoH приложения может скрыть домен. Без совпадения трафик пойдёт напрямую с вашего обычного IP.",
				"The VPN applies when an app, domain or IP matches. An app’s own DoH can hide the domain. Unmatched traffic goes directly from your regular IP address.",
				"应用、域名或 IP 匹配时通过 VPN。应用自带的 DoH 可能隐藏域名。未匹配的流量将使用您的常规 IP 地址直连。",
			),
			SplitMode::Exclude => self.t(
				"Напрямую с вашего обычного IP пойдёт трафик выбранных приложений и обращения к указанным доменам или подсетям. Остальной трафик пойдёт через VPN.",
				"Selected apps and connections to the listed domains or subnets go directly from your regular IP address. All other traffic uses the VPN.",
				"所选应用的流量以及发往所列域名或网段的流量使用您的常规 IP 地址直连。其他流量通过 VPN。",
			),
		}
	}

	fn vpn_uncertain(&self) -> &'static str {
		self.t(
			"Если задан список приложений, запросы к системному DNS туннеля идут через VPN, пока не сработало правило домена. Неизвестное приложение по умолчанию использует VPN. При конфликте доменов на одном IP подключение блокируется.",
			"With app rules, unidentified apps and requests to the system DNS on the tunnel use the VPN unless a target rule matches. Conflicting domain rules on one IP block the connection.",
			"启用应用规则时，无法识别的应用和隧道内的系统 DNS 查询默认走 VPN，除非匹配目标规则。同一 IP 上的域名规则冲突时，将阻止连接。",
		)
	}

	fn vpn_listeners(&self) -> impl Iterator<Item = &crate::controller::Listener> {
		self.state.listeners.iter().filter(|l| {
			l.enabled && matches!(l.kind.as_str(), "socks5" | "mixed" | "http" | "https")
		})
	}

	fn go(&mut self, page: Page, w: &mut Window, cx: &mut Context<Self>) {
		if self.vpn_session() && !matches!(page, Page::Home | Page::Logs | Page::Settings) {
			return;
		}
		if self.page == Page::Profiles && page != Page::Profiles {
			self.cancel_transfer(w, cx);
		}
		self.web = None;
		if self.page == Page::Clients || page == Page::Clients {
			self.clients.invalidate();
		}
		self.page = page;
		self.message.clear();
		w.focus(&self.focus, cx);
		cx.notify();
	}
	fn send(&mut self, action: Command) {
		self.message.clear();
		self.controller.send_from(&self.state, action);
	}
	fn ask(&mut self, heading: impl Into<String>, explanation: impl Into<String>, action: Pending) {
		self.question = Some(Question {
			heading: heading.into(),
			explanation: explanation.into(),
			action,
		});
	}
	fn confirm(&mut self, w: &mut Window, cx: &mut Context<Self>) {
		let Some(question) = self.question.take() else {
			return;
		};
		match question.action {
			Pending::Clients => self.apply_client(),
			Pending::Template(index, save) => self.export_template(index, save, cx),
			Pending::Run(action) => self.send(action),
			Pending::Share(index) => self.show_share(index, w, cx),
			Pending::WebLink(key) => self.web_link(key, w, cx),
			Pending::Export => self.export_yaml(),
			Pending::Import => self.import_yaml(w, cx),
			Pending::Discard => self.editor = Self::editor(&self.state.yaml, w, cx),
			Pending::Build => self.build(w, cx),
			Pending::Trust(host, port, key) => self.trust(&host, port, key, w, cx),
		}
	}

	fn key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
		let key = e.keystroke.key.as_str();
		if self.transfer.showing() {
			if key == "escape" {
				self.transfer.hide(cx);
				cx.notify();
			}
			return;
		}
		if self.question.is_some() {
			if key == "escape" {
				self.question = None;
				cx.notify();
			}
			return;
		}
		if !(e.keystroke.modifiers.control || e.keystroke.modifiers.platform) || self.state.busy {
			return;
		}
		match key {
			"s" if self.page == Page::Yaml => self.save(cx),
			"o" if !self.vpn_session() => self.open_file(w, cx),
			_ => {
				let Some((page, _)) = key
					.parse::<usize>()
					.ok()
					.and_then(|n| n.checked_sub(1))
					.and_then(|i| PAGES.get(i))
				else {
					return;
				};
				self.go(*page, w, cx);
			}
		}
		cx.stop_propagation();
		cx.notify();
	}

	fn sidebar(&self, cx: &Context<Self>) -> Div {
		let mode = RunState::of(&self.state);
		let mut nav = column()
			.w(px(196.))
			.h_full()
			.flex_shrink_0()
			.px(px(13.))
			.py(px(20.))
			.gap(px(5.))
			.bg(rgb(NAVY))
			.text_color(rgb(0xc9d8e1))
			.child(
				row()
					.pl(px(4.))
					.mb(px(19.))
					.child(img(self.logo.clone()).size(px(38.)))
					.child(
						column()
							.child(
								div()
									.text_size(px(19.))
									.text_color(rgb(0xffffff))
									.font_weight(FontWeight::BOLD)
									.child("Retriever"),
							)
							.child(
								div()
									.text_color(rgb(0x99b3c2))
									.text_size(px(12.))
									.child(format!("Desktop   {}", env!("CARGO_PKG_VERSION"))),
							),
					),
			)
			.child(
				column()
					.id("current-profile")
					.when(!mode.vpn_session(), |p| p.role(Role::Button))
					.aria_label(self.state.profile.clone())
					.gap(px(1.))
					.bg(rgb(0x1e394a))
					.rounded(px(8.))
					.px(px(12.))
					.py(px(9.))
					.mb(px(15.))
					.when(!mode.vpn_session(), |p| {
						p.cursor_pointer()
							.hover(|s| s.bg(rgb(0x264758)))
							.on_click(cx.listener(|this, _, w, cx| this.go(Page::Profiles, w, cx)))
					})
					.child(
						div()
							.text_size(px(12.))
							.text_color(rgb(0xabbdc9))
							.child(self.t("Профиль", "Profile", "配置")),
					)
					.child(
						row()
							.child(
								div()
									.flex_1()
									.truncate()
									.text_color(rgb(0xffffff))
									.font_weight(FontWeight::SEMIBOLD)
									.child(self.state.profile.clone()),
							)
							.when(!mode.vpn_session(), |r| {
								r.child(icon("chevrons-up-down").size(px(15.)))
							}),
					),
			);
		for (i, (page, glyph)) in PAGES.iter().copied().enumerate() {
			if mode.vpn_session() && !matches!(page, Page::Home | Page::Logs | Page::Settings) {
				continue;
			}
			if page == Page::Settings {
				nav = nav.child(space());
			}
			let active = page == self.page;
			nav = nav.child(
				row()
					.id(("page", i))
					.role(Role::Button)
					.aria_label(self.label(page))
					.aria_selected(active)
					.w_full()
					.h(px(39.))
					.px(px(12.))
					.gap(px(11.))
					.rounded(px(7.))
					.cursor_pointer()
					.when(active, |s| {
						s.bg(rgb(0x205249))
							.text_color(rgb(0xddfff5))
							.font_weight(FontWeight::SEMIBOLD)
					})
					.when(!active, |s| s.hover(|h| h.bg(rgb(0x1d3c4c))))
					.on_click(cx.listener(move |this, _, w, cx| this.go(page, w, cx)))
					.child(icon(glyph).size(px(17.)).text_color(rgb(if active {
						MINT
					} else {
						0x9db8c8
					})))
					.child(self.label(page))
					.when(page == Page::Yaml && self.dirty(cx), |s| {
						s.child(space())
							.child(div().size(px(6.)).rounded_full().bg(rgb(0xffbf5b)))
					}),
			);
		}
		nav.child(
			row()
				.px(px(12.))
				.mt(px(12.))
				.pt(px(15.))
				.border_t_1()
				.border_color(rgb(0x315062))
				.child(div().size(px(8.)).rounded_full().bg(rgb(match mode {
					RunState::VpnBlocked | RunState::VpnRecovery | RunState::RestoreNetwork => {
						0xffbf5b
					}
					RunState::Running | RunState::VpnActive => MINT,
					_ => 0x8298a7,
				})))
				.child(self.status_label()),
		)
	}
	fn status_label(&self) -> &'static str {
		if self.state.busy {
			return self.t("Подождите…", "Working…", "处理中…");
		}
		match RunState::of(&self.state) {
			RunState::VpnActive => self.t("VPN включён", "VPN enabled", "VPN 已开启"),
			RunState::VpnBlocked => self.t("Блокировка сети", "Traffic blocked", "流量已阻断"),
			RunState::VpnReady => self.t("VPN отключён", "VPN disconnected", "VPN 未连接"),
			RunState::VpnRecovery | RunState::RestoreNetwork => {
				self.t("Проверьте сеть", "Check network", "请检查网络")
			}
			RunState::Running => self.t("Работает", "Running", "运行中"),
			RunState::Stopped => self.t("Остановлен", "Stopped", "已停止"),
		}
	}
	pub(crate) fn can_start(&self, state: &State, cx: &App) -> bool {
		self.state.revision == state.revision
			&& RunState::can_start(state, self.preferences.vpn_pending(&state.options, cx))
	}

	fn toolbar(&self, cx: &Context<Self>) -> Div {
		let p = self.colors;
		let state = &self.state;
		let mut bar = row()
			.flex_shrink_0()
			.h(px(70.))
			.px(px(24.))
			.bg(rgb(p.panel))
			.border_b_1()
			.border_color(rgb(p.line))
			.child(title(self.label(self.page)).text_size(px(21.)))
			.child(space());
		let mode = RunState::of(state);
		if state.available.is_some()
			&& self.page != Page::Settings
			&& !mode.vpn_session()
			&& !state.recovery_pending
		{
			bar = bar.child(
				button(
					cx,
					"available",
					self.t("Обновление", "Update available", "有更新"),
					"arrow-up",
					|this, w, cx| this.go(Page::Settings, w, cx),
				)
				.ghost(),
			);
		}
		let (id, label, glyph) = match mode {
			RunState::VpnRecovery | RunState::RestoreNetwork => (
				"retry-network",
				self.t("Восстановить сеть", "Restore network", "恢复网络"),
				"refresh-cw",
			),
			RunState::VpnActive | RunState::VpnBlocked => (
				"stop",
				self.t("Отключить VPN", "Disconnect VPN", "断开 VPN"),
				"square",
			),
			RunState::Running => (
				"stop",
				self.t("Остановить всё", "Stop all", "全部停止"),
				"square",
			),
			RunState::VpnReady => (
				"start",
				self.t("Запустить VPN", "Start VPN", "启动 VPN"),
				"play",
			),
			RunState::Stopped => ("start", self.t("Запустить", "Start", "启动"), "play"),
		};
		let pending_mode = mode.starting() && self.preferences.vpn_pending(&state.options, cx);
		bar.child(
			button(cx, id, label, glyph, move |this, _, _| {
				this.send(if mode.starting() {
					Command::Start
				} else {
					Command::Stop
				})
			})
			.when(mode.starting(), |b| b.primary())
			.when(pending_mode, |b| {
				b.tooltip(self.t(
					"Сохраните или отмените изменения VPN в настройках",
					"Save or revert VPN changes in Settings",
					"请在设置中保存或撤销 VPN 更改",
				))
			})
			.disabled(if mode.starting() {
				!RunState::can_start(state, pending_mode)
			} else {
				state.busy
			}),
		)
	}

	fn network_warning(&self) -> Div {
		let p = self.colors;
		let text = if RunState::of(&self.state) == RunState::VpnBlocked {
			self.t(
				"VPN прерван. Kill Switch продолжает блокировать трафик. Нажмите «Отключить VPN», чтобы восстановить сеть.",
				"VPN interrupted. The kill switch is still blocking traffic. Click Disconnect VPN to restore the network.",
				"VPN 已中断，断网保护仍在阻断流量。点击“断开 VPN”即可恢复网络。",
			)
		} else if self.state.vpn_blocked {
			self.t(
				"После сбоя VPN проверьте сеть. Нажмите «Восстановить сеть», чтобы убрать правила Retriever.",
				"Check your network after the VPN interruption. Click Restore network to remove Retriever’s rules.",
				"VPN 异常中断后，请检查网络。点击“恢复网络”可移除 Retriever 的规则。",
			)
		} else {
			self.t(
				"Настройки сети не восстановлены. Нажмите «Восстановить сеть», чтобы вернуть прежние маршруты и DNS.",
				"Network recovery is pending. Click Restore network to restore the previous routes and DNS settings.",
				"网络设置尚未还原。点击“恢复网络”可还原之前的路由和 DNS 设置。",
			)
		};
		row()
			.flex_shrink_0()
			.px(px(24.))
			.py(px(10.))
			.bg(rgb(p.panel))
			.text_color(rgb(p.error))
			.child(icon("circle-alert").size(px(17.)))
			.child(
				column().flex_1().child(
					div()
						.w_full()
						.id("network-warning")
						.role(Role::Alert)
						.aria_label(text)
						.child(text),
				),
			)
	}

	fn temporary(&self, cx: &Context<Self>) -> Div {
		let p = self.colors;
		row()
			.bg(rgb(p.tint))
			.text_color(rgb(p.accent))
			.px(px(24.))
			.py(px(8.))
			.child(icon("circle-alert").size(px(16.)))
			.child(div().flex_1().child(self.t(
				"Действует временная конфигурация",
				"Temporary configuration active",
				"正在使用临时配置",
			)))
			.child(
				button(
					cx,
					"restore",
					self.t("Вернуть", "Restore", "还原"),
					"undo-2",
					|this, _, _| this.send(Command::Restore),
				)
				.disabled(self.state.busy),
			)
			.child(
				button(
					cx,
					"keep",
					self.t("Сохранить", "Keep", "保存"),
					"check",
					|this, _, _| {
						this.ask(
							this.t(
								"Сохранить настройки?",
								"Keep configuration?",
								"保存设置吗？",
							),
							this.t(
								"Временная конфигурация будет сохранена как новый профиль.",
								"The temporary configuration will be saved as a new profile.",
								"临时配置将另存为新的配置文件。",
							),
							Pending::Run(Command::Keep),
						);
					},
				)
				.disabled(self.state.busy),
			)
	}
}

impl Render for Desktop {
	fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
		self.colors = Colors::new(cx);
		let p = self.colors;
		let mut root = div()
			.id("retriever")
			.size_full()
			.flex()
			.track_focus(&self.focus)
			.text_size(px(14.))
			.line_height(px(20.))
			.bg(rgb(p.page))
			.text_color(rgb(p.text))
			.capture_key_down(cx.listener(Self::key));
		if let Some(qr) = self.shared_connection(cx) {
			return root.items_center().justify_center().child(qr);
		}
		if let Some(q) = &self.question {
			return root.items_center().justify_center().child(
				p.panel()
					.w(px(460.))
					.p(px(25.))
					.gap(px(18.))
					.child(title(q.heading.clone()).text_size(px(19.)))
					.child(q.explanation.clone())
					.child(
						row()
							.justify_end()
							.child(button(
								cx,
								"cancel",
								self.t("Отмена", "Cancel", "取消"),
								"",
								|this, w, cx| {
									this.question = None;
									w.focus(&this.focus, cx)
								},
							))
							.child(
								button(
									cx,
									"confirm",
									self.t("Подтвердить", "Confirm", "确认"),
									"check",
									Self::confirm,
								)
								.primary()
								.disabled(self.state.busy),
							),
					),
			);
		}
		let body = match self.page {
			Page::Home => self.home(cx),
			Page::Stats => self.stats(cx),
			Page::Profiles => self.profiles(cx),
			Page::Setup => self.setup(cx),
			Page::Yaml => self.yaml(w, cx),
			Page::Tools => self.tools(cx),
			Page::Clients => self.clients(w, cx),
			Page::Logs => self.logs(cx),
			Page::Settings => self.settings(cx),
		};
		let mut main = column().flex_1().min_h_0().child(self.toolbar(cx));
		if matches!(
			RunState::of(&self.state),
			RunState::VpnBlocked | RunState::VpnRecovery | RunState::RestoreNetwork
		) {
			main = main.child(self.network_warning());
		} else if self.state.temporary {
			main = main.child(self.temporary(cx));
		}
		let vpn_changed = self.page == Page::Settings
			&& !self.state.running
			&& !self.state.recovery_pending
			&& self.preferences.vpn_pending(&self.state.options, cx);
		let status = if !self.message.is_empty() {
			self.message.as_str()
		} else if vpn_changed && !self.state.error {
			self.t(
				"Изменения VPN не сохранены",
				"Unsaved VPN changes",
				"VPN 设置尚未保存",
			)
		} else {
			self.web_status(&self.state.status)
		};
		let recovery_notice = RunState::of(&self.state) == RunState::VpnRecovery
			&& status == crate::controller::VPN_RECOVERY_NOTICE;
		if !status.is_empty() && !recovery_notice {
			let failed = self.message.is_empty() && self.state.error;
			let status = status.chars().take(360).collect::<String>();
			main = main.child(
				row()
					.px(px(24.))
					.py(px(8.))
					.bg(rgb(p.panel))
					.text_size(px(13.))
					.text_color(rgb(if failed { p.error } else { p.hint }))
					.child(icon(if failed { "circle-alert" } else { "info" }).size(px(15.)))
					.child(
						column().flex_1().child(
							div()
								.w_full()
								.id("status")
								.role(if failed { Role::Alert } else { Role::Status })
								.aria_label(status.clone())
								.child(status),
						),
					)
					.when(vpn_changed, |r| {
						r.child(
							button(
								cx,
								"save-vpn",
								self.t("Сохранить", "Save", "保存"),
								"check",
								Self::save_options,
							)
							.small()
							.primary()
							.disabled(self.state.busy)
							.tooltip(self.t(
								"Сохранить все настройки",
								"Save all settings",
								"保存所有设置",
							)),
						)
					}),
			);
		}
		main = main.child(
			div()
				.id(("body", self.page as usize))
				.flex_1()
				.min_h_0()
				.overflow_y_scroll()
				.child(column().p(px(22.)).gap(px(16.)).child(body)),
		);
		root = root.child(self.sidebar(cx)).child(main);
		root
	}
}

#[cfg(test)]
mod tests {
	use super::{Drafts, RunState, State};

	#[test]
	fn tray_and_toolbar_start_only_with_saved_vpn_policy() {
		let mut state = State {
			yaml: "profile".into(),
			..Default::default()
		};
		for vpn in [true, false] {
			state.options.vpn = vpn;
			assert!(RunState::can_start(&state, false));
			assert!(!RunState::can_start(&state, true));
		}
		state.busy = true;
		assert!(!RunState::can_start(&state, false));
		state.busy = false;
		state.recovery_pending = true;
		assert!(!RunState::can_start(&state, false));
	}

	#[test]
	fn recovery_and_disconnect_never_require_a_profile() {
		let mut s = State::default();
		assert_eq!(RunState::of(&s), RunState::Stopped);
		s.options.vpn = true;
		assert_eq!(RunState::of(&s), RunState::VpnReady);
		s.recovery_pending = true;
		assert_eq!(RunState::of(&s), RunState::RestoreNetwork);
		assert!(!RunState::of(&s).starting());
		s.vpn_blocked = true;
		s.options.vpn = false;
		assert_eq!(RunState::of(&s), RunState::VpnRecovery);
		assert!(RunState::of(&s).vpn_session());
		assert!(!RunState::of(&s).starting());
		s.options.vpn = true;
		s.running = true;
		assert_eq!(RunState::of(&s), RunState::VpnBlocked);
		assert!(RunState::of(&s).vpn_session());
		assert!(!RunState::of(&s).starting());
		s.recovery_pending = false;
		s.vpn_blocked = false;
		s.vpn_active = true;
		assert_eq!(RunState::of(&s), RunState::VpnActive);
		assert!(!RunState::of(&s).starting());
		s.vpn_active = false;
		s.options.vpn = false;
		assert_eq!(RunState::of(&s), RunState::Running);
	}

	#[test]
	fn profile_switch_restores_unsaved_text_but_reset_and_deletion_discard_it() {
		let profile = |name: &str| State {
			profile: name.into(),
			profiles: vec!["home".into(), "office".into()],
			yaml: format!("saved-{name}"),
			..Default::default()
		};
		let (home, office) = (profile("home"), profile("office"));
		let mut drafts = Drafts::default();
		assert!(drafts.switch(&home, &office, "dirty").is_none());
		assert_eq!(
			drafts
				.switch(&office, &home, "saved-office")
				.unwrap()
				.as_str(),
			"dirty"
		);
		drafts.switch(&home, &office, "private");
		let mut reset = profile("home");
		reset.reset = 1;
		assert!(drafts.switch(&office, &reset, "draft").is_none());
		let mut deleted = profile("office");
		deleted.profiles.remove(0);
		drafts.switch(&home, &deleted, "private");
		assert!(drafts.switch(&deleted, &home, "saved-office").is_none());
	}
}
