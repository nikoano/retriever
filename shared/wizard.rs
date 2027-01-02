use anyhow::{Context, Result, bail, ensure};
use retriever_core::{engine, fields as spec};
use retriever_core::{language::t, tr};
use serde_json::{Value, json};
use std::{collections::BTreeMap, net::SocketAddr, path::Path};

pub struct Preset {
	pub id: &'static str,
	pub title: &'static str,
	pub description: &'static str,
}

pub struct Field {
	pub id: &'static str,
	pub label: &'static str,
	pub default: String,
	pub placeholder: &'static str,

	pub choices: &'static [&'static str],
}

type Labels = [&'static str; 3];
pub type Values = BTreeMap<String, String>;

fn text(language: &str, labels: Labels) -> &'static str {
	match language {
		"en" => labels[1],
		"zh-CN" => labels[2],
		_ => labels[0],
	}
}

pub fn presets(language: &str) -> Vec<Preset> {
	let preset = |id, title, description| Preset {
		id,
		title: text(language, title),
		description: text(language, description),
	};
	vec![
		preset(
			"ssh",
			["Прокси через SSH", "Proxy over SSH", "SSH 代理"],
			[
				"SOCKS5 и HTTP через обычный OpenSSH",
				"Use OpenSSH for SOCKS5 and HTTP",
				"通过 OpenSSH 使用 SOCKS5 和 HTTP",
			],
		),
		preset(
			"proxy",
			["Внешний прокси", "External proxy", "外部代理"],
			[
				"Выход через SOCKS5, HTTP, HTTPS или VLESS",
				"Connect through SOCKS5, HTTP, HTTPS or VLESS",
				"通过 SOCKS5、HTTP、HTTPS 或 VLESS 连接",
			],
		),
		preset(
			"local",
			["Локальный прокси", "Local proxy", "本地代理"],
			[
				"SOCKS5, HTTP или оба протокола на одном порту",
				"SOCKS5, HTTP or both on one port",
				"SOCKS5、HTTP 或双协议共用同一端口",
			],
		),
		preset(
			"mirror",
			["Зеркало артефактов", "Artifact mirror", "制品镜像"],
			[
				"Образы контейнеров и пакеты с локальным кешем по выбору",
				"Container images and packages with optional caching",
				"容器镜像和软件包，支持可选缓存",
			],
		),
		preset(
			"dns",
			["Локальный DNS", "Local DNS", "本地 DNS"],
			[
				"Обычные DNS-ответы по TCP и UDP",
				"Serve DNS answers over TCP and UDP",
				"通过 TCP 和 UDP 提供 DNS 解析",
			],
		),
		preset(
			"smartDns",
			["SmartDNS"; 3],
			[
				"DNS и SNI-прокси для выбранных доменов",
				"DNS and SNI proxy for selected domains",
				"为指定域名提供 DNS 和 SNI 代理",
			],
		),
		preset(
			"tunnel",
			["Туннель TCP", "TCP tunnel", "TCP 隧道"],
			[
				"Перенаправление локального порта к сервису",
				"Forward a local port to a service",
				"将本地端口转发到目标服务",
			],
		),
		preset(
			"reverse",
			["Обратный туннель", "Reverse tunnel", "反向隧道"],
			[
				"Доступ к локальному сервису с SSH-сервера",
				"Access a local service from an SSH server",
				"从 SSH 服务器访问本地服务",
			],
		),
		preset(
			"server",
			["Сервер SSH", "SSH server", "SSH 服务器"],
			[
				"Приём подключений с авторизацией по ключу",
				"Accept incoming SSH connections with authorized keys",
				"接受基于密钥的 SSH 连接",
			],
		),
		preset(
			"telegramWeb",
			["Telegram WEB"; 3],
			[
				"Прокси для Telegram через HTTPS с публичным сайтом",
				"Telegram proxy over HTTPS with a public website",
				"通过 HTTPS 提供 Telegram 代理和公开网站",
			],
		),
		preset(
			"telegram",
			["Бот Telegram", "Telegram bot", "Telegram 机器人"],
			[
				"Управление выбранным профилем из личного чата",
				"Manage a profile from a private chat",
				"通过私聊管理配置",
			],
		),
	]
}

impl Field {
	fn choices(mut self, items: &'static [&'static str]) -> Self {
		self.choices = items;
		self
	}
}

pub fn fields(id: &str, lang: &str) -> Vec<Field> {
	let opt = text(lang, ["Необязательно", "Optional", "可选"]);
	let f = |id, labels, value: &str, placeholder| Field {
		id,
		label: text(lang, labels),
		default: value.to_owned(),
		placeholder,

		choices: &[],
	};
	let listener = |default| {
		f(
			"listen",
			["Адрес", "Address", "地址"],
			default,
			"127.0.0.1:1080",
		)
	};
	let name = |default| {
		f(
			"name",
			["Имя", "Name", "名称"],
			default,
			"a-z A-Z 0-9 . - _",
		)
	};
	let via = || {
		f(
			"via",
			["Выходы", "Upstreams", "出口"],
			"",
			text(
				lang,
				[
					"Имя выхода, список через запятую или direct",
					"Upstream name, comma-separated list or direct",
					"出口名称、逗号分隔的列表或 direct",
				],
			),
		)
	};
	let user = || {
		f(
			"username",
			["Пользователь", "Username", "用户名"],
			if matches!(id, "ssh" | "server" | "reverse") {
				"retr"
			} else {
				""
			},
			"user",
		)
	};
	let password = || f("password", ["Пароль", "Password", "密码"], "", opt);
	let mut fields = Vec::new();
	match id {
		"ssh" | "reverse" => {
			if id == "reverse" {
				fields.push(
					f(
						"reuse",
						["SSH-выход", "SSH upstream", "SSH 出口"],
						"new",
						"",
					)
					.choices(&["new", "existing"]),
				);
			}
			fields.extend([
				name("ssh"),
				f(
					"host",
					["Хост SSH", "SSH host", "SSH 主机"],
					"",
					"ssh.example.org",
				),
				f("port", ["Порт SSH", "SSH port", "SSH 端口"], "2222", "2222"),
				user(),
				f("keyMode", ["Вход", "Sign in with", "登录方式"], "file", "")
					.choices(&["file", "text", "agent"]),
				f(
					"privateKey",
					["Закрытый ключ клиента", "Client private key", "客户端私钥"],
					"",
					"client-key",
				),
				f(
					"privateKeyContent",
					["Закрытый ключ клиента", "Client private key", "客户端私钥"],
					"",
					"client-key",
				),
				f(
					"privateKeyPassphrase",
					["Пароль ключа", "Passphrase", "密钥密码"],
					"",
					opt,
				),
				f(
					"trustMode",
					["Проверка сервера", "Server verification", "服务器验证"],
					"first",
					"",
				)
				.choices(&["first", "pin", "hostsFile", "hostsText"]),
				f(
					"knownHostsContent",
					["Текст known_hosts", "known_hosts text", "known_hosts 文本"],
					"",
					"[example.org]:2222 ssh-ed25519 …",
				),
				f(
					"knownHosts",
					["Доверенные хосты", "Known hosts", "已知主机"],
					"",
					"~/.ssh/known_hosts",
				),
				f(
					"serverHostKey",
					["Открытый ключ сервера", "Server public key", "服务器公钥"],
					"",
					"ssh-ed25519 …",
				),
			]);
			if id == "ssh" {
				fields.extend([
					f("socks", ["SOCKS5"; 3], "127.0.0.1:1080", opt),
					f("http", ["HTTP"; 3], "127.0.0.1:3128", opt),
				]);
			} else {
				fields.extend([
					f(
						"listen",
						["На сервере", "On the server", "服务器端监听地址"],
						"127.0.0.1:18080",
						"host:port",
					),
					f(
						"target",
						["Локальный сервис", "Local service", "本地服务"],
						"127.0.0.1:8080",
						"host:port",
					),
				]);
			}
		}
		"proxy" => fields.extend([
			name("remote"),
			f(
				"protocol",
				["Тип выхода", "Upstream type", "出口类型"],
				"socks5",
				"",
			)
			.choices(spec::proxy_protocols()),
			f(
				"address",
				["Адрес прокси", "Proxy address", "代理地址"],
				"",
				"proxy.example.org:1080",
			),
			user(),
			password(),
			f("uuid", ["UUID"; 3], "", "UUID"),
			f("serverName", ["TLS SNI"; 3], "", "proxy.example.org"),
			f(
				"caFile",
				["Сертификат CA", "CA certificate", "CA 证书"],
				"",
				opt,
			),
			f(
				"input",
				["Локальный порт", "Local listener", "本地入口"],
				"socks5",
				"",
			)
			.choices(spec::local_protocols()),
			listener("127.0.0.1:1080"),
		]),
		"local" => fields.extend([
			name("local"),
			f("input", ["Протокол", "Protocol", "协议"], "socks5", "")
				.choices(spec::local_protocols()),
			listener("127.0.0.1:1080"),
			via(),
			user(),
			password(),
		]),
		"mirror" => fields.extend([
			name("mirror"),
			listener("127.0.0.1:8080"),
			via(),
			f(
				"publicUrl",
				["URL для клиентов", "Public URL", "访问地址"],
				"",
				"http://127.0.0.1:8080",
			),
			f(
				"password",
				["Пароль зеркала", "Mirror password", "镜像密码"],
				"",
				text(lang, ["Обязательный", "Required", "必填"]),
			),
			f(
				"maxSize",
				["Лимит кеша", "Cache size limit", "缓存上限"],
				"",
				text(
					lang,
					[
						"Пусто — без кеша, например 2GiB",
						"Empty disables caching, e.g. 2GiB",
						"留空不缓存，例如 2GiB",
					],
				),
			),
		]),
		"dns" | "smartDns" => {
			fields.extend([
				name("dns"),
				listener("127.0.0.1:53"),
				via(),
				f(
					"allow",
					["Разрешённые сети", "Allowed networks", "允许的网络"],
					"",
					"127.0.0.1, 192.168.1.0/24",
				),
			]);
			if id == "smartDns" {
				fields.extend([
					f(
						"sni",
						["Вход SNI", "SNI listener", "SNI 入口"],
						"127.0.0.1:443",
						"127.0.0.1:443",
					),
					f(
						"publicIp",
						["IP для клиентов", "Address for clients", "客户端访问地址"],
						"127.0.0.1",
						"127.0.0.1",
					),
					f(
						"profiles",
						["Профили доменов", "Domain profiles", "域名组"],
						"",
						"github, docker",
					),
					f(
						"domains",
						["Домены", "Domains", "域名"],
						"",
						"example.org, example.com",
					),
				]);
			}
		}
		"tunnel" => fields.extend([
			name("tunnel"),
			listener("127.0.0.1:15432"),
			f(
				"target",
				["Назначение", "Target", "目标地址"],
				"",
				"db.example.org:5432",
			),
			via(),
		]),
		"server" => fields.extend([
			name("server"),
			listener("0.0.0.0:2222"),
			user(),
			f(
				"hostMode",
				["Ключ сервера", "Server key", "服务器密钥"],
				"file",
				"",
			)
			.choices(&["file", "text"]),
			f(
				"hostKey",
				["Закрытый ключ сервера", "Server private key", "服务器私钥"],
				"",
				"host-key",
			),
			f(
				"hostKeyContent",
				["Закрытый ключ сервера", "Server private key", "服务器私钥"],
				"",
				"host-key",
			),
			f(
				"clientsMode",
				["Ключи клиентов", "Client keys", "客户端密钥"],
				"file",
				"",
			)
			.choices(&["file", "text"]),
			f(
				"authorizedKeys",
				[
					"Открытые ключи клиентов",
					"Client public keys",
					"客户端公钥",
				],
				"",
				"authorized_keys",
			),
			f(
				"authorizedKeysContent",
				[
					"Открытые ключи клиентов",
					"Client public keys",
					"客户端公钥",
				],
				"",
				"client-key.pub",
			),
		]),
		"telegramWeb" => {
			fields.extend([
				name("tg"),
				f(
					"domain",
					["Домен", "Domain", "域名"],
					"",
					"proxy.example.org",
				),
				f(
					"listen",
					["Адрес", "Address", "地址"],
					"0.0.0.0:443",
					"0.0.0.0:443",
				),
				f(
					"keyName",
					["Имя ключа", "Key name", "密钥名称"],
					"main",
					text(
						lang,
						[
							"Дополнительные ключи задаются в YAML",
							"Add other keys in YAML",
							"在 YAML 中添加其他密钥",
						],
					),
				),
				f(
					"secret",
					["Секрет", "Secret", "密钥"],
					"",
					text(
						lang,
						[
							"Пусто — создать автоматически",
							"Leave blank to generate",
							"留空自动生成",
						],
					),
				),
				f(
					"carrier",
					["Транспорт", "Transport", "传输"],
					"https-lanes",
					"",
				)
				.choices(spec::choices(&["listeners", "telegramWeb", "carrier"])),
				f(
					"tlsMode",
					["Сертификат TLS", "TLS certificate", "TLS 证书"],
					"auto",
					"",
				)
				.choices(spec::choices(&[
					"listeners",
					"telegramWeb",
					"tls",
					"mode",
				])),
				f(
					"cert",
					["Файл сертификата", "Certificate file", "证书文件"],
					"",
					"cert.pem",
				),
				f(
					"key",
					["Файл ключа TLS", "TLS key file", "TLS 密钥文件"],
					"",
					"key.pem",
				),
				#[cfg(unix)]
				f(
					"siteMode",
					["Публичный сайт", "Public website", "公开网站"],
					"theme",
					"",
				)
				.choices(&["theme", "directory"]),
				f(
					"theme",
					["Тема сайта", "Site theme", "网站主题"],
					"ceramics",
					"",
				)
				.choices(spec::choices(&["site", "theme"])),
				#[cfg(unix)]
				f(
					"directory",
					["Каталог сайта", "Site directory", "网站目录"],
					"",
					"/var/www/site",
				),
				f("route", ["Выход", "Upstream", "出口"], "direct", "")
					.choices(&["direct", "ssh", "existing"]),
				via(),
			]);
			fields.extend(
				self::fields("ssh", lang).into_iter().filter(|v| {
					!matches!(v.id, "name" | "socks" | "http" | "socksPort" | "httpPort")
				}),
			);
			fields.push(
				f("limitsMode", ["Лимиты", "Limits", "限制"], "default", "")
					.choices(&["default", "custom"]),
			);
			for (key, n) in spec::telegram_web_limits() {
				let label = match key {
					"maxSessions" => [
						"Сеансов на вход",
						"Sessions per listener",
						"每个入口的会话数",
					],
					"maxStreams" => ["Потоков на сеанс", "Streams per session", "每个会话的流数"],
					"maxPendingBootstraps" => {
						["Ожидающих токенов", "Pending tokens", "待使用的令牌数"]
					}
					"maxOpensPerSecond" => {
						["Открытий в секунду", "Opens per second", "每秒打开的流数"]
					}
					_ => unreachable!(),
				};
				fields.push(f(
					key,
					label,
					&n.to_string(),
					if key == "maxStreams" {
						"1–128"
					} else {
						"1–65535"
					},
				));
			}
		}
		"telegram" => fields.extend([
			f(
				"token",
				["Токен бота", "Bot token", "机器人令牌"],
				"",
				"12345:…",
			),
			f(
				"admins",
				["ID администраторов", "Admin IDs", "管理员 ID"],
				"",
				"12345, 67890",
			),
			f(
				"instance",
				["Имя компьютера", "Instance name", "实例名称"],
				"",
				opt,
			),
			via(),
		]),
		_ => (),
	}
	let mut expanded = Vec::new();
	for mut field in fields {
		let (port, ip_label, port_label) = match field.id {
			"listen" => (
				"listenPort",
				field.label,
				text(lang, ["Порт", "Port", "端口"]),
			),
			"socks" => (
				"socksPort",
				text(lang, ["Адрес SOCKS5", "SOCKS5 address", "SOCKS5 地址"]),
				text(lang, ["Порт SOCKS5", "SOCKS5 port", "SOCKS5 端口"]),
			),
			"http" => (
				"httpPort",
				text(lang, ["Адрес HTTP", "HTTP address", "HTTP 地址"]),
				text(lang, ["Порт HTTP", "HTTP port", "HTTP 端口"]),
			),
			"sni" => (
				"sniPort",
				text(lang, ["Адрес SNI", "SNI address", "SNI 地址"]),
				text(lang, ["Порт SNI", "SNI port", "SNI 端口"]),
			),
			_ => {
				expanded.push(field);
				continue;
			}
		};
		let addr = field
			.default
			.parse::<SocketAddr>()
			.expect("listener default");
		field.default = addr.ip().to_string();
		field.label = ip_label;
		field.placeholder = "IPv4 / IPv6";
		expanded.push(field);
		let mut number = f(port, [port_label; 3], &addr.port().to_string(), "");
		if matches!(port, "socksPort" | "httpPort") {
			number.placeholder = text(lang, ["Пусто — отключить", "Blank to disable", "留空禁用"]);
		}
		expanded.push(number);
	}
	expanded
}

pub fn is_address(id: &str) -> bool {
	matches!(id, "listen" | "sni" | "socks" | "http")
}
pub fn is_file(id: &str) -> bool {
	matches!(
		id,
		"privateKey"
			| "knownHosts"
			| "hostKey"
			| "authorizedKeys"
			| "caFile"
			| "cert"
			| "key"
			| "sourceFile"
	)
}
pub fn multiline(id: &str) -> bool {
	matches!(
		id,
		"privateKeyContent" | "knownHostsContent" | "hostKeyContent" | "authorizedKeysContent"
	)
}
pub fn choice(id: &str) -> &str {
	match id {
		"file" => t("Файл", "File", "文件"),
		"text" => t("Текст", "Text", "文本"),
		"agent" => "SSH Agent",
		"first" => t("Автоматически", "Automatic", "自动"),
		"pin" => t("Открытый ключ", "Public key", "公钥"),
		"hostsFile" => t(
			"known_hosts · файл",
			"known_hosts · file",
			"known_hosts 文件",
		),
		"hostsText" => t(
			"known_hosts · текст",
			"known_hosts · text",
			"known_hosts 文本",
		),
		_ => id,
	}
}

pub fn hint(id: &str) -> &'static str {
	match id {
		"hostKey" | "hostKeyContent" => t(
			"Ключ без пароля. Создайте его командой ssh-keygen -t ed25519 -N \"\" -f host-key. Файл host-key.pub передайте клиенту.",
			"Unencrypted key. Create with ssh-keygen -t ed25519 -N \"\" -f host-key and give host-key.pub to the client.",
			"密钥不加密。用 ssh-keygen -t ed25519 -N \"\" -f host-key 生成，并将 host-key.pub 提供给客户端。",
		),
		"authorizedKeys" | "authorizedKeysContent" => t(
			"По одному открытому ключу клиента на строку, например из client-key.pub.",
			"One client public key per line, e.g. from client-key.pub.",
			"每行一个客户端公钥，如 client-key.pub 的内容。",
		),
		"privateKey" | "privateKeyContent" => t(
			"На клиенте выполните ssh-keygen -t ed25519 -f client-key. На сервер передайте только client-key.pub.",
			"Create on the client with ssh-keygen -t ed25519 -f client-key. Send only client-key.pub to the server.",
			"在客户端执行 ssh-keygen -t ed25519 -f client-key。仅把 client-key.pub 发给服务器。",
		),
		"trustMode" => t(
			"Автоматически — доверять первому ключу и сохранить его в профиле. При первом подключении возможна подмена.",
			"Automatic trusts the first key and pins it in the profile. The first connection may be intercepted.",
			"自动模式信任首次收到的密钥并将其保存到配置。首次连接可能被冒充。",
		),
		_ => "",
	}
}

pub fn listen(values: &Values, id: &str) -> Result<String> {
	let port = value(values, &format!("{id}Port"));
	if port.is_empty() && matches!(id, "socks" | "http") {
		return Ok(String::new());
	}
	let ip = value(values, id);
	let addr = ip
		.parse::<std::net::IpAddr>()
		.ok()
		.zip(port.parse::<u16>().ok().filter(|n| *n > 0))
		.context(t(
			"Проверьте адрес и порт",
			"Check the address and port",
			"请检查地址和端口",
		))?;
	Ok(SocketAddr::from(addr).to_string())
}

pub fn check_path(v: &str) -> Result<()> {
	let v = v.trim();
	let mut parts = v.split_whitespace();
	let public = parts.next().is_some_and(|kind| {
		matches!(kind, "ssh-ed25519" | "ssh-rsa" | "ssh-dss")
			|| kind.starts_with("ecdsa-sha2-")
			|| kind.starts_with("sk-ssh-")
			|| kind.starts_with("sk-ecdsa-")
	}) && parts.next().is_some();
	ensure!(
		!v.contains(['\n', '\r']) && !v.starts_with("-----BEGIN ") && !public,
		t(
			"В поле пути нужен файл. Для вставки ключа выберите «Текст».",
			"Expected a file path. Select Text to paste a key.",
			"请输入文件路径。粘贴密钥请选择文本。"
		)
	);
	Ok(())
}

pub fn visible(field: &str, value: impl Fn(&str) -> String) -> bool {
	match field {
		"cert" | "key" => value("tlsMode") == "manual",
		"directory" => value("siteMode") == "directory",
		"theme" => value("siteMode") != "directory",
		"via" if !value("route").is_empty() => value("route") == "existing",
		"maxSessions" | "maxStreams" | "maxPendingBootstraps" | "maxOpensPerSecond" => {
			value("limitsMode") == "custom"
		}
		"host"
		| "port"
		| "username"
		| "keyMode"
		| "privateKey"
		| "privateKeyContent"
		| "knownHostsContent"
		| "trustMode"
		| "privateKeyPassphrase"
		| "knownHosts"
		| "serverHostKey"
			if matches!(value("route").as_str(), "direct" | "existing") =>
		{
			false
		}
		"name" | "listen" | "listenPort" | "target" | "reuse" => true,
		_ if value("reuse") == "existing" => false,
		"hostKey" => value("hostMode") == "file",
		"hostKeyContent" => value("hostMode") == "text",
		"authorizedKeys" => value("clientsMode") == "file",
		"authorizedKeysContent" => value("clientsMode") == "text",
		"privateKey" => value("keyMode") == "file",
		"privateKeyContent" => value("keyMode") == "text",
		"privateKeyPassphrase" => value("keyMode") != "agent",
		"knownHosts" => value("trustMode") == "hostsFile",
		"knownHostsContent" => value("trustMode") == "hostsText",
		"serverHostKey" => value("trustMode") == "pin",
		"username" | "password" if value("protocol").is_empty() => true,
		"username" | "password" | "uuid" | "serverName" | "caFile" => {
			spec::upstream_field(&value("protocol"), field, false)
		}
		_ => true,
	}
}

fn value<'a>(map: &'a Values, key: &str) -> &'a str {
	map.get(key).map(|s| s.trim()).unwrap_or_default()
}

fn required<'a>(map: &'a Values, key: &str) -> Result<&'a str> {
	let v = value(map, key);
	ensure!(
		!v.is_empty(),
		tr!(
			"Не заполнено поле {key}",
			"Missing value for {key}",
			"未填写字段 {key}"
		)
	);
	Ok(v)
}

fn list(s: &str) -> Vec<&str> {
	s.split(',')
		.map(str::trim)
		.filter(|x| !x.is_empty())
		.collect()
}

fn append(root: &mut Value, key: &str, entry: Value) -> Result<()> {
	if root.get(key).is_none() {
		root[key] = json!([]);
	}
	root[key]
		.as_array_mut()
		.context(t("Ожидается список", "Expected a list", "需要列表"))?
		.push(entry);
	Ok(())
}

// Для сопоставления нужны раскрытые имена, а в новом via сохраняются ссылки на переменные.
fn yaml_names(root: &Value, names: &[String]) -> Vec<String> {
	names
		.iter()
		.enumerate()
		.map(|(i, name)| {
			root["upstreams"][i]["name"]
				.as_str()
				.unwrap_or(name)
				.to_owned()
		})
		.collect()
}

// При добавлении выхода прежнее неявное via не должно расширяться.
fn add_upstream(root: &mut Value, names: &[String], entry: Value) -> Result<()> {
	if !names.is_empty() {
		let names = yaml_names(root, names);
		let pin = |v: &mut Value| {
			if v.is_object() && v["via"].is_null() {
				v["via"] = json!(names)
			}
		};
		for key in ["socks", "http", "vless", "mirror", "smartDns"] {
			if let Some(v) = root.get_mut(key) {
				pin(v)
			}
		}
		for key in ["listeners", "tunnels"] {
			if let Some(items) = root.get_mut(key).and_then(Value::as_array_mut) {
				for item in items {
					if !matches!(
						item["type"].as_str(),
						Some("ssh" | "turnServer" | "turnUdp")
					) {
						pin(item)
					}
				}
			}
		}
		if let Some(bot) = root.get_mut("telegram")
			&& bot["transport"] != "direct"
		{
			pin(bot);
		}
		if let Some(updates) = root.get_mut("updates")
			&& updates["transport"] != "direct"
		{
			pin(updates);
		}
		if let Some(agent) = root.pointer_mut("/management/agent") {
			pin(agent);
		}
	}
	append(root, "upstreams", entry)
}

fn routes(root: &mut Value, names: &[String], via: &str) -> Result<Vec<String>> {
	let selection = list(via);
	if selection.is_empty() {
		match names {
			[] => (),
			[_] => return Ok(yaml_names(root, names)),
			_ => bail!(tr!(
				"Выберите выход из списка {}",
				"Select an upstream from {}",
				"请从 {} 中选择出口",
				yaml_names(root, names).join(", ")
			)),
		}
	}
	if (selection.is_empty() || selection.contains(&"direct"))
		&& !names.iter().any(|name| name == "direct")
	{
		add_upstream(root, names, json!({"name":"direct","type":"direct"}))?;
	}
	Ok(if selection.is_empty() {
		vec!["direct".into()]
	} else {
		selection.into_iter().map(String::from).collect()
	})
}

fn login(item: &mut Value, values: &Values) -> Result<()> {
	if !value(values, "username").is_empty() || !value(values, "password").is_empty() {
		required(values, "password")?;
		item["auth"] =
			json!({"username":required(values,"username")?,"password":values["password"]});
	}
	Ok(())
}

fn material(item: &mut Value, v: &Values, key: &str) -> Result<()> {
	let raw = required(v, key)?;
	if is_file(key) {
		check_path(raw)?;
	}
	item[key] = if multiline(key) {
		json!(v[key].replace("\r\n", "\n").replace('\r', "\n"))
	} else {
		json!(raw)
	};
	Ok(())
}

pub fn auto_host(v: &Values) -> bool {
	value(v, "trustMode") == "first" && visible("host", |key| value(v, key).to_owned())
}

fn ssh(values: &Values, name: &str) -> Result<Value> {
	let get = |k| value(values, k);
	let port = required(values, "port")?.parse::<u16>().context(t(
		"Проверьте порт SSH",
		"Check the SSH port",
		"请检查 SSH 端口",
	))?;
	let mut item = json!({"name":name,"type":"ssh","host":required(values,"host")?,
		"username":required(values,"username")?,"port":port});
	if get("keyMode") == "agent" {
		item["agent"] = json!(true);
	} else {
		let key = if get("keyMode") == "text" {
			"privateKeyContent"
		} else {
			"privateKey"
		};
		material(&mut item, values, key)?;
		if let Some(pass) = values.get("privateKeyPassphrase").filter(|s| !s.is_empty()) {
			item["privateKeyPassphrase"] = json!(pass);
		}
	}
	let key = match get("trustMode") {
		"hostsFile" => "knownHosts",
		"hostsText" => "knownHostsContent",
		_ => "serverHostKey",
	};
	material(&mut item, values, key)?;
	Ok(item)
}

fn reverse(root: &mut Value, names: &[String], values: &Values, name: &str) -> Result<()> {
	let rule = json!({"listen":required(values,"listen")?,"target":required(values,"target")?});
	if value(values, "reuse") == "existing" {
		let index = names.iter().position(|v| v == name).context(t(
			"Не найден SSH-выход с таким именем",
			"No SSH upstream with this name",
			"找不到此名称的 SSH 出口",
		))?;
		let existing = &mut root["upstreams"][index];
		ensure!(
			existing["type"] == "ssh",
			tr!(
				"Выход {name} не использует SSH",
				"Upstream {name} does not use SSH",
				"出口 {name} 未使用 SSH"
			)
		);
		append(existing, "reverse", rule)
	} else {
		let mut item = ssh(values, name)?;
		append(&mut item, "reverse", rule)?;
		add_upstream(root, names, item)
	}
}

fn add_bot(root: &mut Value, names: &[String], v: &Values) -> Result<()> {
	ensure!(
		!names.is_empty() || root.get("server").is_some() || root.get("listeners").is_some(),
		t(
			"Сначала настройте вход или туннель",
			"Set up a listener or tunnel first",
			"请先配置入口或隧道"
		)
	);
	ensure!(
		root["telegram"].is_null(),
		t(
			"В этом профиле уже есть бот",
			"This profile already has a bot",
			"此配置已有机器人"
		)
	);
	let admins = list(required(v, "admins")?)
		.into_iter()
		.map(str::parse::<i64>)
		.collect::<std::result::Result<Vec<_>, _>>()
		.context(t(
			"Проверьте ID администраторов",
			"Check the admin IDs",
			"请检查管理员 ID",
		))?;
	let mut bot = json!({"token":required(v,"token")?, "admins":admins});
	if !value(v, "instance").is_empty() {
		bot["instanceName"] = json!(value(v, "instance"));
	}
	match value(v, "via") {
		"direct" => bot["transport"] = json!("direct"),
		"" if names.is_empty() => bot["transport"] = json!("direct"),
		via => bot["via"] = json!(routes(root, names, via)?),
	}
	root["telegram"] = bot;
	Ok(())
}

fn plain_dns(v: &Values, name: &str, via: &[String], smart: bool) -> Result<Value> {
	let mut item =
		json!({"name":name,"type":"smartDns","plain":{"listen":required(v,"listen")?},"via":via});
	let allow = list(value(v, "allow"));
	if !allow.is_empty() {
		item["access"] = json!({"allow":allow});
	}
	if smart {
		let profiles = list(value(v, "profiles"));
		let domains = list(value(v, "domains"));
		ensure!(
			!profiles.is_empty() || !domains.is_empty(),
			t(
				"Укажите домены или готовые профили",
				"Specify domains or predefined profiles",
				"请指定域名或预设配置"
			)
		);
		let sni = required(v, "sni")?.parse::<SocketAddr>().context(t(
			"Проверьте адрес SNI",
			"Check the SNI address",
			"请检查 SNI 地址",
		))?;
		ensure!(
			sni.ip().to_canonical().is_loopback() || !allow.is_empty(),
			t(
				"Для сетевого SNI укажите разрешённые сети",
				"Specify allowed networks for non-local SNI",
				"请为非本地 SNI 指定允许的网络"
			)
		);
		item["sni"] = json!({"listen":sni});
		if !allow.is_empty() {
			item["sni"]["access"] = json!({"allow":allow});
		}
		item["publicIp"] = json!(required(v, "publicIp")?);
		item["rules"] = json!({"proxy":{"profiles":profiles,"domains":domains}});
	}
	Ok(item)
}

fn telegram_web(root: &mut Value, names: &[String], v: &Values, name: &str) -> Result<Value> {
	let get = |key| value(v, key);
	let req = |key| required(v, key);
	let domain = spec::normalize_domain(get("domain")).context(t(
		"Укажите домен Telegram WEB без схемы, пути и порта",
		"Enter the Telegram WEB domain without a scheme, path or port",
		"请输入不含协议、路径和端口的 Telegram WEB 域名",
	))?;
	let key_name = req("keyName")?;
	ensure!(
		get("secret").is_empty() || spec::valid_telegram_web_secret(get("secret")),
		t(
			"Секрет должен начинаться с dd, за которым следуют 32 шестнадцатеричные цифры",
			"The secret must start with dd followed by 32 hexadecimal digits",
			"密钥必须以 dd 开头，后跟 32 位十六进制数字"
		)
	);
	let listen = get("listen").parse::<SocketAddr>().context(t(
		"Проверьте адрес и порт входа Telegram WEB",
		"Check the Telegram WEB listener address and port",
		"请检查 Telegram WEB 入口地址和端口",
	))?;
	ensure!(
		listen.port() != 0,
		t(
			"Порт входа должен быть больше нуля",
			"Listener port must be greater than zero",
			"入口端口必须大于零"
		)
	);

	let tls = match req("tlsMode")? {
		"auto" => json!({"mode":"auto"}),
		"manual" => json!({"mode":"manual","cert":req("cert")?,"key":req("key")?}),
		_ => bail!(t(
			"Выберите режим TLS",
			"Select a TLS mode",
			"请选择 TLS 模式"
		)),
	};
	let site = if get("siteMode") == "directory" {
		json!({"directory":req("directory")?})
	} else {
		json!({"theme":req("theme")?})
	};
	let via = match req("route")? {
		"ssh" => {
			let mut relay = ssh(v, name)?;
			relay["pool"] = json!({"maxQueue":512});
			add_upstream(root, names, relay)?;
			vec![name.to_owned()]
		}
		"existing" => {
			ensure!(
				!names.is_empty(),
				t(
					"В профиле нет выходов. Выберите прямой выход или SSH",
					"No upstreams in this profile. Choose direct or SSH",
					"此配置没有出口。请选择直连或 SSH"
				)
			);
			let selection = list(get("via"));
			ensure!(
				selection.iter().all(|n| names.iter().any(|name| name == n)),
				t(
					"Выберите выходы из профиля",
					"Select upstreams from the profile",
					"请从配置中选择出口"
				)
			);
			routes(root, names, get("via"))?
		}
		"direct" => {
			if let Some(i) = names.iter().position(|n| n == "direct") {
				ensure!(
					root["upstreams"][i]["type"] == "direct",
					t(
						"Имя direct уже занято другим выходом",
						"Another upstream already uses the name direct",
						"其他出口已使用名称 direct"
					)
				);
			}
			routes(root, names, "direct")?
		}
		_ => bail!(t("Выберите выход", "Select an upstream", "请选择出口")),
	};
	let mut item = json!({
		"name":name, "type":"telegramWeb", "domain":domain, "listen":listen,
		"tls":tls, "site":site, "carrier":req("carrier")?, "via":via
	});
	if get("limitsMode") == "custom" {
		for (key, _) in spec::telegram_web_limits() {
			let max = if key == "maxStreams" {
				spec::TELEGRAM_WEB_MAX_STREAMS
			} else {
				usize::from(u16::MAX)
			};
			let n = get(key)
				.parse::<usize>()
				.ok()
				.filter(|n| (1..=max).contains(n))
				.with_context(|| {
					tr!(
						"Для поля {key} укажите число от 1 до {max}",
						"Enter a number from 1 to {max} for {key}",
						"请为 {key} 输入 1 到 {max} 之间的数字"
					)
				})?;
			item["limits"][key] = json!(n);
		}
	}
	item["keys"] = json!([{"name":key_name}]);
	item["keys"][0]["secret"] = if get("secret").is_empty() {
		json!(retriever_core::credentials::telegram_web_secret()?.as_str())
	} else {
		json!(get("secret"))
	};
	Ok(item)
}

fn configure(root: &mut Value, id: &str, v: &Values, names: &[String]) -> Result<()> {
	let get = |k| value(v, k);
	let req = |k| required(v, k);
	if id == "telegram" {
		return add_bot(root, names, v);
	}
	let name = req("name")?;
	if id == "telegramWeb" {
		let item = telegram_web(root, names, v, name)?;
		return append(root, "listeners", item);
	}
	if id == "reverse" {
		return reverse(root, names, v, name);
	}
	if id == "ssh" {
		add_upstream(root, names, ssh(v, name)?)?;
		ensure!(
			!get("socks").is_empty() || !get("http").is_empty(),
			t(
				"Нужен хотя бы один локальный порт",
				"At least one local port is required",
				"至少需要一个本地端口"
			)
		);
		for (key, kind) in [("socks", "socks5"), ("http", "http")] {
			if !get(key).is_empty() {
				append(
					root,
					"listeners",
					json!({"name":format!("{name}-{key}"),"type":kind,"listen":get(key),"via":[name]}),
				)?;
			}
		}
		return Ok(());
	}
	let addr = req("listen")?;
	let mut item = json!({"name":name,"listen":addr});
	if id == "server" {
		item["type"] = json!("ssh");
		item["username"] = json!(req("username")?);
		material(
			&mut item,
			v,
			if get("hostMode") == "text" {
				"hostKeyContent"
			} else {
				"hostKey"
			},
		)?;
		material(
			&mut item,
			v,
			if get("clientsMode") == "text" {
				"authorizedKeysContent"
			} else {
				"authorizedKeys"
			},
		)?;
	} else if id == "proxy" {
		let protocol = req("protocol")?;
		let mut upstream = json!({"name":name,"type":protocol,"address":req("address")?});
		if protocol == "vless" {
			upstream["uuid"] = json!(req("uuid")?);
			if !get("serverName").is_empty() {
				upstream["serverName"] = json!(get("serverName"));
			}
		} else {
			login(&mut upstream, v)?;
		}
		if spec::upstream_field(protocol, "caFile", false) && !get("caFile").is_empty() {
			upstream["caFile"] = json!(get("caFile"));
		}
		add_upstream(root, names, upstream)?;
		item["type"] = json!(req("input")?);
		item["via"] = json!([name]);
	} else {
		let via = routes(root, names, get("via"))?;
		item["via"] = json!(via);
		match id {
			"local" => {
				item["type"] = json!(req("input")?);
				login(&mut item, v)?;
			}
			"tunnel" => {
				item["type"] = json!("tunnel");
				item["target"] = json!(req("target")?);
			}
			"dns" | "smartDns" => item = plain_dns(v, name, &via, id == "smartDns")?,
			"mirror" => {
				required(v, "password")?;
				item["type"] = json!("mirror");
				item["auth"] = json!({"password":v["password"]});
				item["publicUrl"] = json!(if get("publicUrl").is_empty() {
					format!("http://{addr}")
				} else {
					get("publicUrl").trim_end_matches('/').to_owned()
				});
				if !get("maxSize").is_empty() {
					ensure!(
						root.get("cache").is_none(),
						t(
							"Настройки кеша уже заданы в YAML",
							"Cache settings are already defined in the YAML",
							"YAML 中已指定缓存设置"
						)
					);
					root["cache"] = json!({"enabled":true,"maxSize":get("maxSize")});
				}
			}
			_ => bail!(t("Неизвестный сценарий", "Unknown scenario", "未知场景")),
		}
	}
	append(root, "listeners", item)
}

pub fn build(id: &str, values: &Values, existing: &str) -> Result<String> {
	build_profile(id, values, existing, &[])
}

pub fn build_profile(
	id: &str,
	values: &Values,
	existing: &str,
	disabled: &[String],
) -> Result<String> {
	let (mut root, names) = if existing.trim().is_empty() {
		(json!({}), Vec::new())
	} else {
		let layout = engine::describe_profile(&engine::document(existing)?, disabled)?;
		// В YAML сохраняем исходные ссылки на переменные окружения, а не значения секретов.
		let doc = noyalib::from_str::<Value>(existing).map_err(|_| {
			anyhow::anyhow!(t(
				"Проверьте YAML в редакторе",
				"Check the YAML in the editor",
				"请在编辑器中检查 YAML"
			))
		})?;
		ensure!(
			doc.is_object(),
			t(
				"Ожидается конфигурация YAML",
				"Expected a YAML configuration",
				"需要 YAML 配置"
			)
		);
		(
			doc,
			layout.exits.into_iter().map(|(name, _)| name).collect(),
		)
	};
	let mut prepared = values.clone();
	for key in ["listen", "socks", "http", "sni"] {
		if values.contains_key(key) {
			prepared.insert(key.into(), listen(values, key)?);
		}
	}
	configure(&mut root, id, &prepared, &names)?;
	let yaml = noyalib::to_string(&root)?;
	engine::describe_profile(&engine::document(&yaml)?, disabled)?;
	Ok(yaml)
}

pub fn external(yaml: &str) -> Result<Vec<String>> {
	external_profile(yaml, &[])
}

pub fn external_profile(yaml: &str, disabled: &[String]) -> Result<Vec<String>> {
	let doc = engine::document(yaml)?;
	let layout = engine::describe_profile(&doc, disabled)?;
	let mut seen = std::collections::HashSet::new();
	let mut exposed = Vec::new();
	let mut add = |addr: &str| {
		if let Ok(socket) = addr.parse::<SocketAddr>()
			&& !socket.ip().to_canonical().is_loopback()
			&& seen.insert(socket)
		{
			exposed.push(addr.to_owned());
		}
	};
	for entry in layout.entries {
		if disabled.contains(&entry.name) {
			continue;
		}
		for port in entry.listen.split(", ") {
			add(port)
		}
	}
	Ok(exposed)
}

pub fn import(alias: &str) -> Result<Values> {
	use std::io::Read;
	let home = std::env::home_dir().context(t(
		"Укажите домашний каталог",
		"Set the home directory",
		"请设置主目录",
	))?;
	let mut file = String::new();
	std::fs::File::open(home.join(".ssh/config"))
		.context(t(
			"Не удалось открыть ~/.ssh/config",
			"Could not open ~/.ssh/config",
			"无法打开 ~/.ssh/config",
		))?
		.take(1024 * 1024 + 1)
		.read_to_string(&mut file)?;
	ensure!(
		file.len() <= 1024 * 1024,
		t(
			"Файл ~/.ssh/config больше 1 MiB",
			"File ~/.ssh/config exceeds 1 MiB",
			"文件 ~/.ssh/config 超过 1 MiB"
		)
	);
	ssh_host(&home, &file, alias.trim())
}

fn ssh_value(raw: &str) -> Option<&str> {
	let (value, rest) = match raw.chars().next()? {
		quote @ ('"' | '\'') => raw[1..].split_once(quote)?,
		'#' => return None,
		_ => raw.split_at(raw.find(char::is_whitespace).unwrap_or(raw.len())),
	};
	(rest.is_empty() || rest.starts_with(char::is_whitespace) && rest.trim_start().starts_with('#'))
		.then_some(value)
}

// Шаблон может исключить явно указанный псевдоним, но сам по себе не выбирает секцию Host.
fn ssh_excluded(pattern: &str, alias: &str) -> bool {
	let (mut pattern, mut name) = (pattern.as_bytes(), alias.as_bytes());
	let mut star = None;
	while let [ch, tail @ ..] = name {
		match pattern {
			[b'*', rest @ ..] => {
				pattern = rest;
				star = Some((rest, name));
			}
			[b, rest @ ..] if *b == b'?' || b.eq_ignore_ascii_case(ch) => {
				pattern = rest;
				name = tail;
			}
			_ => {
				let Some((rest, [_, next @ ..])) = star else {
					return false;
				};
				pattern = rest;
				name = next;
				star = Some((rest, next));
			}
		}
	}
	pattern.iter().all(|b| *b == b'*')
}

// Импортируем только явно названный Host. Match, Include и команды не выполняем.
fn ssh_host(home: &Path, text: &str, alias: &str) -> Result<Values> {
	ensure!(
		!alias.is_empty(),
		t(
			"Введите имя Host из ~/.ssh/config",
			"Enter a Host name from ~/.ssh/config",
			"请输入 ~/.ssh/config 中的 Host 名称"
		)
	);
	let mut values = Values::new();
	let mut selected = false;
	let mut found = false;
	for line in text.lines() {
		let row = line.trim();
		let Some((key, value)) = row.split_once(|c: char| c == '=' || c.is_whitespace()) else {
			continue;
		};
		let key = key.to_ascii_lowercase();
		let value = value.trim_start_matches([' ', '\t', '=']);
		if key == "host" {
			let mut names = value
				.split_whitespace()
				.take_while(|name| !name.starts_with('#'))
				.map(|name| name.trim_matches(['"', '\'']));
			selected = names
				.clone()
				.any(|name| !name.contains(['*', '?', '!']) && name.eq_ignore_ascii_case(alias))
				&& !names.any(|name| {
					name.strip_prefix('!')
						.is_some_and(|pattern| ssh_excluded(pattern, alias))
				});
			found |= selected;
			continue;
		}
		if key == "match" {
			selected = false;
		}
		if !selected {
			continue;
		}
		let field = match key.as_str() {
			"hostname" => "host",
			"port" => "port",
			"user" => "username",
			"identityfile" => "privateKey",
			_ => continue,
		};
		let value = ssh_value(value)
			.filter(|v| !v.is_empty() && !v.contains(['$', '%', '`', '"']))
			.with_context(|| {
				tr!(
					"Параметр {key} нужно указать вручную",
					"Set {key} manually",
					"请手动设置 {key}"
				)
			})?;
		let item = if field == "privateKey" {
			if let Some(suffix) = value.strip_prefix("~/") {
				home.join(suffix).display().to_string()
			} else {
				ensure!(
					Path::new(value).is_absolute(),
					t(
						"Укажите абсолютный путь к ключу вручную",
						"Enter the absolute key path manually",
						"请手动输入密钥的绝对路径"
					)
				);
				value.to_owned()
			}
		} else {
			value.to_owned()
		};
		values.entry(field.into()).or_insert(item);
	}
	ensure!(
		found,
		t(
			"Такой Host отсутствует в ~/.ssh/config",
			"Host not found in ~/.ssh/config",
			"~/.ssh/config 中没有此 Host"
		)
	);
	values.entry("host".into()).or_insert(alias.into());
	values.entry("port".into()).or_insert("2222".into());
	values.entry("username".into()).or_insert("retr".into());
	Ok(values)
}

#[cfg(test)]
mod tests {
	use super::*;

	fn draft(id: &str, changes: &[(&str, &str)], existing: &str) -> Result<String> {
		let mut values: Values = fields(id, "ru")
			.into_iter()
			.map(|f| (f.id.to_string(), f.default))
			.collect();
		for (k, v) in changes {
			values.insert(k.to_string(), v.to_string());
		}
		build(id, &values, existing)
	}

	#[test]
	fn address_and_ssh_modes_use_only_the_active_fields() -> Result<()> {
		for id in [
			"ssh",
			"reverse",
			"server",
			"local",
			"dns",
			"smartDns",
			"tunnel",
			"proxy",
			"mirror",
			"telegramWeb",
		] {
			let fields = fields(id, "ru");
			for f in &fields {
				if is_address(f.id) {
					assert!(fields.iter().any(|v| v.id == format!("{}Port", f.id)));
				}
			}
		}
		let yaml = draft(
			"ssh",
			&[
				("host", "example.org"),
				("keyMode", "text"),
				("privateKeyContent", "line1\r\nline2\r\n"),
				("privateKey", "wrong"),
				("trustMode", "hostsText"),
				("knownHostsContent", "one\ntwo"),
				("serverHostKey", "stale"),
				("httpPort", ""),
				("socks", "::1"),
			],
			"",
		)?;
		let root: Value = noyalib::from_str(&yaml)?;
		assert_eq!(root["listeners"].as_array().unwrap().len(), 1);
		assert_eq!(root["listeners"][0]["listen"], "[::1]:1080");
		let ssh = &root["upstreams"][0];
		assert_eq!(ssh["username"], "retr");
		assert_eq!(ssh["port"], 2222);
		assert_eq!(ssh["privateKeyContent"], "line1\nline2\n");
		assert_eq!(ssh["knownHostsContent"], "one\ntwo");
		assert!(ssh.get("serverHostKey").is_none() && ssh.get("privateKey").is_none());
		let mut root = json!({});
		let v = [
			("name", "server"),
			("listen", "0.0.0.0:2222"),
			("username", "retr"),
			("hostKey", "host"),
			("clientsMode", "text"),
			("authorizedKeysContent", "one\ntwo"),
			("authorizedKeys", "wrong"),
		]
		.into_iter()
		.map(|(k, v)| (k.to_owned(), v.to_owned()))
		.collect();
		configure(&mut root, "server", &v, &[])?;
		assert_eq!(root["listeners"][0]["authorizedKeysContent"], "one\ntwo");
		assert!(root["listeners"][0].get("authorizedKeys").is_none());
		assert!(check_path("-----BEGIN OPENSSH PRIVATE KEY-----").is_err());
		assert!(check_path("ssh-ed25519 AAAA").is_err());
		assert!(check_path("path with spaces").is_ok());
		assert!(draft("local", &[("listenPort", "0")], "").is_err());
		Ok(())
	}

	#[test]
	fn public_address_is_listed_once_per_active_socket() -> Result<()> {
		let yaml = "listeners:
- {name: proxy, type: https, listen: '0.0.0.0:443', auth: {username: me, password: test}, tls: {mode: auto, domain: proxy.example.org}}
- {name: tg, type: telegramWeb, listen: '0.0.0.0:443', domain: tg.example.org, tls: {mode: auto}, site: {theme: ceramics}, keys: [{name: test, secret: dd000102030405060708090a0b0c0d0e0f}]}
- {name: other, type: socks5, listen: '0.0.0.0:1080', auth: {username: me, password: test}}
upstreams: [{type: direct}]";
		assert_eq!(external(yaml)?, ["0.0.0.0:443", "0.0.0.0:1080"]);
		assert_eq!(external_profile(yaml, &["other".into()])?, ["0.0.0.0:443"]);
		let conflict = yaml.replace("tg.example.org", "proxy.example.org");
		assert!(external(&conflict).is_err());
		assert_eq!(
			external_profile(&conflict, &["proxy".into()])?,
			["0.0.0.0:443", "0.0.0.0:1080"]
		);
		Ok(())
	}

	#[test]
	fn create_and_extend_profile_without_rerouting() -> Result<()> {
		let a = draft("local", &[], "")?;
		let b = draft(
			"proxy",
			&[
				("address", "proxy.example.org:8080"),
				("listenPort", "1085"),
			],
			&a,
		)?;
		let c = draft(
			"mirror",
			&[
				("password", "$secret: !quoted"),
				("via", "remote"),
				("maxSize", "64MiB"),
			],
			&b,
		)?;
		let layout = engine::describe(&engine::document(&c)?)?;
		assert_eq!(layout.entries.len(), 3);
		assert_eq!(layout.entries[0].via, ["direct"]);
		assert_eq!(layout.entries[1].via, ["remote"]);
		assert_eq!(layout.entries[2].via, ["remote"]);
		assert!(external(&c)?.is_empty());
		assert!(draft("mirror", &[("password", "another"), ("via", "direct")], &c).is_err());
		Ok(())
	}

	#[test]
	fn web_defaults_generate_one_named_key_per_listener() -> Result<()> {
		for lang in ["ru", "en", "zh-CN"] {
			assert_eq!(
				presets(lang)
					.iter()
					.filter(|p| p.id == "telegramWeb")
					.count(),
				1
			);
			let fields = fields("telegramWeb", lang);
			assert!(
				fields
					.iter()
					.any(|f| f.id == "secret" && f.default.is_empty())
			);
			assert!(
				fields
					.iter()
					.any(|f| f.id == "keyName" && f.default == "main")
			);
			let names = fields
				.iter()
				.map(|f| f.id)
				.collect::<std::collections::BTreeSet<_>>();
			assert_eq!(names.len(), fields.len());
			assert!(fields.iter().all(|f| !f.label.is_empty()
				&& (f.choices.is_empty() || f.choices.contains(&f.default.as_str()))));
		}
		let first = draft("telegramWeb", &[("domain", "Proxy.Example.com.")], "")?;
		let root: Value = noyalib::from_str(&first)?;
		let web = &root["listeners"][0];
		assert!(web.get("secret").is_none());
		assert_eq!(web["keys"].as_array().unwrap().len(), 1);
		assert_eq!(web["keys"][0]["name"], "main");
		let secret = web["keys"][0]["secret"].as_str().unwrap();
		assert_eq!(secret.len(), 34);
		assert!(secret.starts_with("dd") && secret.bytes().all(|b| b.is_ascii_hexdigit()));
		assert_eq!(web["tls"], json!({"mode":"auto"}));
		assert_eq!(web["carrier"], "https-lanes");
		assert_eq!(web["via"], json!(["direct"]));
		assert_eq!(web["site"]["theme"], "ceramics");
		assert_eq!(external(&first)?, ["0.0.0.0:443"]);
		let next = draft(
			"telegramWeb",
			&[
				("name", "second"),
				("domain", "other.example.org"),
				("listen", "127.0.0.1"),
				("listenPort", "8443"),
				("route", "existing"),
			],
			&first,
		)?;
		let access = engine::telegram_web_access(&engine::document(&next)?)?;
		assert_eq!(access.len(), 2);
		assert_eq!(access[0].name, "tg");
		let key = access[0].list()?.remove(0);
		assert_eq!(key.name, "main");
		assert!(
			access[0].link(&key.id)?.as_str()
				== format!("tg://webproxy?server=proxy.example.com&secret={secret}")
		);
		let other = access[1].list()?.remove(0);
		assert!(!access[1].link(&other.id)?.ends_with(secret));
		Ok(())
	}

	#[test]
	fn web_existing_routes_manual_tls_and_limits() -> Result<()> {
		let saved = "socks: {listen: '127.0.0.1:8899'}\nupstreams: [{name: outside, type: http, address: 'upstream.example.org:8080'}]";
		let secret = "dd000102030405060708090a0b0c0d0e0f";
		let result = draft(
			"telegramWeb",
			&[
				("domain", "proxy.example.org"),
				("keyName", "phone"),
				("secret", secret),
				("route", "existing"),
				("via", "outside"),
				("tlsMode", "manual"),
				("cert", "cert.pem"),
				("key", "key.pem"),
				("theme", "timber"),
				("carrier", "https"),
				("limitsMode", "custom"),
				("maxSessions", "99"),
				("maxStreams", "51"),
				("maxPendingBootstraps", "300"),
				("maxOpensPerSecond", "47"),
			],
			saved,
		)?;
		let root: Value = noyalib::from_str(&result)?;
		let web = &root["listeners"][0];
		assert_eq!(
			web["tls"],
			json!({"mode":"manual","cert":"cert.pem","key":"key.pem"})
		);
		assert_eq!(web["site"], json!({"theme":"timber"}));
		assert_eq!(web["via"], json!(["outside"]));
		assert_eq!(
			web["limits"],
			json!({"maxStreams":51,"maxSessions":99,"maxPendingBootstraps":300,"maxOpensPerSecond":47})
		);
		assert_eq!(root["upstreams"].as_array().unwrap().len(), 1);
		assert_eq!(web["keys"][0]["name"], "phone");
		assert!(web["keys"][0]["secret"] == secret);
		let ssh = draft(
			"telegramWeb",
			&[
				("domain", "proxy.example.org"),
				("route", "ssh"),
				("host", "ssh.example.com"),
				("username", "user"),
				("keyMode", "agent"),
				("trustMode", "hostsFile"),
				("knownHosts", "known_hosts"),
			],
			saved,
		)?;
		let root: Value = noyalib::from_str(&ssh)?;
		assert_eq!(root["upstreams"][1]["pool"]["maxQueue"], 512);
		assert_eq!(root["upstreams"][1]["agent"], true);
		assert_eq!(root["listeners"][0]["via"], json!(["tg"]));
		assert_eq!(root["socks"]["via"], json!(["outside"]));
		Ok(())
	}

	#[test]
	fn web_rejects_bad_inputs_and_only_shows_selected_options() {
		let base = [("domain", "proxy.example.org"), ("limitsMode", "custom")];
		for pair in [
			("domain", ""),
			("domain", "127.0.0.1"),
			("tlsMode", "off"),
			("tlsMode", "manual"),
			("route", "existing"),
			("route", "ssh"),
			("carrier", "http"),
			("theme", "missing"),
			("maxStreams", "129"),
			("maxOpensPerSecond", "0"),
			("maxSessions", "-1"),
			("secret", "user-secret"),
			("keyName", ""),
		] {
			let mut input = base.to_vec();
			input.push(pair);
			let err = draft("telegramWeb", &input, "").unwrap_err();
			assert!(!format!("{err:#}").contains("user-secret"));
		}
		let values: Values = fields("telegramWeb", "ru")
			.into_iter()
			.map(|f| (f.id.into(), f.default))
			.collect();
		let show = |k| visible(k, |key| value(&values, key).to_owned());
		for hidden in [
			"cert",
			"key",
			"directory",
			"via",
			"host",
			"port",
			"privateKey",
			"maxSessions",
		] {
			assert!(!show(hidden));
		}
		for field in [
			"domain",
			"theme",
			"route",
			"keyName",
			"secret",
			"carrier",
			"limitsMode",
		] {
			assert!(show(field));
		}
	}

	#[test]
	fn defaults_cannot_expose_anonymous_proxy_or_dns() -> Result<()> {
		for id in ["local", "dns"] {
			assert!(draft(id, &[("listen", "0.0.0.0")], "").is_err());
		}
		let lan = draft(
			"local",
			&[
				("listen", "0.0.0.0"),
				("username", "reader"),
				("password", "abc"),
			],
			"",
		)?;
		assert_eq!(external(&lan)?, ["0.0.0.0:1080"]);
		let smart = draft("smartDns", &[("profiles", "github, docker")], "")?;
		assert!(external(&smart)?.is_empty());
		Ok(())
	}

	#[test]
	fn ssh_exit_supports_reuse_and_reverse() -> Result<()> {
		let ssh = draft(
			"ssh",
			&[
				("host", "example.org"),
				("username", "user"),
				("keyMode", "agent"),
				("trustMode", "hostsFile"),
				("knownHosts", "known_hosts"),
			],
			"",
		)?;
		let new = draft(
			"reverse",
			&[
				("reuse", "existing"),
				("listen", "0.0.0.0"),
				("listenPort", "12345"),
			],
			&ssh,
		)?;
		let root: Value = noyalib::from_str(&new)?;
		assert_eq!(root["upstreams"][0]["agent"], true);
		assert_eq!(root["listeners"].as_array().unwrap().len(), 2);
		assert_eq!(external(&new)?, ["0.0.0.0:12345"]);
		Ok(())
	}

	#[test]
	fn implicit_routes_keep_unexpanded_upstream_names() -> Result<()> {
		let names = ["expanded-name".to_owned()];
		let mut root = json!({
			"upstreams": [{"name": "${EXIT_NAME}", "type": "direct"}],
			"management": {"agent": {}},
			"updates": {"transport":"upstreams"},
			"socks": {"listen": "127.0.0.1:1080"}
		});
		assert_eq!(routes(&mut root, &names, "")?, ["${EXIT_NAME}"]);
		add_upstream(&mut root, &names, json!({"name":"next", "type":"direct"}))?;
		assert_eq!(root["socks"]["via"], json!(["${EXIT_NAME}"]));
		assert_eq!(root["management"]["agent"]["via"], json!(["${EXIT_NAME}"]));
		assert_eq!(root["updates"]["via"], json!(["${EXIT_NAME}"]));
		Ok(())
	}

	#[test]
	fn new_direct_listener_preserves_implicit_and_explicit_agent_routes() -> Result<()> {
		let cfg = "socks: {listen: '127.0.0.1:1081'}
upstreams:
  - {name: relay, type: http, address: '127.0.0.1:8080'}
  - {name: backup, type: socks5, address: '127.0.0.1:8081'}
management:
  agent:
    url: 'https://hub.example.org'
    token: 'test-agent-token-1234'";
		for (via, expected) in [
			("", json!(["relay", "backup"])),
			("via: null", json!(["relay", "backup"])),
			("via: [backup]", json!(["backup"])),
		] {
			let original = format!("{cfg}\n    {via}");
			let yaml = draft("local", &[("via", "direct")], &original)?;
			let root: Value = noyalib::from_str(&yaml)?;
			assert_eq!(root["management"]["agent"]["via"], expected);
			assert_eq!(root["listeners"][0]["via"], json!(["direct"]));
		}
		Ok(())
	}

	#[test]
	fn new_upstreams_preserve_short_form_and_bot_routes() -> Result<()> {
		let cfg = "socks: {listen: '127.0.0.1:1081'}\nupstreams: [{type: direct}]\ntelegram: {token: '123:fixture',admins: [42]}";
		let result = draft("proxy", &[("address", "example.org:8080")], cfg)?;
		let root: Value = noyalib::from_str(&result)?;
		assert_eq!(root["socks"]["via"], json!(["1"]));
		assert_eq!(root["telegram"]["via"], json!(["1"]));
		let base = "socks: {listen: '127.0.0.1:1081'}\nupstreams: [{type: direct}]\ntelegram: null";
		let bot = draft(
			"telegram",
			&[("token", "123:fixture"), ("admins", "42")],
			base,
		)?;
		let doc: Value = noyalib::from_str(&bot)?;
		assert_eq!(doc["telegram"]["admins"], json!([42]));
		Ok(())
	}

	#[test]
	fn ssh_import_preserves_hashes_in_identity_paths() -> Result<()> {
		let home = Path::new("/test");
		for (path, expected) in [
			(r#""~/.ssh/a # b""#, ".ssh/a # b"),
			("~/.ssh/a#b", ".ssh/a#b"),
		] {
			let text = format!("Host demo\n  IdentityFile {path} # comment\n");
			let values = ssh_host(home, &text, "demo")?;
			assert_eq!(Path::new(&values["privateKey"]), home.join(expected));
		}
		Ok(())
	}

	#[test]
	fn ssh_import_skips_an_explicitly_excluded_alias() -> Result<()> {
		let home = Path::new("/test");
		for (pattern, excluded) in [
			("demo", true),
			("de*", true),
			("d?mo", true),
			("*m?", true),
			("*", true),
			("other", false),
			("d*oX", false),
			("demo?", false),
		] {
			let text = format!(
				"Host demo !{pattern}\n HostName 127.0.0.2\nHost demo\n HostName 127.0.0.1\n"
			);
			let expected = if excluded { "127.0.0.1" } else { "127.0.0.2" };
			assert_eq!(
				ssh_host(home, &text, "demo")?["host"],
				expected,
				"{pattern}"
			);
		}
		assert!(ssh_host(home, "Host de*\n HostName 127.0.0.1", "demo").is_err());
		Ok(())
	}

	#[test]
	fn ssh_host_does_not_evaluate_include_or_match() -> Result<()> {
		let text = "Host *\n  User other\nInclude bad\nHost de alias\n  HostName = host.example\n  User me\n  Port 2222\n  IdentityFile \"~/.ssh/a b\"\n  ProxyCommand bad\nMatch exec bad\n  Port 3333\n";
		let home = Path::new("/test");
		let values = ssh_host(home, text, "de")?;
		assert_eq!(values["host"], "host.example");
		assert_eq!(values["username"], "me");
		assert_eq!(values["port"], "2222");
		assert_eq!(Path::new(&values["privateKey"]), home.join(".ssh/a b"));
		assert!(ssh_host(home, text, "unknown").is_err());
		Ok(())
	}
}
