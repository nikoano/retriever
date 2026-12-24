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

	pub(super) fn prompt(&self) -> String {
		let step = self.answers.len();
		let name = self.fields[step];
		let label = match name {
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
		let note = if name.starts_with("TELEGRAM_") {
			"\nЭти данные попадут в экспорт черновика. Для временного запуска бот сохранит стартовые настройки Telegram."
		} else {
			""
		};
		format!(
			"{} · шаг {} из {}\n{label} ({name})\nВведите текст без кавычек YAML. Сообщение останется в чате Telegram.{note}",
			TEMPLATES[self.index].0,
			step + 1,
			self.fields.len()
		)
	}

	pub(super) fn answer(&mut self, text: &str) {
		self.answers.push(text.to_owned());
	}

	pub(super) fn previous(&mut self) -> bool {
		self.answers.pop().is_some()
	}

	pub(super) fn complete(&self) -> Option<Value> {
		if self.answers.len() != self.fields.len() {
			return None;
		}
		let mut yaml = noyalib::from_str(TEMPLATES[self.index].1).expect("embedded example");
		self.fill(&mut yaml);
		Some(yaml)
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
