use crate::config::fields::{choices, telegram_web_limits};
use noyalib::Value;
use regex::Regex;
use std::sync::LazyLock;

macro_rules! templates {
	($($label:literal => $name:literal),+ $(,)?) => {
		&[$(($label, include_str!(concat!("../../../examples/configs/", $name, ".yaml")))),+]
	};
}

pub(super) const TEMPLATES: &[(&str, &str)] = templates! {
	"SOCKS5" => "socks",
	"Несколько SOCKS5 через SSH" => "multi-ssh",
	"Несколько входов и туннель" => "multi-mixed",
	"SOCKS5 + HTTP с паролем" => "proxy-auth",
	"HTTPS со встроенным сайтом" => "proxy-theme",
	"HTTPS со своим сайтом" => "proxy-site",
	"SOCKS5 через HTTPS" => "proxy-via-https",
	"Сервер VLESS с TLS" => "vless-server",
	"SOCKS5 через VLESS" => "vless-client",
	"Сервер VLESS + Vision" => "vless-vision-server",
	"Клиент VLESS + Vision" => "vless-vision-client",
	"Сервер VLESS + REALITY" => "vless-reality-server",
	"Клиент VLESS + REALITY" => "vless-reality-client",
	"Сервер REALITY + Vision" => "vless-reality-vision-server",
	"Клиент REALITY + Vision" => "vless-reality-vision-client",
	"SmartDNS с SNI" => "smart-dns",
	"DNS без SNI" => "dns-only",
	"Зеркало с ACME" => "mirror-acme",
	"Зеркало с кешем" => "mirror-cache",
	"Telegram и SOCKS5" => "telegram",
	"Сервер SSH" => "server",
	"Клиент SSH" => "ssh-openssh",
	"Туннели через SSH" => "ssh-tunnel",
	"Обратный туннель SSH" => "ssh-reverse",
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
		if TEMPLATES[index].0 == "Telegram WEB" {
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

	pub(super) fn options(&self) -> Vec<&'static str> {
		match self.fields[self.answers.len()] {
			"site" => choices(&["site", "theme"])
				.iter()
				.copied()
				.chain(["Свой каталог"])
				.collect(),
			"carrier" => choices(&["listeners", "telegramWeb", "carrier"]).to_vec(),
			"tls" => choices(&["listeners", "telegramWeb", "tls", "mode"]).to_vec(),
			"via" => vec!["Через SSH", "Напрямую"],
			"limits" => vec!["По умолчанию", "Свои лимиты"],
			_ => vec![],
		}
	}

	fn nested(key: &str, value: &str) -> Vec<&'static str> {
		match (key, value) {
			("tls", "manual") => vec!["TLS_CERT", "TLS_KEY"],
			("site", "Свой каталог") => vec!["SITE_DIRECTORY"],
			("via", "Через SSH") => vec!["SSH_HOST", "SSH_USER", "SSH_KEY", "SSH_KNOWN_HOSTS"],
			("limits", "Свои лимиты") => {
				telegram_web_limits().map(|(key, _)| key).to_vec()
			}
			_ => vec![],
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
			"TG_WEB_DOMAIN" => {
				"Домен входа без схемы и порта. Публичный TCP 443 должен вести на этот вход. Шаблон создаёт ключ main с новым секретом dd. Дополнительные ключи задаются в YAML"
			}
			"tls" => {
				"Сертификат HTTPS. auto — автоматический выпуск через ACME, manual — готовые файлы на сервере."
			}
			"site" => {
				"Сайт будет доступен публично. Выберите тему или каталог только с общедоступными файлами."
			}
			"carrier" => {
				"Транспорт. https-lanes разделяет потоки при HTTP/2. Для общей очереди подходит https."
			}
			"via" => {
				"Выход к серверам Telegram. Через SSH нужен OpenSSH с разрешённым TCP forwarding."
			}
			"limits" => {
				let defaults = telegram_web_limits()
					.map(|(name, n)| format!("{name} = {n}"))
					.join("\n");
				return format!(
					"Telegram WEB · шаг {}\nЛимиты по умолчанию\n{defaults}",
					step + 1
				);
			}
			"maxSessions" => "Число одновременных сеансов",
			"maxPendingBootstraps" => "Число ожидающих кодов запуска",
			"maxStreams" => "Число потоков в одном сеансе",
			"maxOpensPerSecond" => "Число открытий потоков в секунду на сеанс",
			"TLS_CERT" => "Путь к файлу сертификата",
			"TLS_KEY" => "Путь к файлу закрытого ключа TLS",
			"PROXY_PASSWORD" => "Пароль прокси",
			"UPSTREAM_PASSWORD" => "Пароль прокси",
			"SITE_DIRECTORY" => "Путь к каталогу сайта на сервере",
			"UPSTREAM_ADDRESS" | "VLESS_ADDRESS" => "Адрес сервера в формате хост:порт",
			"VLESS_UUID" => "UUID пользователя VLESS",
			"REALITY_SERVER_NAME" => "Домен TLS-сайта для REALITY",
			"REALITY_TARGET" => "Адрес своего TLS-сайта в формате хост:порт",
			"REALITY_PRIVATE_KEY" => "Закрытый ключ REALITY в base64url",
			"REALITY_PUBLIC_KEY" => "Открытый ключ REALITY в base64url",
			"REALITY_SHORT_ID" => "Короткий идентификатор REALITY от 1 до 8 байт в hex",
			"MIRROR_PASSWORD" => "Пароль зеркала",
			"PROXY_DOMAIN" | "MIRROR_DOMAIN" | "SMART_DNS_DOMAIN" | "VLESS_DOMAIN" => {
				"Домен без протокола"
			}
			"SMART_DNS_IP" | "SERVER_IP" => "Публичный IP сервера",
			"TELEGRAM_TOKEN" => "Токен бота",
			"TELEGRAM_ADMIN_ID" => "Числовой ID администратора",
			"INSTANCE_NAME" => "Название экземпляра",
			"SSH_HOST" | "SSH_HOST_DE" | "SSH_HOST_FI" | "SSH_HOST_NL" | "SSH_HOST_US" => {
				"Адрес сервера SSH"
			}
			"DASHBOARD_PASSWORD" => "Пароль панели статистики",
			"TUNNEL_TARGET" => "Цель туннеля в формате хост:порт",
			"SSH_USER" => "Имя пользователя SSH",
			"SSH_KEY" | "SSH_HOST_KEY" => "Путь к файлу закрытого ключа SSH",
			"SSH_KNOWN_HOSTS" => "Путь к файлу known_hosts",
			"SSH_AUTHORIZED_KEYS" => "Путь к файлу authorized_keys",
			_ => "Значение поля",
		};
		if !self.options().is_empty() {
			return format!("{} · шаг {}\n{label}", TEMPLATES[self.index].0, step + 1);
		}
		let note = if name.starts_with("TELEGRAM_") {
			"\nЭти данные попадут в экспорт черновика. Для временного запуска бот сохранит стартовые настройки Telegram."
		} else {
			""
		};
		format!(
			"{} · шаг {} из {}\n{label} ({name})\nВведите текст без кавычек YAML. При вводе через Telegram сообщение останется в чате.{note}",
			TEMPLATES[self.index].0,
			step + 1,
			self.fields.len()
		)
	}

	pub(super) fn answer(&mut self, text: &str) -> Result<(), &'static str> {
		let options = self.options();
		if !options.is_empty() && !options.contains(&text) {
			return Err("Выберите вариант кнопкой.");
		}
		let i = self.answers.len();
		let field = self.fields[i];
		if field == "TG_WEB_DOMAIN" {
			let domain = crate::smart_dns::rules::normalize(text)
				.ok_or("Нужен домен без схемы, пути и порта.")?;
			self.answers.push(domain);
			return Ok(());
		}
		if field.starts_with("max") {
			let value = text
				.trim()
				.parse::<u16>()
				.ok()
				.filter(|&n| n > 0)
				.ok_or("Нужно целое число от 1 до 65535.")?;
			if field == "maxStreams" && usize::from(value) > crate::telegram_web::MAX_STREAMS {
				return Err("Допускается от 1 до 128 потоков на сеанс.");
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
					"site" if value == "Свой каталог" => {
						web["site"] = noyalib::from_str("directory: ${SITE_DIRECTORY}")?
					}
					"site" => web["site"]["theme"] = Value::String(value.clone()),
					"tls" if value == "manual" => {
						web["tls"] =
							noyalib::from_str("mode: manual\ncert: ${TLS_CERT}\nkey: ${TLS_KEY}")?
					}
					"limits" if value == "По умолчанию" => {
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
