use crate::config::fields::{choices, telegram_web_limits};
use crate::{language::t, tr};
use noyalib::Value;
use regex::Regex;
use std::sync::LazyLock;

macro_rules! templates {
	($($label:expr => $name:literal),+ $(,)?) => {
		&[$((|| $label, include_str!(concat!("../../../examples/configs/", $name, ".yaml")))),+]
	};
}

type Example = (fn() -> &'static str, &'static str);
pub(super) const TEMPLATES: &[Example] = templates! {
	"SOCKS5" => "socks",
	t("Несколько SOCKS5 через SSH", "Multiple SOCKS5 listeners via SSH", "多个 SOCKS5 监听器通过 SSH") => "multi-ssh",
	t("Несколько входов и туннель", "Multiple listeners and a tunnel", "多个监听器和隧道") => "multi-mixed",
	t("SOCKS5 + HTTP с паролем", "SOCKS5 + HTTP with password", "带密码的 SOCKS5 + HTTP") => "proxy-auth",
	t("HTTPS со встроенным сайтом", "HTTPS with built-in site", "HTTPS 内置站点") => "proxy-theme",
	t("HTTPS со своим сайтом", "HTTPS with custom site", "HTTPS 自定义站点") => "proxy-site",
	t("SOCKS5 через HTTPS", "SOCKS5 via HTTPS", "通过 HTTPS 的 SOCKS5") => "proxy-via-https",
	t("Сервер VLESS с TLS", "VLESS server with TLS", "VLESS TLS 服务端") => "vless-server",
	t("SOCKS5 через VLESS", "SOCKS5 via VLESS", "通过 VLESS 的 SOCKS5") => "vless-client",
	t("Сервер VLESS + Vision", "VLESS + Vision server", "VLESS + Vision 服务端") => "vless-vision-server",
	t("Клиент VLESS + Vision", "VLESS + Vision client", "VLESS + Vision 客户端") => "vless-vision-client",
	t("Сервер VLESS + REALITY", "VLESS + REALITY server", "VLESS + REALITY 服务端") => "vless-reality-server",
	t("Клиент VLESS + REALITY", "VLESS + REALITY client", "VLESS + REALITY 客户端") => "vless-reality-client",
	t("Сервер REALITY + Vision", "REALITY + Vision server", "REALITY + Vision 服务端") => "vless-reality-vision-server",
	t("Клиент REALITY + Vision", "REALITY + Vision client", "REALITY + Vision 客户端") => "vless-reality-vision-client",
	t("SmartDNS с SNI", "SmartDNS with SNI", "带 SNI 的 SmartDNS") => "smart-dns",
	t("DNS без SNI", "DNS without SNI", "不带 SNI 的 DNS") => "dns-only",
	t("Зеркало с ACME", "Mirror with ACME", "ACME 镜像") => "mirror-acme",
	t("Зеркало с кешем", "Mirror with cache", "带缓存的镜像") => "mirror-cache",
	t("Telegram и SOCKS5", "Telegram and SOCKS5", "Telegram 和 SOCKS5") => "telegram",
	t("Сервер SSH", "SSH server", "SSH 服务端") => "server",
	t("Клиент SSH", "SSH client", "SSH 客户端") => "ssh-openssh",
	t("Туннели через SSH", "Tunnels via SSH", "SSH 隧道") => "ssh-tunnel",
	t("Обратный туннель SSH", "Reverse SSH tunnel", "反向 SSH 隧道") => "ssh-reverse",
	"Telegram WEB" => "telegram-web",
};

static PLACEHOLDER: LazyLock<Regex> =
	LazyLock::new(|| Regex::new(r"\$\{([A-Z_][A-Z_0-9]*)\}").unwrap());

pub(super) struct Template {
	index: usize,
	fields: Vec<&'static str>,
	answers: Vec<String>,
}

impl Template {
	pub(super) fn new(index: usize) -> Self {
		if (TEMPLATES[index].0)() == "Telegram WEB" {
			return Self {
				index,
				fields: vec!["TG_WEB_DOMAIN", "tls", "site", "carrier", "via", "limits"],
				answers: Vec::new(),
			};
		}
		let mut fields = Vec::new();
		for capture in PLACEHOLDER.captures_iter(TEMPLATES[index].1) {
			let name = capture.get(1).unwrap().as_str();
			if !fields.contains(&name) {
				fields.push(name);
			}
		}
		Self {
			index,
			fields,
			answers: Vec::new(),
		}
	}

	// Метки меняются вместе с языком, а в ответах остаются коды вариантов.
	pub(super) fn options(&self) -> Vec<(&'static str, &'static str)> {
		let literals = |path: &[&str]| {
			choices(path)
				.iter()
				.map(|&name| (name, name))
				.collect::<Vec<_>>()
		};
		match self.fields[self.answers.len()] {
			"site" => {
				let mut list = literals(&["site", "theme"]);
				list.push((
					"directory",
					t("Свой каталог", "Custom directory", "自定义目录"),
				));
				list
			}
			"carrier" => literals(&["listeners", "telegramWeb", "carrier"]),
			"tls" => literals(&["listeners", "telegramWeb", "tls", "mode"]),
			"via" => vec![
				("ssh", t("Через SSH", "Via SSH", "通过 SSH")),
				("direct", t("Напрямую", "Direct", "直连")),
			],
			"limits" => vec![
				("default", t("По умолчанию", "Defaults", "默认值")),
				("custom", t("Свои лимиты", "Custom limits", "自定义限制")),
			],
			_ => vec![],
		}
	}
	fn nested(key: &str, value: &str) -> Vec<&'static str> {
		match (key, value) {
			("tls", "manual") => vec!["TLS_CERT", "TLS_KEY"],
			("site", "directory") => vec!["SITE_DIRECTORY"],
			("via", "ssh") => vec!["SSH_HOST", "SSH_USER", "SSH_KEY", "SSH_KNOWN_HOSTS"],
			("limits", "custom") => telegram_web_limits().map(|(key, _)| key).to_vec(),
			_ => vec![],
		}
	}

	#[cfg(target_os = "linux")]
	pub(super) fn file_field(&self) -> &'static str {
		match self.fields[self.answers.len()] {
			"SSH_KEY"
			| "SSH_HOST_KEY"
			| "SSH_KNOWN_HOSTS"
			| "SSH_AUTHORIZED_KEYS"
			| "TLS_CERT"
			| "TLS_KEY" => "file",
			"SITE_DIRECTORY" => "directory",
			_ => "",
		}
	}

	#[cfg(target_os = "linux")]
	pub(super) fn secret(&self) -> bool {
		let key = self.fields[self.answers.len()];
		key.contains("PASSWORD")
			|| matches!(key, "TELEGRAM_TOKEN" | "REALITY_PRIVATE_KEY" | "VLESS_UUID")
	}

	pub(super) fn prompt(&self) -> String {
		let step = self.answers.len();
		let name = self.fields[step];
		let label = match name {
			"TG_WEB_DOMAIN" => t(
				"Домен входа без схемы и порта. Публичный TCP 443 должен вести на этот вход. Шаблон создаёт ключ main с новым секретом dd. Дополнительные ключи задаются в YAML",
				"Listener domain without scheme or port. Public TCP port 443 must reach this listener. The template creates a main key with a fresh dd secret. Add other keys in YAML.",
				"监听域名，不含协议和端口。公网 TCP 443 端口须指向此监听器。模板会创建带有新 dd 密钥的 main 项。其他密钥可在 YAML 中添加。",
			),
			"tls" => t(
				"Сертификат HTTPS. auto — автоматический выпуск через ACME, manual — готовые файлы на сервере.",
				"HTTPS certificate. Choose auto for automatic issuance via ACME or manual for existing server files.",
				"HTTPS 证书。选择 auto 通过 ACME 自动签发，选择 manual 使用服务器上的现有文件。",
			),
			"site" => t(
				"Сайт будет доступен публично. Выберите тему или каталог только с общедоступными файлами.",
				"This site will be public. Select a theme or a directory containing only public files.",
				"站点将对外开放。请选择主题或仅含公开文件的目录。",
			),
			"carrier" => t(
				"Транспорт. https-lanes разделяет потоки при HTTP/2. Для общей очереди подходит https.",
				"Transport. Use https-lanes for separate HTTP/2 streams or https for a shared queue.",
				"传输方式。https-lanes 分离 HTTP/2 数据流，https 使用共享队列。",
			),
			"via" => t(
				"Выход к серверам Telegram. Через SSH нужен OpenSSH с разрешённым TCP forwarding.",
				"Upstream to Telegram servers. SSH requires OpenSSH with TCP forwarding enabled.",
				"连接到 Telegram 服务器的出口。通过 SSH 时需要启用 TCP 转发的 OpenSSH。",
			),
			"limits" => {
				let defaults = telegram_web_limits()
					.map(|(name, n)| format!("{name} = {n}"))
					.join("\n");
				return tr!(
					"Telegram WEB · шаг {}\nЛимиты по умолчанию\n{defaults}",
					"Telegram WEB · step {}\nDefault limits\n{defaults}",
					"Telegram WEB · 第 {} 步\n默认限制\n{defaults}",
					step + 1
				);
			}
			"maxSessions" => t(
				"Число одновременных сеансов",
				"Concurrent sessions",
				"并发会话数",
			),
			"maxPendingBootstraps" => t(
				"Число ожидающих кодов запуска",
				"Pending bootstrap codes",
				"待处理的启动码数量",
			),
			"maxStreams" => t(
				"Число потоков в одном сеансе",
				"Streams per session",
				"每个会话的数据流数",
			),
			"maxOpensPerSecond" => t(
				"Число открытий потоков в секунду на сеанс",
				"New streams per second per session",
				"每个会话每秒新建的数据流数",
			),
			"TLS_CERT" => t(
				"Путь к файлу сертификата",
				"Certificate file path",
				"证书文件路径",
			),
			"TLS_KEY" => t(
				"Путь к файлу закрытого ключа TLS",
				"TLS private key file path",
				"TLS 私钥文件路径",
			),
			"PROXY_PASSWORD" => t("Пароль прокси", "Proxy password", "代理密码"),
			"UPSTREAM_PASSWORD" => t("Пароль прокси", "Proxy password", "代理密码"),
			"SITE_DIRECTORY" => t(
				"Путь к каталогу сайта на сервере",
				"Site directory path on the server",
				"服务器上的站点目录路径",
			),
			"UPSTREAM_ADDRESS" | "VLESS_ADDRESS" => t(
				"Адрес сервера в формате хост:порт",
				"Server address as host:port",
				"服务器地址，格式为主机:端口",
			),
			"VLESS_UUID" => t(
				"UUID пользователя VLESS",
				"VLESS user UUID",
				"VLESS 用户 UUID",
			),
			"REALITY_SERVER_NAME" => t(
				"Домен TLS-сайта для REALITY",
				"TLS site domain for REALITY",
				"REALITY 使用的 TLS 站点域名",
			),
			"REALITY_TARGET" => t(
				"Адрес своего TLS-сайта в формате хост:порт",
				"Your TLS site address as host:port",
				"自有 TLS 站点地址，格式为主机:端口",
			),
			"REALITY_PRIVATE_KEY" => t(
				"Закрытый ключ REALITY в base64url",
				"REALITY private key in base64url",
				"base64url 编码的 REALITY 私钥",
			),
			"REALITY_PUBLIC_KEY" => t(
				"Открытый ключ REALITY в base64url",
				"REALITY public key in base64url",
				"base64url 编码的 REALITY 公钥",
			),
			"REALITY_SHORT_ID" => t(
				"Короткий идентификатор REALITY от 1 до 8 байт в hex",
				"REALITY short ID, 1–8 bytes in hex",
				"REALITY 短 ID，1 至 8 字节的十六进制值",
			),
			"MIRROR_PASSWORD" => t("Пароль зеркала", "Mirror password", "镜像密码"),
			"PROXY_DOMAIN" | "MIRROR_DOMAIN" | "SMART_DNS_DOMAIN" | "VLESS_DOMAIN" => t(
				"Домен без протокола",
				"Domain without protocol",
				"域名，不含协议",
			),
			"SMART_DNS_IP" | "SERVER_IP" => t(
				"Публичный IP сервера",
				"Public server IP address",
				"服务器公网 IP",
			),
			"TELEGRAM_TOKEN" => t("Токен бота", "Bot token", "机器人令牌"),
			"TELEGRAM_ADMIN_ID" => t(
				"Числовой ID администратора",
				"Numeric administrator ID",
				"管理员数字 ID",
			),
			"INSTANCE_NAME" => t("Название экземпляра", "Instance name", "实例名称"),
			"SSH_HOST" | "SSH_HOST_DE" | "SSH_HOST_FI" | "SSH_HOST_NL" | "SSH_HOST_US" => {
				t("Адрес сервера SSH", "SSH server address", "SSH 服务器地址")
			}
			"DASHBOARD_PASSWORD" => t(
				"Пароль панели статистики",
				"Dashboard password",
				"统计面板密码",
			),
			"TUNNEL_TARGET" => t(
				"Цель туннеля в формате хост:порт",
				"Tunnel destination as host:port",
				"隧道目标，格式为主机:端口",
			),
			"SSH_USER" => t("Имя пользователя SSH", "SSH username", "SSH 用户名"),
			"SSH_KEY" | "SSH_HOST_KEY" => t(
				"Путь к файлу закрытого ключа SSH",
				"SSH private key file path",
				"SSH 私钥文件路径",
			),
			"SSH_KNOWN_HOSTS" => t(
				"Путь к файлу known_hosts",
				"Path to known_hosts",
				"known_hosts 文件路径",
			),
			"SSH_AUTHORIZED_KEYS" => t(
				"Путь к файлу authorized_keys",
				"Path to authorized_keys",
				"authorized_keys 文件路径",
			),
			_ => t("Значение поля", "Field value", "字段值"),
		};
		if !self.options().is_empty() {
			return tr!(
				"{} · шаг {}\n{label}",
				"{} · step {}\n{label}",
				"{} · 第 {} 步\n{label}",
				(TEMPLATES[self.index].0)(),
				step + 1
			);
		}
		let note = if name.starts_with("TELEGRAM_") {
			t(
				"\nЭти данные попадут в экспорт черновика. Для временного запуска бот сохранит стартовые настройки Telegram.",
				"\nThese values will be exported with the draft. For temporary use the bot keeps the startup Telegram settings.",
				"\n这些数据将随草稿导出。临时运行时，机器人将保留启动时的 Telegram 设置。",
			)
		} else {
			""
		};
		tr!(
			"{} · шаг {} из {}\n{label} ({name})\nВведите текст без кавычек YAML. При вводе через Telegram сообщение останется в чате.{note}",
			"{} · step {} of {}\n{label} ({name})\nEnter text without YAML quotes. Text entered via Telegram remains in the chat.{note}",
			"{} · 第 {} 步，共 {} 步\n{label}（{name}）\n请输入文本，无需 YAML 引号。通过 Telegram 输入的内容将保留在聊天中。{note}",
			(TEMPLATES[self.index].0)(),
			step + 1,
			self.fields.len()
		)
	}

	pub(super) fn answer(&mut self, text: &str) -> Result<(), &'static str> {
		let options = self.options();
		let text = if options.is_empty() {
			text
		} else {
			options
				.into_iter()
				.find(|(_, label)| *label == text)
				.ok_or(t(
					"Выберите вариант кнопкой.",
					"Use a button to choose an option.",
					"请使用按钮选择选项。",
				))?
				.0
		};
		let i = self.answers.len();
		let field = self.fields[i];
		if field == "TG_WEB_DOMAIN" {
			let domain = crate::smart_dns::rules::normalize(text).ok_or(t(
				"Нужен домен без схемы, пути и порта.",
				"Enter a domain without a scheme, path or port.",
				"请输入不含协议、路径和端口的域名。",
			))?;
			self.answers.push(domain);
			return Ok(());
		}
		if field.starts_with("max") {
			let value = text.trim().parse::<u16>().ok().filter(|&n| n > 0).ok_or(t(
				"Нужно целое число от 1 до 65535.",
				"Enter an integer from 1 to 65535.",
				"请输入 1 至 65535 之间的整数。",
			))?;
			if field == "maxStreams" && usize::from(value) > crate::telegram_web::MAX_STREAMS {
				return Err(t(
					"Допускается от 1 до 128 потоков на сеанс.",
					"Each session allows 1 to 128 streams.",
					"每个会话允许 1 至 128 个数据流。",
				));
			}
		}
		self.fields.splice(i + 1..i + 1, Self::nested(field, text));
		self.answers.push(text.to_owned());
		Ok(())
	}

	pub(super) fn previous(&mut self) -> bool {
		let Some(answer) = self.answers.pop() else {
			return false;
		};
		let i = self.answers.len();
		let n = Self::nested(self.fields[i], &answer).len();
		self.fields.drain(i + 1..i + 1 + n);
		true
	}

	pub(super) fn complete(&self) -> anyhow::Result<Option<Value>> {
		if self.answers.len() != self.fields.len() {
			return Ok(None);
		}
		let mut yaml: Value = noyalib::from_str(TEMPLATES[self.index].1).expect("embedded example");
		if self.fields.first() == Some(&"TG_WEB_DOMAIN") {
			let web = &mut yaml["listeners"][0];
			web["keys"] = noyalib::from_str("[{name: main, secret: null}]")?;
			web["keys"][0]["secret"] =
				Value::String(crate::credentials::telegram_web_secret()?.to_string());
			for (&key, value) in self.fields.iter().zip(&self.answers) {
				match key {
					"carrier" => web["carrier"] = Value::String(value.clone()),
					"site" if value == "directory" => {
						web["site"] = noyalib::from_str("directory: ${SITE_DIRECTORY}")?
					}
					"site" => web["site"]["theme"] = Value::String(value.clone()),
					"tls" if value == "manual" => {
						web["tls"] =
							noyalib::from_str("mode: manual\ncert: ${TLS_CERT}\nkey: ${TLS_KEY}")?
					}
					"limits" if value == "default" => {
						web.remove("limits");
					}
					k if k.starts_with("max") => {
						web["limits"][k] = Value::from(value.trim().parse::<u16>()?)
					}
					_ => (),
				}
			}
			if !self.fields.contains(&"SSH_HOST") {
				yaml["upstreams"] = noyalib::from_str("[{name: relay, type: direct}]")?;
			}
		}
		self.fill(&mut yaml);
		Ok(Some(yaml))
	}

	// Ответы вставляются в уже разобранные строки за один проход.
	fn fill(&self, value: &mut Value) {
		match value {
			Value::Mapping(map) => map.values_mut().for_each(|item| self.fill(item)),
			Value::Sequence(items) => items.iter_mut().for_each(|item| self.fill(item)),
			Value::String(s) => {
				*s = PLACEHOLDER
					.replace_all(s, |c: &regex::Captures| {
						let i = self.fields.iter().position(|&name| name == &c[1]).unwrap();
						self.answers[i].as_str()
					})
					.into_owned();
			}
			_ => (),
		}
	}
}
