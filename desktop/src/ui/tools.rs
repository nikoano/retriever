use super::*;
use crate::controller::Listener;
use std::net::SocketAddr;

pub(super) fn protocols(kind: &str) -> impl Iterator<Item = &str> {
	let mixed = kind == "mixed";
	std::iter::once(if mixed { "http" } else { kind }).chain(mixed.then_some("socks5"))
}

pub(super) fn local(kind: &str, entry: &Listener) -> Option<(String, &'static [&'static str])> {
	let mut addr = entry.listen.parse::<SocketAddr>().ok()?;
	if addr.ip().is_unspecified() {
		addr.set_ip(if addr.is_ipv4() {
			[127, 0, 0, 1].into()
		} else {
			std::net::Ipv6Addr::LOCALHOST.into()
		});
	}
	match kind {
		"socks5" => Some((format!("socks5h://{addr}"), &["ALL_PROXY"])),
		"http" | "https" => {
			let host = entry.https_address().unwrap_or_else(|| addr.to_string());
			Some((format!("{kind}://{host}"), &["HTTP_PROXY", "HTTPS_PROXY"]))
		}
		_ => None,
	}
}

fn code_snippets(uri: &str, keys: &[&str]) -> Vec<(&'static str, String)> {
	vec![
		(
			"sh",
			keys.iter()
				.map(|k| format!("export {k}='{uri}'"))
				.collect::<Vec<_>>()
				.join("\n"),
		),
		(
			"PowerShell",
			keys.iter()
				.map(|k| format!("$env:{k} = '{uri}'"))
				.collect::<Vec<_>>()
				.join("\n"),
		),
		("Git", format!("git -c http.proxy={uri} fetch")),
		("curl", format!("curl --proxy {uri} https://example.org/")),
	]
}
fn mirror_snippets(base: &str) -> Vec<(&'static str, String)> {
	let url = base.trim_end_matches('/');
	let host = url.split_once("://").map_or(url, |p| p.1);
	vec![
		("Docker", format!("docker login {host}")),
		("npm", format!("registry={url}/npm/")),
		("pip", format!("[global]\nindex-url = {url}/pypi/simple/")),
		(
			"Gradle",
			format!("repositories {{ maven {{ url = uri(\"{url}/maven/\") }} }}"),
		),
		(
			"Maven",
			format!(
				"<mirror><id>retriever</id><mirrorOf>central</mirrorOf><url>{url}/maven/</url></mirror>"
			),
		),
	]
}
impl Desktop {
	fn snippets(&self, idx: usize, items: Vec<(&'static str, String)>, cx: &Context<Self>) -> Div {
		let mut line = row().flex_wrap();
		for (i, (name, snippet)) in items.into_iter().enumerate() {
			line = line.child(
				button(
					cx,
					("snippet", idx * 10 + i),
					name,
					"copy",
					move |this, _, cx| {
						cx.write_to_clipboard(ClipboardItem::new_string(snippet.clone()));
						this.message = this
							.t(
								"Скопировано в буфер обмена",
								"Copied to clipboard",
								"已复制",
							)
							.into();
					},
				)
				.small(),
			);
		}
		line
	}

	pub(super) fn tools(&self, cx: &Context<Self>) -> Div {
		let p = self.colors;
		let mut clients=p.panel().child(title(self.t("Настройка приложений","Application settings","应用设置"))).child(p.note(self.t(
			"Нажмите на название, чтобы скопировать пример без паролей. Переменные окружения работают в приложениях, которые их поддерживают.",
			"Click a name to copy a sample without credentials. Proxy variables require application support.",
			"点击名称可复制不含密码的示例。应用必须支持代理环境变量。")));
		let entries = self
			.state
			.listeners
			.iter()
			.flat_map(|entry| protocols(&entry.kind).map(move |kind| (entry, kind)));
		for (i, (entry, kind)) in entries.enumerate() {
			if let Some((uri, keys)) = local(kind, entry) {
				let label = format!("{} · {uri}", entry.name);
				let examples = code_snippets(&uri, keys);
				clients = clients
					.child(
						row().child(label).child(space()).child(
							button(
								cx,
								("launch", i),
								self.t("Запустить программу", "Launch application", "运行程序"),
								"play",
								move |this, _, _| {
									let Some(path) = rfd::FileDialog::new().pick_file() else {
										return;
									};
									let mut process = std::process::Command::new(&path);
									if let Some(parent) = path.parent() {
										process.current_dir(parent);
									}
									for key in keys {
										process.env(key, &uri);
										process.env(key.to_ascii_lowercase(), &uri);
									}
									match process.spawn() {
										Ok(mut child) => {
											std::thread::spawn(move || child.wait());
											this.message = this
												.t(
													"Процесс запущен",
													"Process started",
													"进程已启动",
												)
												.into();
										}
										Err(e) => this.message = e.to_string(),
									}
								},
							)
							.small()
							.disabled(!entry.enabled || !self.state.running),
						),
					)
					.child(self.snippets(i, examples, cx));
			} else if entry.kind == "mirror"
				&& let Some(base) = &self.state.mirror
			{
				clients = clients
					.child(format!("{} · {base}", entry.name))
					.child(self.snippets(i, mirror_snippets(base), cx));
			}
		}
		let mut probe=p.panel().child(title(self.t("Внешний IP","External IP","出口 IP"))).child(p.note(self.t(
			"По кнопке Retriever запросит адрес через выбранный выход у api64.ipify.org и измерит время ответа.",
			"Click to contact api64.ipify.org via this upstream and measure the response time.",
			"点击按钮后通过指定出口访问 api64.ipify.org 并测量响应时间。")));
		let mut checks = row().flex_wrap();
		for (i, u) in self.state.stats.upstreams.iter().enumerate() {
			checks = checks.child(
				button(
					cx,
					("external", i),
					u.name.clone(),
					"globe",
					move |this, _, _| this.send(Command::Address(i)),
				)
				.small()
				.disabled(!self.state.running || self.state.busy),
			);
		}
		probe = probe.child(checks);
		let wifi=p.panel().child(title(self.t("Профиль для Wi-Fi","Wi-Fi profile","Wi-Fi 配置文件")))
			.child(p.note(self.t("При подключении к этой сети выбирать текущий профиль. Оставьте поле пустым, чтобы убрать привязку. Имя сети можно подделать.",
				"Select this profile on this network. Clear to disable. Network names can be spoofed.","连接到该网络时选择当前配置。清空即可取消。网络名称可伪造。")))
			.child(row().child(div().flex_1().child(Input::new(&self.wifi))).child(button(cx,"wifi",self.t("Сохранить","Save","保存"),"check",|this,_,cx|{
				this.send(Command::Wifi(this.wifi.read(cx).value().to_string()));
			}).disabled(self.state.busy)));
		column()
			.gap(px(16.))
			.child(clients)
			.child(probe)
			.child(wifi)
	}
}

#[cfg(test)]
mod tests {
	use super::{Listener, local, protocols};
	#[test]
	fn proxy_examples_use_loopback_for_wildcard_ports() {
		let mut entry = Listener {
			listen: "0.0.0.0:1080".into(),
			..Default::default()
		};
		let (uri, keys) = local("socks5", &entry).unwrap();
		assert_eq!(uri, "socks5h://127.0.0.1:1080");
		assert_eq!(keys, ["ALL_PROXY"]);
		entry.listen = "[::]:8080".into();
		assert_eq!(local("http", &entry).unwrap().0, "http://[::1]:8080");
		assert!(protocols("mixed").eq(["http", "socks5"]));
		assert!(protocols("https").eq(["https"]));
		assert!(local("tunnel", &entry).is_none());
		entry.domain = Some("proxy.example.org".into());
		assert_eq!(
			local("https", &entry).unwrap().0,
			"https://proxy.example.org:8080"
		);
	}
}
