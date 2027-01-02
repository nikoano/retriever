use super::*;
use crate::controller::Options;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::radio::RadioGroup;
use std::path::Path;

fn vpn_supported() -> bool {
	#[cfg(target_os = "macos")]
	{
		crate::apple_vpn::supported()
	}
	#[cfg(not(target_os = "macos"))]
	{
		true
	}
}

fn split_change(prior: &Options, mode: SplitMode, apps: &str, targets: &str) -> bool {
	prior.vpn_mode != mode
		|| mode != SplitMode::All
			&& (prior.vpn_apps != apps.trim() || prior.vpn_targets != targets.trim())
}

fn selected_app(path: &Path) -> Option<String> {
	#[cfg(target_os = "linux")]
	let canonical = path.canonicalize().ok()?;
	#[cfg(target_os = "linux")]
	let path = canonical.as_path();
	#[cfg(target_os = "linux")]
	{
		use std::os::unix::fs::PermissionsExt;
		if path.metadata().ok()?.permissions().mode() & 0o111 == 0 {
			return None;
		}
	}
	let value = path.to_str()?;
	#[cfg(windows)]
	if !crate::vpn::local_exe(path) {
		return None;
	}
	#[cfg(windows)]
	let value = value.strip_prefix(r"\\?\").unwrap_or(value);
	if !path.is_absolute()
		|| !path.is_file()
		|| value.contains(['\n', '\r'])
		|| value.trim() != value
	{
		return None;
	}
	Some(value.to_owned())
}

fn lines_input(
	example: &'static str,
	value: &str,
	w: &mut Window,
	cx: &mut Context<Desktop>,
) -> Entity<TextareaState> {
	let field = cx.new(|cx| {
		TextareaState::new(w, cx)
			.rows(3)
			.placeholder(example)
			.default_value(value.to_owned())
	});
	cx.observe(&field, |_, _, cx| cx.notify()).detach();
	field
}

pub(super) struct Preferences {
	pub options: Options,
	vpn_apps: Entity<TextareaState>,
	vpn_targets: Entity<TextareaState>,
	vpn_listener: Entity<InputState>,
	vpn_routes: Entity<TextareaState>,
	adapter: Entity<InputState>,
	mirror: Entity<InputState>,
	proxy: Entity<InputState>,
}

impl Preferences {
	pub fn new(options: &Options, w: &mut Window, cx: &mut Context<Desktop>) -> Self {
		let vpn_listener = input("", &options.vpn_listener, false, w, cx);
		cx.observe(&vpn_listener, |_, _, cx| cx.notify()).detach();
		Self {
			options: options.clone(),
			vpn_listener,
			vpn_apps: lines_input(
				if cfg!(windows) {
					r"C:\Program Files\Example\app.exe"
				} else {
					"/usr/bin/firefox"
				},
				&options.vpn_apps,
				w,
				cx,
			),
			vpn_targets: lines_input(
				"example.org\n192.0.2.0/24\n2001:db8::/32",
				&options.vpn_targets,
				w,
				cx,
			),
			vpn_routes: lines_input(
				"example.org=relay\n192.0.2.0/24=backup",
				&options.vpn_routes,
				w,
				cx,
			),
			adapter: input(
				if cfg!(target_os = "linux") {
					"eth0"
				} else {
					"Wi-Fi"
				},
				&options.adapter,
				false,
				w,
				cx,
			),
			mirror: input(
				"https://mirror.example.org/retriever",
				&options.update_mirror,
				false,
				w,
				cx,
			),
			proxy: input(
				"socks5h://127.0.0.1:1080",
				&options.update_proxy,
				true,
				w,
				cx,
			),
		}
	}
	pub(super) fn vpn_pending(&self, current: &Options, cx: &App) -> bool {
		self.options.vpn != current.vpn
			|| self.options.vpn
				&& (self.vpn_listener.read(cx).value().trim() != current.vpn_listener
					|| self.vpn_routes.read(cx).value().trim() != current.vpn_routes
					|| split_change(
						current,
						self.options.vpn_mode,
						&self.vpn_apps.read(cx).value(),
						&self.vpn_targets.read(cx).value(),
					))
	}

	fn read(&self, cx: &App) -> Options {
		let vpn = self.options.vpn;
		Options {
			vpn,
			vpn_apps: self.vpn_apps.read(cx).value().trim().into(),
			vpn_targets: self.vpn_targets.read(cx).value().trim().into(),
			vpn_listener: self.vpn_listener.read(cx).value().trim().into(),
			vpn_routes: self.vpn_routes.read(cx).value().trim().into(),
			system_proxy: self.options.system_proxy && !vpn,
			system_dns: self.options.system_dns && !vpn,
			adapter: self.adapter.read(cx).value().trim().into(),
			update_mirror: self.mirror.read(cx).value().trim().into(),
			update_proxy: self.proxy.read(cx).value().trim().into(),
			..self.options.clone()
		}
	}
}

impl Desktop {
	fn preference(
		&self,
		cx: &Context<Self>,
		name: &'static str,
		selected: bool,
		set: fn(&mut Options, bool),
	) -> Div {
		row()
			.min_h(px(31.))
			.child(div().flex_1().child(name))
			.child(
				Switch::new(name)
					.accessibility_label(name)
					.checked(selected)
					.color(rgb(TEAL))
					.disabled(self.state.busy)
					.on_change(cx.listener(move |this, v: &bool, _, cx| {
						set(&mut this.preferences.options, *v);
						cx.notify();
					})),
			)
	}

	pub(super) fn save_options(&mut self, w: &mut Window, cx: &mut Context<Self>) {
		w.focus(&self.focus, cx);
		let next = self.preferences.read(cx);
		let prior = &self.state.options;
		if next.vpn
			&& next.vpn_mode != SplitMode::All
			&& next.vpn_apps.is_empty()
			&& next.vpn_targets.is_empty()
		{
			self.message = self
				.t(
					"Добавьте хотя бы одно приложение, домен или подсеть либо выберите «Всё через VPN».",
					"Add at least one app, domain or subnet, or choose Everything through VPN.",
					"请添加至少一个应用、域名或网段，或选择“全部通过 VPN”。",
				)
				.into();
			return;
		}
		if next.vpn
			&& (!prior.vpn || split_change(prior, next.vpn_mode, &next.vpn_apps, &next.vpn_targets))
		{
			let mut details = vec![
				self.vpn_mode_label(next.vpn_mode),
				self.vpn_policy(next.vpn_mode),
			];
			if next.vpn_mode != SplitMode::All {
				details.push(self.t(
					"Прямые соединения могут работать даже при потере связи с VPN-сервером.",
					"Direct connections can still work if the VPN server becomes unreachable.",
					"即使 VPN 服务器不可达，直连流量仍可能正常传输。",
				));
			}
			if !prior.vpn && cfg!(target_os = "macos") {
				details.push(self.t(
					"macOS запросит разрешения на системное расширение и VPN. Системные прокси и DNS Desktop будут выключены.",
					"Allow the system extension and VPN in macOS. Desktop system proxy and DNS options will turn off.",
					"请在 macOS 中允许系统扩展和 VPN。Desktop 将关闭系统代理和 DNS 选项。",
				));
			} else if !prior.vpn {
				details.push(self.t(
					"VPN изменит системные маршруты и DNS. Опции системного прокси и DNS Desktop будут выключены. При обрыве туннеля Kill Switch заблокирует трафик до отключения VPN или выхода из приложения.",
					"VPN changes system routes and DNS and turns off Desktop’s system proxy and DNS options. If the tunnel drops, the kill switch blocks traffic until you disconnect the VPN or quit the app.",
					"VPN 会更改系统路由和 DNS，并关闭 Desktop 的系统代理和 DNS 选项。隧道中断时，断网保护会阻断流量，直到您断开 VPN 或退出应用。",
				));
				details.push(if cfg!(windows) {
					self.t(
						"Запускайте приложение от имени администратора. Требуется wintun.dll в System32.",
						"Run as administrator. Windows requires wintun.dll in System32.",
						"请以管理员身份运行。System32 中需要有 wintun.dll。",
					)
				} else {
					self.t(
						"Для Retriever и команд ip и nft нужны права CAP_NET_ADMIN.",
						"Retriever and the ip and nft commands require CAP_NET_ADMIN.",
						"Retriever 以及 ip 和 nft 命令需要 CAP_NET_ADMIN 权限。",
					)
				});
			}
			if next.auto_connect {
				details.push(self.t(
					"При следующем запуске приложения VPN подключится автоматически.",
					"The VPN will connect automatically the next time the app starts.",
					"下次启动应用时将自动连接 VPN。",
				));
			}
			let title = if prior.vpn {
				self.t(
					"Изменить правила VPN?",
					"Change VPN rules?",
					"更改 VPN 规则？",
				)
			} else {
				self.t("Включить режим VPN?", "Enable VPN mode?", "启用 VPN 模式？")
			};
			self.ask(
				title,
				details.join("\n\n"),
				Pending::Run(Command::Options(next)),
			);
		} else if prior.system_dns != next.system_dns
			|| prior.system_proxy != next.system_proxy
			|| (next.system_dns || next.system_proxy) && prior.adapter != next.adapter
		{
			self.ask(self.t("Изменить параметры сети?","Change network settings?","更改网络设置？"),
				self.t("Изменения могут затронуть все приложения на этом компьютере. Сначала проверьте доступность локальных портов.",
					"These settings can affect all applications on this device. Check the local ports first.",
					"这些更改可能影响设备上的所有程序。请先确认本地端口可用。"),
				Pending::Run(Command::Options(next)));
		} else {
			self.send(Command::Options(next));
		}
	}

	fn quit_button(&self, cx: &Context<Self>) -> Button {
		button(
			cx,
			"quit",
			self.t("Выйти", "Quit", "退出"),
			"",
			|this, w, cx| {
				let title = this.t("Выйти из Retriever?", "Quit Retriever?", "退出 Retriever？");
				if RunState::of(&this.state) == RunState::VpnRecovery {
					w.focus(&this.focus, cx);
					this.ask(
						title,
						this.t(
							"При выходе Retriever попытается удалить правила VPN и восстановить сеть.",
							"On exit, Retriever will try to remove its VPN rules and restore the network.",
							"退出时，Retriever 会尝试移除 VPN 规则并恢复网络。",
						),
						Pending::Run(Command::Quit),
					);
				} else if this.vpn_session() {
					w.focus(&this.focus, cx);
					this.ask(
						title,
						if cfg!(target_os = "macos") {
							this.t(
								"Выход отключит VPN. Несохранённые изменения будут потеряны.",
								"Quitting disconnects the VPN. Unsaved changes will be lost.",
								"退出会断开 VPN。未保存的更改将丢失。",
							)
						} else {
							this.t(
								"Выход отключит VPN и снимет блокировку трафика. Несохранённые изменения будут потеряны.",
								"Quitting disconnects the VPN and removes the traffic block. Unsaved changes will be lost.",
								"退出会断开 VPN 并解除流量阻断。未保存的更改将丢失。",
							)
						},
						Pending::Run(Command::Quit),
					);
				} else {
					this.leave_profile(title, Command::Quit, cx);
				}
			},
		)
		.disabled(self.state.busy)
	}

	fn choose_vpn_app(&mut self, w: &mut Window, cx: &mut Context<Self>) {
		let dialog = rfd::FileDialog::new();
		#[cfg(windows)]
		let dialog = dialog.add_filter("EXE", &["exe"]);
		let Some(path) = dialog.pick_file() else {
			return;
		};
		let Some(path) = selected_app(&path) else {
			self.message = self
				.t(
					"Выберите исполняемый файл приложения с полным путём.",
					"Choose an application executable with an absolute path.",
					"请选择具有绝对路径的应用程序可执行文件。",
				)
				.into();
			return;
		};
		let field = &self.preferences.vpn_apps;
		let current = field.read(cx).value();
		let mut entries = current.trim_end().to_owned();
		if entries.lines().any(|line| {
			if cfg!(windows) {
				line.trim().eq_ignore_ascii_case(&path)
			} else {
				line.trim() == path
			}
		}) {
			self.message = self
				.t(
					"Приложение уже в списке",
					"This app is already listed",
					"此应用已在列表中",
				)
				.into();
			return;
		}
		if !entries.is_empty() {
			entries.push('\n');
		}
		entries.push_str(&path);
		field.update(cx, |f, cx| f.set_value(entries, w, cx));
	}

	fn vpn_split(&self, cx: &Context<Self>, locked: bool) -> Div {
		const MODES: [SplitMode; 3] = [SplitMode::All, SplitMode::Include, SplitMode::Exclude];
		let pref = &self.preferences;
		let mode = pref.options.vpn_mode;
		let p = self.colors;
		let radio = RadioGroup::vertical("vpn-traffic-mode")
			.flex_none()
			.children(MODES.map(|m| self.vpn_mode_label(m)))
			.selected_index(MODES.iter().position(|m| *m == mode))
			.disabled(locked)
			.on_change(cx.listener(|this, index: &usize, w, cx| {
				w.focus(&this.focus, cx);
				this.preferences.options.vpn_mode = MODES[*index];
				cx.notify();
			}));
		let panel = p
			.panel()
			.child(title(self.t(
				"Какой трафик направлять через VPN",
				"Traffic to route through the VPN",
				"选择通过 VPN 的流量",
			)))
			.child(radio)
			.child(
				div()
					.rounded(px(7.))
					.bg(rgb(p.tint))
					.p(px(12.))
					.child(self.vpn_policy(mode)),
			);
		if mode == SplitMode::All {
			return panel;
		}
		let apps = self.t("Приложения", "Applications", "应用");
		let targets = self.t("Домены и подсети", "Domains and subnets", "域名和网段");
		panel
			.child(p.note(self.t(
				"Достаточно совпадения в любом из двух списков. Заполняйте по одной строке на правило.",
				"A match in either list is sufficient. Enter one rule per line.",
				"匹配任一列表即可。每行填写一条规则。",
			)))
			.child(column().gap(px(7.))
				.child(row().child(title(apps)).child(space()).child(button(cx,"vpn-choose-app",self.t("Выбрать файл","Choose file","选择文件"),"folder-open",Self::choose_vpn_app).small().disabled(locked)))
				.child(p.note(if cfg!(windows) {
					self.t("Полный путь к локальному EXE без кавычек и аргументов.","Absolute path to a local EXE without quotes or arguments.","填写本地 EXE 的绝对路径，不加引号或参数。")
				} else {
					self.t("Полный путь к исполняемому файлу без аргументов. При выборе файла символьные ссылки раскрываются.","Absolute executable path without arguments. The file picker resolves symbolic links.","填写可执行文件的绝对路径，不加参数。选择文件时会解析符号链接。")
				}))
				.child(Textarea::new(&pref.vpn_apps).aria_label(apps).h(px(80.)).disabled(locked)))
			.child(column().gap(px(7.))
				.child(title(targets))
				.child(p.note(self.t(
					"Укажите домен без пути и порта, IP-адрес или подсеть CIDR. Домен включает поддомены.",
					"Enter a domain without a path or port, an IP address or a CIDR subnet. Domains include subdomains.",
					"请输入不含路径和端口的域名、IP 地址或 CIDR 网段。域名包含其子域名。",
				)))
				.child(Textarea::new(&pref.vpn_targets).aria_label(targets).h(px(80.)).disabled(locked)))
			.child(p.note(self.vpn_uncertain()))
	}

	fn network_settings(&self, cx: &Context<Self>) -> Div {
		let p = self.colors;
		let pref = &self.preferences;
		let o = &pref.options;
		let mut panel = p.panel().child(title(self.t(
			"Системная сеть",
			"System network",
			"系统网络",
		)));
		if !vpn_supported() {
			panel = panel.child(p.note(self.t(
				"VPN доступен в сборке для Mac с расширением Network Extension, подписанной Developer ID.",
				"VPN requires a Developer ID build for Mac with the Network Extension.",
				"VPN 需要使用 Developer ID 签名并包含网络扩展的 Mac 版本。",
			)));
		}
		if vpn_supported() || o.vpn {
			let mode = self.t("Режим VPN", "VPN mode", "VPN 模式");
			let locked = self.state.running || self.state.recovery_pending || self.state.busy;
			panel = panel.child(
				row().child(div().flex_1().child(mode)).child(
					Switch::new("vpn-mode")
						.accessibility_label(mode)
						.checked(o.vpn)
						.color(rgb(TEAL))
						.disabled(locked)
						.on_change(cx.listener(|this, v: &bool, _, cx| {
							this.preferences.options.vpn = *v;
							cx.notify();
						})),
				),
			);
			if self.state.running {
				panel = panel.child(p.note(self.t(
					"Чтобы сменить режим, сначала остановите службы.",
					"Stop the services before changing modes.",
					"切换模式前，请先停止服务。",
				)));
			}
			if o.vpn {
				let listener = self.t("Основной вход VPN", "Default VPN listener", "VPN 默认入口");
				if cfg!(target_os = "macos") {
					panel = panel.child(p.note(self.t(
						"Выберите вход с одним удалённым выходом, доступным для экспорта по ссылке. Для SSH нужны встроенный ключ и serverHostKey. Локальные службы, обновления и смена профиля по Wi-Fi приостановлены.",
						"Select a listener with one remote upstream that can be shared by link. SSH requires an inline key and serverHostKey. Local services, updates and Wi-Fi profile switching pause.",
						"请选择具有一个可通过链接导出的远程上游的入口。SSH 需要内嵌密钥和 serverHostKey。暂停本地服务、更新和 Wi-Fi 配置切换。",
					)));
				} else {
					panel = panel.child(p.note(self.t(
					"Kill Switch обязателен. Пока VPN включён, локальные порты и Telegram не запускаются, автообновления и смена профиля по Wi-Fi приостановлены.",
					"The kill switch is always on with VPN. Local ports and Telegram stay off. Automatic updates and Wi-Fi profile switching pause.",
					"启用 VPN 时强制开启断网保护，本地端口和 Telegram 不会启动，自动更新和 Wi-Fi 配置切换将暂停。",
				)));
				}
				let rules = self.t(
					"Дополнительные входы VPN",
					"Additional VPN listeners",
					"其他 VPN 入口",
				);
				let mut routing = p.panel().child(title(self.t("Маршруты VPN","VPN routes","VPN 路由")))
					.child(p.note(self.t(
						"Укажите имя входа из профиля. Если включён только один вход SOCKS5, HTTP(S) или mixed, поле можно оставить пустым. В цепочках VPN указывайте только внешние выходы, без direct даже в резерве.",
						"Enter a listener name from the profile. Leave blank for a single enabled SOCKS5, HTTP(S) or mixed listener. VPN chains require external upstreams. They cannot use direct even as a fallback.",
						"填写配置文件中的入口名称。仅启用一个 SOCKS5、HTTP(S) 或 mixed 入口时可留空。VPN 出口链仅支持外部出口，备用出口也不能使用 direct。",
					)))
					.child(row().child(div().w(px(183.)).child(listener))
						.child(div().flex_1().child(Input::new(&pref.vpn_listener).aria_label(listener).disabled(locked))));
				let mut choices = row().flex_wrap();
				for (i, l) in self.vpn_listeners().enumerate() {
					let name = l.name.clone();
					choices = choices.child(
						button(
							cx,
							("choose-vpn", i),
							l.name.clone(),
							"",
							move |this, w, cx| {
								this.preferences
									.vpn_listener
									.update(cx, |field, cx| field.set_value(name.clone(), w, cx));
							},
						)
						.small()
						.disabled(locked),
					);
				}
				if self.vpn_listeners().next().is_some() {
					routing = routing.child(choices);
				}
				if cfg!(target_os = "macos") {
					return column()
						.gap(px(14.))
						.child(panel)
						.child(routing.child(p.note(self.vpn_policy(SplitMode::All))));
				}
				routing = routing.child(div().child(rules))
					.child(p.note(self.t(
						"Необязательно, по одному правилу домен=вход или CIDR=вход на строку. Эти правила выбирают вход только для трафика VPN и не разрешают прямой выход.",
						"Optional. Enter one domain=listener or CIDR=listener per line. These rules select a listener only for VPN traffic and never grant direct access.",
						"可选。每行填写一条 域名=入口 或 CIDR=入口 规则。仅为 VPN 流量选择入口，不授予直连权限。",
					)))
					.child(Textarea::new(&pref.vpn_routes).aria_label(rules).h(px(80.)).disabled(locked))
					.child(p.note(self.t(
						"Запросы DNS идут через DoH с учётом правил по доменам. Системный DNS может скрывать имя приложения.",
						"DNS uses DoH and follows domain rules. System resolvers may hide which app made the request.",
						"DNS 通过 DoH 解析，遵循域名规则。系统解析器可能无法识别发起请求的应用。",
					)));
				return column()
					.gap(px(14.))
					.child(panel)
					.child(self.vpn_split(cx, locked))
					.child(routing);
			}
		}
		panel
			.child(self.preference(
				cx,
				self.t(
					"Использовать HTTP-прокси Retriever",
					"Use Retriever as the system HTTP proxy",
					"使用 Retriever 的 HTTP 代理",
				),
				o.system_proxy,
				|o, v| o.system_proxy = v,
			))
			.child(self.preference(
				cx,
				self.t(
					"Использовать DNS Retriever",
					"Use Retriever as the system DNS resolver",
					"使用 Retriever 的 DNS 服务",
				),
				o.system_dns,
				|o, v| o.system_dns = v,
			))
			.child(
				row()
					.child(div().w(px(183.)).child(self.t(
						"Сетевой интерфейс",
						"Network interface",
						"网络接口",
					)))
					.child(div().flex_1().child(Input::new(&pref.adapter))),
			)
	}

	pub(super) fn settings(&self, cx: &Context<Self>) -> Div {
		let p = self.colors;
		if self.vpn_session() {
			let note = if RunState::of(&self.state) == RunState::VpnRecovery {
				self.t(
					"Восстановите сеть, чтобы изменить настройки.",
					"Restore the network to change settings.",
					"请先恢复网络再更改设置。",
				)
			} else if cfg!(target_os = "macos") {
				self.t(
					"Отключите VPN, чтобы изменить настройки. Выход из приложения также отключит VPN.",
					"Disconnect the VPN to change settings. Quitting the app also disconnects the VPN.",
					"请先断开 VPN 再更改设置。退出应用也会断开 VPN。",
				)
			} else {
				self.t(
					"Отключите VPN, чтобы изменить настройки. Выход из приложения также отключит VPN и снимет блокировку трафика.",
					"Disconnect the VPN to change settings. Quitting the app also disconnects the VPN and removes the traffic block.",
					"请先断开 VPN 再更改设置。退出应用也会断开 VPN 并解除流量阻断。",
				)
			};
			return p
				.panel()
				.child(title(self.t("Режим VPN", "VPN mode", "VPN 模式")))
				.child(p.note(note))
				.child(row().child(self.quit_button(cx)));
		}
		let pref = &self.preferences;
		let o = &pref.options;
		let busy = self.state.busy;
		let mut languages = row().child(div().flex_1().child(self.t(
			"Язык интерфейса",
			"Language",
			"语言",
		)));
		for (code, label) in [("ru", "Русский"), ("en", "English"), ("zh-CN", "简体中文")]
		{
			languages = languages.child(
				button(cx, code, label, "", move |this, _, _| {
					this.preferences.options.language = code.to_owned()
				})
				.small()
				.when(
					o.language == code || o.language.is_empty() && code == "ru",
					|b| b.primary(),
				),
			);
		}
		let general = p
			.panel()
			.child(
				row()
					.child(title(self.t("Приложение", "Application", "应用程序")))
					.child(space())
					.child(
						button(
							cx,
							"undo-settings",
							self.t("Отменить", "Revert", "撤销"),
							"undo-2",
							|this, w, cx| {
								this.preferences = Preferences::new(&this.state.options, w, cx);
							},
						)
						.ghost()
						.disabled(busy),
					)
					.child(
						button(
							cx,
							"apply-settings",
							self.t("Сохранить настройки", "Save settings", "保存设置"),
							"check",
							Self::save_options,
						)
						.primary()
						.disabled(
							busy || (self.state.running || self.state.recovery_pending)
								&& o.vpn != self.state.options.vpn,
						),
					),
			)
			.child(languages)
			.child(self.preference(
				cx,
				self.t(
					"Запускать при входе в систему",
					"Launch at login",
					"登录时启动",
				),
				o.autostart,
				|o, v| o.autostart = v,
			))
			.child(self.preference(
				cx,
				self.t("Запускать свёрнутым", "Start minimized", "启动时最小化"),
				o.start_hidden,
				|o, v| o.start_hidden = v,
			))
			.child(self.preference(
				cx,
				self.t(
					"Автоматически подключать последний профиль",
					"Start the last profile automatically",
					"自动连接上次的配置",
				),
				o.auto_connect,
				|o, v| o.auto_connect = v,
			))
			.child(self.preference(
				cx,
				self.t(
					"При закрытии окна сворачивать в трей",
					"Close window to tray",
					"关闭窗口时最小化到托盘",
				),
				o.close_to_tray,
				|o, v| o.close_to_tray = v,
			));
		let network = self.network_settings(cx);
		let mut updates = p
			.panel()
			.child(
				row()
					.child(title(self.t("Обновления", "Updates", "更新")))
					.child(p.tag(env!("CARGO_PKG_VERSION"), false))
					.child(space())
					.child(
						button(
							cx,
							"check-update",
							self.t("Проверить обновления", "Check for updates", "检查更新"),
							"refresh-cw",
							|this, _, _| this.send(Command::CheckUpdates),
						)
						.disabled(busy || self.state.updating),
					),
			)
			.child(self.preference(
				cx,
				self.t(
					"Проверять при запуске и ежедневно",
					"Check on startup and daily",
					"启动时及每天检查更新",
				),
				o.check_updates,
				|o, v| o.check_updates = v,
			))
			.child(self.preference(
				cx,
				self.t(
					"Напрямую без выходов профиля",
					"Connect without profile upstreams",
					"不使用配置中的出口",
				),
				o.update_direct,
				|o, v| o.update_direct = v,
			))
			.child(self.preference(
				cx,
				self.t(
					"Зеркало GitHub Releases в Retriever",
					"Retriever mirror for GitHub Releases",
					"使用 Retriever 镜像获取 GitHub 版本",
				),
				o.retriever_mirror,
				|o, v| o.retriever_mirror = v,
			))
			.child(p.note(self.t(
				"HTTPS-зеркало. Пусто — источник из профиля или GitHub.",
				"HTTPS mirror. Leave blank for the profile source or GitHub.",
				"HTTPS 镜像地址，留空则使用配置中的来源或 GitHub。",
			)))
			.child(Input::new(&pref.mirror))
			.child(p.note(self.t(
				"Прокси имеет приоритет над маршрутом профиля. Сохраните изменения перед проверкой.",
				"A proxy overrides the profile route. Save changes before checking.",
				"代理优先于配置中的路由。请先保存再检查更新。",
			)))
			.child(Input::new(&pref.proxy));
		if let Some(version) = &self.state.available {
			let name = format!("Retriever Desktop   {version}");
			updates = updates.child(
				p.line().child(title(name.clone())).child(space()).child(
					button(
						cx,
						"download-update",
						self.t("Обновить", "Update", "更新"),
						"arrow-down",
						move |this, _, _| {
							this.ask(
								name.clone(),
								this.t(
									"Установить обновление? Сетевые подключения могут прерваться.",
									"Install the update? Active connections may be interrupted.",
									"要安装更新吗？活跃连接可能会中断。",
								),
								Pending::Run(Command::Update),
							);
						},
					)
					.primary()
					.disabled(busy || self.state.updating),
				),
			);
		}
		let panel = p
			.panel()
			.child(title(self.t("Управление", "Maintenance", "维护")))
			.child(
				row()
					.flex_wrap()
					.child(
						button(
							cx,
							"clear-cache",
							self.t("Очистить кеш", "Clear cache", "清空缓存"),
							"hard-drive",
							|this, _, _| {
								this.ask(
									this.t(
										"Очистить кеш зеркала?",
										"Clear the mirror cache?",
										"清空镜像缓存？",
									),
									this.t(
										"Сохранённые файлы придётся скачать заново.",
										"Cached files will need to be downloaded again.",
										"缓存文件需要重新下载。",
									),
									Pending::Run(Command::ClearCache),
								);
							},
						)
						.disabled(busy),
					)
					.child(
						button(
							cx,
							"reset",
							self.t("Сбросить настройки", "Reset settings", "重置设置"),
							"redo-2",
							|this, _, _| {
								this.ask(
									this.t(
										"Сбросить Retriever?",
										"Reset Retriever?",
										"重置 Retriever？",
									),
									this.t(
										"Профили, настройки, черновики и резервные копии конфигов будут удалены. Изменения в самих инструментах останутся.",
										"Profiles, settings, drafts and tool backups will be removed. Tool files will stay as they are.",
										"将删除配置文件、设置、草稿和工具备份。工具的配置文件保持不变。",
									),
									Pending::Run(Command::Reset),
								);
							},
						)
						.disabled(busy),
					)
					.child(space())
					.child(self.quit_button(cx)),
			);
		column()
			.gap(px(14.))
			.child(general)
			.child(network)
			.child(updates)
			.child(panel)
	}
}

#[cfg(test)]
mod tests {
	#[cfg(target_os = "linux")]
	use super::selected_app;
	use super::{Options, SplitMode, split_change};

	#[test]
	fn saving_split_requires_confirmation_only_for_effective_changes() {
		let mut prior = Options {
			vpn: true,
			vpn_mode: SplitMode::All,
			vpn_apps: "old".into(),
			vpn_targets: "example.org".into(),
			..Default::default()
		};
		assert!(!split_change(&prior, SplitMode::All, "hidden", ""));
		assert!(split_change(
			&prior,
			SplitMode::Include,
			"old",
			"example.org"
		));
		for mode in [SplitMode::Include, SplitMode::Exclude] {
			prior.vpn_mode = mode;
			assert!(!split_change(&prior, mode, "old", "example.org\n"));
			assert!(split_change(&prior, mode, "new", "example.org"));
			assert!(split_change(&prior, mode, "old", "new.example"));
			assert!(split_change(&prior, SplitMode::All, "old", "example.org"));
		}
		assert!(split_change(
			&prior,
			SplitMode::Include,
			"old",
			"example.org"
		));
	}

	#[cfg(target_os = "linux")]
	#[test]
	fn picker_resolves_symlinks_and_requires_an_executable() -> anyhow::Result<()> {
		let root = tempfile::tempdir()?;
		let app = std::env::current_exe()?.canonicalize()?;
		let link = root.path().join("link to app");
		std::os::unix::fs::symlink(&app, &link)?;
		assert_eq!(selected_app(&link).as_deref(), app.to_str());
		let plain = root.path().join("file");
		std::fs::write(&plain, "")?;
		assert!(selected_app(&plain).is_none());
		assert!(selected_app(root.path()).is_none());
		Ok(())
	}
}
