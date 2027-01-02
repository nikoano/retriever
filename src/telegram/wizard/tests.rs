use super::*;

fn action(w: &Wizard, label: &str) -> String {
	w.page()
		.rows
		.into_iter()
		.flatten()
		.find(|(name, _)| name == label)
		.unwrap_or_else(|| panic!("нет кнопки {label}"))
		.1
}

fn press(w: &mut Wizard, label: &str) -> Page {
	w.button(&action(w, label))
}

fn click(w: &mut Wizard, labels: &[&str]) {
	for label in labels {
		press(w, label);
	}
}

fn wizard(yaml: &str) -> Wizard {
	Wizard::new(parse(yaml).unwrap())
}

fn check_page(page: &Page) {
	assert!(!page.text.contains("SECRET"));
	assert!(
		page.rows
			.iter()
			.flatten()
			.any(|(label, _)| label == "Назад")
	);
	assert!(
		page.rows
			.iter()
			.flatten()
			.any(|(label, key)| label == "🏠 Главное меню" && key == "menu")
	);
	for (label, key) in page.rows.iter().flatten() {
		assert!(!label.contains("SECRET") && !key.contains("SECRET"));
		assert!(key.is_ascii() && key.len() <= 38);
		assert!(
			key.starts_with("w-")
				|| key.starts_with("draft-")
				|| matches!(key.as_str(), "config" | "menu")
		);
	}
}

#[test]
fn templates_are_literal_cancelable_and_complete() {
	for (label, _) in TEMPLATES {
		let label = label();
		let mut w = wizard("{}");
		click(&mut w, &["Шаблоны", label]);
		if label == "Telegram WEB" {
			w.input("web.example.org");
			click(
				&mut w,
				&[
					"auto",
					"ceramics",
					"https-lanes",
					"Напрямую",
					"По умолчанию",
				],
			);
			assert_eq!(w.value()["upstreams"][0]["type"].as_str(), Some("direct"));
			assert!(w.value()["listeners"][0].get("limits").is_none());
			crate::config::parse(w.value()).unwrap();
		}
		let mut count = 0;
		while w.waiting() {
			check_page(&w.page());
			assert!(w.value().as_mapping().unwrap().is_empty());
			let prompt = w.page().text;
			let text = if prompt.contains("VLESS_UUID") {
				"0f5a14a7-6bc7-4adb-8600-414631120680"
			} else if prompt.contains("REALITY_PUBLIC_KEY")
				|| prompt.contains("REALITY_PRIVATE_KEY")
			{
				"AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE"
			} else if prompt.contains("TELEGRAM_ADMIN_ID") {
				"123"
			} else if prompt.contains("_DOMAIN)") {
				"service.example.org"
			} else if prompt.contains("_IP)") {
				"192.0.2.99"
			} else {
				"SECRET"
			};
			w.input(text);
			count += 1;
			assert!(count < 12);
		}
		check_page(&w.page());
		let text = noyalib::to_string(w.value()).unwrap();
		assert!(!text.contains("${"), "{label}");
		assert!(!w.value().as_mapping().unwrap().is_empty());
		noyalib::from_value::<crate::config::Config>(w.value())
			.unwrap_or_else(|e| panic!("{label}, {e}"));
	}
	let mut w = wizard("socks: {}");
	click(&mut w, &["Шаблоны", "Зеркало с ACME", "Заменить черновик"]);
	w.input("new.example");
	press(&mut w, "Отмена");
	assert!(w.value().get("socks").is_some());
	click(&mut w, &["Шаблоны", "Зеркало с ACME", "Заменить черновик"]);
	w.input("${MIRROR_PASSWORD}");
	let secret = "SECRET\nnew: ${HOME}";
	check_page(&w.input(secret));
	assert!(!w.waiting());
	let mirror = &w.value()["mirror"];
	assert_eq!(
		mirror["publicUrl"].as_str(),
		Some("https://${MIRROR_PASSWORD}")
	);
	assert_eq!(mirror["tls"]["domain"].as_str(), Some("${MIRROR_PASSWORD}"));
	assert_eq!(mirror["auth"]["password"].as_str(), Some(secret));
}

#[test]
fn web_template_checks_options_and_keeps_secrets_out_of_buttons() -> Result<()> {
	let mut w = wizard("{}");
	click(&mut w, &["Шаблоны", "Telegram WEB"]);
	assert!(
		w.input("https://wrong.invalid")
			.text
			.contains("Нужен домен")
	);
	check_page(&w.input("web.invalid"));
	assert!(!has_button(&w, "off"));
	assert!(w.input("off").text.contains("кнопкой"));
	click(&mut w, &["manual", "Назад", "manual"]);
	w.input("/tmp/cert.pem");
	assert!(w.input("/tmp/key.pem").text.contains("публично"));
	click(&mut w, &["Свой каталог"]);
	w.input("/srv/public");
	click(&mut w, &["https", "Через SSH"]);
	for text in ["ssh.invalid", "relay", "/tmp/SECRET", "/tmp/known_hosts"] {
		check_page(&w.input(text));
	}
	click(&mut w, &["Свои лимиты"]);
	assert!(w.input("0").text.contains("целое число"));
	assert!(w.input("65536").text.contains("целое число"));
	for (key, n) in crate::config::fields::telegram_web_limits() {
		assert!(w.page().text.contains(key));
		if key == "maxStreams" {
			assert!(w.input("129").text.contains("128"));
		}
		check_page(&w.input(&(n + 1).to_string()));
	}
	assert!(!w.waiting());
	let web = &w.value()["listeners"][0];
	assert_eq!(web["tls"]["mode"].as_str(), Some("manual"));
	assert_eq!(web["tls"]["key"].as_str(), Some("/tmp/key.pem"));
	assert_eq!(web["site"]["directory"].as_str(), Some("/srv/public"));
	assert_eq!(web["carrier"].as_str(), Some("https"));
	assert_eq!(web["via"][0].as_str(), Some("relay"));
	assert_eq!(
		w.value()["upstreams"][0]["privateKey"].as_str(),
		Some("/tmp/SECRET")
	);
	for (key, n) in crate::config::fields::telegram_web_limits() {
		assert_eq!(web["limits"][key].as_u64(), Some(u64::from(n + 1)));
	}
	assert!(web.get("secret").is_none());
	assert_eq!(web["keys"].as_sequence().unwrap().len(), 1);
	assert_eq!(web["keys"][0]["name"].as_str(), Some("main"));
	let secret = web["keys"][0]["secret"].as_str().unwrap();
	assert!(secret.len() == 34 && secret.starts_with("dd"));
	assert!(!w.page().text.contains(secret));
	let _cfg: crate::config::Config = noyalib::from_value(w.value())?;
	Ok(())
}

#[test]
fn web_editor_keeps_secrets_inside_keys() {
	let mut w = wizard("listeners: [{type: telegramWeb, name: tg}]");
	click(&mut w, &["listeners", "1 · tg", "＋ Поле"]);
	assert!(!has_button(&w, "secret"));
	assert!(has_button(&w, "keys"));
	click(
		&mut w,
		&["keys", "＋ Элемент", "＋ Поле", "secret", "Ввести значение"],
	);
	check_page(&w.input("SECRET"));
	assert_eq!(
		w.value()["listeners"][0]["keys"][0]["secret"].as_str(),
		Some("SECRET")
	);
	click(
		&mut w,
		&[
			"Назад",
			"Назад",
			"Назад",
			"＋ Поле",
			"tls",
			"＋ Поле",
			"mode",
		],
	);
	assert!(!has_button(&w, "off"));
	assert!(has_button(&w, "auto") && has_button(&w, "manual"));
}

#[test]
fn template_back_discards_only_the_previous_answer() {
	let mut w = wizard("socks: {}");
	assert_eq!(action(&w, "Назад"), "config");
	check_page(&press(&mut w, "Шаблоны"));
	check_page(&press(&mut w, "Зеркало с ACME"));
	let stale = action(&w, "Заменить черновик");
	check_page(&press(&mut w, "Назад"));
	w.button(&stale);
	assert!(has_button(&w, "Зеркало с ACME"));
	click(&mut w, &["Зеркало с ACME", "Заменить черновик"]);
	assert!(w.waiting());
	press(&mut w, "Назад");
	assert!(has_button(&w, "Зеркало с ACME"));
	click(&mut w, &["Зеркало с ACME", "Заменить черновик"]);
	w.input("SECRET");
	assert!(w.page().text.contains("MIRROR_PASSWORD"));
	let page = press(&mut w, "Назад");
	check_page(&page);
	assert!(page.text.contains("MIRROR_DOMAIN"));
	assert!(w.value().get("socks").is_some());
	w.input("proxy.example.org");
	check_page(&w.input("/menu"));
	let mirror = &w.value()["mirror"];
	assert_eq!(mirror["tls"]["domain"].as_str(), Some("proxy.example.org"));
	assert_eq!(mirror["auth"]["password"].as_str(), Some("/menu"));
}

#[test]
fn leaving_input_keeps_the_field_and_invalidates_old_buttons() {
	let mut w = wizard("socks: {auth: {password: SECRET}}");
	click(&mut w, &["socks", "auth", "password"]);
	let revision = w.revision();
	w.cancel_input();
	assert_eq!(w.revision(), revision);
	for label in ["Ввести значение", "Заменить YAML", "Удалить"] {
		check_page(&press(&mut w, label));
		assert!(has_button(&w, "Отмена"));
		press(&mut w, "Назад");
		assert!(!w.waiting());
		assert!(has_button(&w, "Ввести значение"));
	}
	press(&mut w, "Ввести значение");
	let stale = action(&w, "Назад");
	w.cancel_input();
	assert!(!w.waiting());
	w.button(&stale);
	assert!(has_button(&w, "Ввести значение"));
	assert_eq!(
		w.value()["socks"]["auth"]["password"].as_str(),
		Some("SECRET")
	);
	for value in ["/qr", "/start", "/menu", "  /cancel  "] {
		press(&mut w, "Ввести значение");
		check_page(&w.input(value));
		assert_eq!(w.value()["socks"]["auth"]["password"].as_str(), Some(value));
	}
}

#[test]
fn builds_upstream_without_yaml_and_rejects_stale_buttons() {
	let mut w = wizard("{}");
	let stale = action(&w, "＋ Поле");
	w.button(&stale);
	let field = action(&w, "upstreams");
	w.button(&field);
	w.button(&stale);
	w.button(&field);
	click(
		&mut w,
		&[
			"＋ Элемент",
			"＋ Поле",
			"type",
			"vless",
			"Назад",
			"＋ Поле",
			"uuid",
			"Ввести значение",
		],
	);
	assert!(w.waiting());
	let secret = "true";
	w.input(secret);
	click(&mut w, &["Назад", "＋ Поле", "address", "Ввести значение"]);
	w.input("example.org:443");
	assert_eq!(w.value()["upstreams"][0]["type"].as_str(), Some("vless"));
	assert_eq!(w.value()["upstreams"][0]["uuid"].as_str(), Some(secret));
	assert_eq!(
		w.value()["upstreams"][0]["address"].as_str(),
		Some("example.org:443")
	);
	click(&mut w, &["Назад", "Удалить"]);
	let remove = action(&w, "Удалить");
	press(&mut w, "Отмена");
	w.button(&remove);
	assert_eq!(w.value()["upstreams"].as_sequence().unwrap().len(), 1);
	click(&mut w, &["Удалить", "Удалить"]);
	assert!(w.value()["upstreams"].as_sequence().unwrap().is_empty());
	let mut another = wizard("{}");
	another.button(&stale);
	assert!(!another.waiting());
}

#[test]
fn maps_numbers_and_fragments_preserve_secrets() {
	let mut w = wizard("upstreams: [{ type: ssh, port: 22 }]\nmirror: {sources: {helm: {}}}");
	click(
		&mut w,
		&["upstreams", "Элемент 1", "port", "Ввести значение"],
	);
	check_page(&w.input("SECRET"));
	assert!(w.waiting());
	w.input("2222");
	assert_eq!(w.value()["upstreams"][0]["port"].as_u64(), Some(2222));
	click(
		&mut w,
		&["К началу", "mirror", "sources", "helm", "＋ Поле"],
	);
	check_page(&w.input("SECRET"));
	click(&mut w, &["Заменить YAML"]);
	check_page(&w.input("[SECRET"));
	assert!(w.waiting());
	check_page(&w.input("https://example.org/${HOME}"));
	check_page(&press(&mut w, "Назад"));
	assert_eq!(
		w.value()["mirror"]["sources"]["helm"]["SECRET"].as_str(),
		Some("https://example.org/${HOME}")
	);
}

#[test]
fn pagination_delete_and_back() {
	let mut w = wizard("telegram: {admins: [1,2,3,4,5,6,7,8,9]}");
	click(
		&mut w,
		&[
			"telegram",
			"admins",
			"Следующие →",
			"Элемент 9",
			"Назад",
			"Элемент 9",
			"Удалить",
			"Удалить",
		],
	);
	assert_eq!(
		w.value()["telegram"]["admins"].as_sequence().unwrap().len(),
		8
	);
	click(&mut w, &["Назад", "＋ Поле", "notifications", "Да (true)"]);
	assert_eq!(w.value()["telegram"]["notifications"].as_bool(), Some(true));
}

#[test]
fn parser_enforces_limits_and_does_not_echo_input() {
	assert!(parse(&"x".repeat(MAX_BYTES + 1)).is_err());
	assert!(
		parse(&format!(
			"{}x{}",
			"[".repeat(DEPTH + 1),
			"]".repeat(DEPTH + 1)
		))
		.is_err()
	);
	for yaml in [
		"SECRET: [",
		"SECRET: 1\nSECRET: 2",
		"SECRET: 1\n---\nSECRET: 2",
	] {
		assert!(!parse(yaml).unwrap_err().to_string().contains("SECRET"));
	}
	assert_eq!(
		parse("token: ${HOME}").unwrap()["token"].as_str(),
		Some("${HOME}")
	);
}

#[test]
fn rejected_changes_keep_the_original_value() {
	let mut w = wizard("telegram: {admins: [42]}");
	click(
		&mut w,
		&["telegram", "admins", "Элемент 1", "Заменить YAML"],
	);
	let levels = DEPTH - 2;
	let fragment = format!("{}x{}", "[".repeat(levels), "]".repeat(levels));
	assert!(parse(&fragment).is_ok());
	assert!(w.input(&fragment).text.contains(limit()));
	assert!(w.waiting());
	assert_eq!(w.value()["telegram"]["admins"][0].as_u64(), Some(42));
	let mut w = wizard("socks: {listen: SECRET}");
	click(&mut w, &["socks", "listen", "Ввести значение"]);
	assert!(w.input(&"x".repeat(MAX_BYTES)).text.contains(limit()));
	assert_eq!(w.value()["socks"]["listen"].as_str(), Some("SECRET"));
}

fn has_button(w: &Wizard, label: &str) -> bool {
	w.page()
		.rows
		.iter()
		.flatten()
		.any(|(text, _)| text == label)
}

#[test]
fn nested_profile_preserves_ssh_types_and_excludes_conflicting_credentials() {
	let mut w = wizard("management: {agent: {profiles: {backup: {upstreams: [{type: ssh}]}}}}");
	click(
		&mut w,
		&[
			"management",
			"agent",
			"profiles",
			"Поле 1",
			"upstreams",
			"Элемент 1",
			"＋ Поле",
			"agent",
			"Ввести значение",
		],
	);
	w.input("true");
	let ssh = &w.value()["management"]["agent"]["profiles"]["backup"]["upstreams"][0];
	assert_eq!(ssh["agent"].as_bool(), Some(true));
	click(&mut w, &["Назад", "＋ Поле"]);
	assert!(!has_button(&w, "privateKey"));
	assert!(w.input("privateKeyContent").text.contains("agent"));
	click(
		&mut w,
		&[
			"Отмена",
			"agent",
			"Нет (false)",
			"Назад",
			"＋ Поле",
			"privateKeyPassphrase",
			"Заменить YAML",
		],
	);
	check_page(&w.input("true"));
	assert!(w.waiting());
	click(&mut w, &["Отмена", "Ввести значение"]);
	check_page(&w.input("true"));
	let ssh = &w.value()["management"]["agent"]["profiles"]["backup"]["upstreams"][0];
	assert_eq!(ssh["privateKeyPassphrase"].as_str(), Some("true"));
}

#[test]
fn nested_profile_offers_only_its_own_upstreams() {
	let mut w = wizard(
		"upstreams: [{name: main, type: direct}]
management:
  agent:
    via: [main]
    profiles:
      backup:
        upstreams: [{name: alt, type: direct}]
        socks: {via: [main]}",
	);
	click(&mut w, &["management", "agent", "via", "Элемент 1"]);
	assert!(has_button(&w, "main") && !has_button(&w, "alt"));
	click(
		&mut w,
		&[
			"Назад",
			"Назад",
			"profiles",
			"Поле 1",
			"socks",
			"via",
			"Элемент 1",
		],
	);
	assert!(has_button(&w, "alt") && !has_button(&w, "main"));
	press(&mut w, "alt");
	assert_eq!(
		w.value()["management"]["agent"]["profiles"]["backup"]["socks"]["via"][0].as_str(),
		Some("alt")
	);
}

#[test]
fn listener_and_exit_buttons_follow_the_type() {
	let mut w = wizard(
		"listeners: [{name: public,type: http},{name: packages,type: mirror},{type: tunnel},{type: vless},{type: ssh}]\nupstreams: [{name: de,type: ssh},{name: fi,type: direct}]",
	);
	click(
		&mut w,
		&["listeners", "1 · public", "＋ Поле", "auth", "＋ Поле"],
	);
	assert!(has_button(&w, "password") && !has_button(&w, "enabled"));
	click(
		&mut w,
		&[
			"Отмена",
			"К началу",
			"listeners",
			"2 · packages",
			"＋ Поле",
			"sources",
			"＋ Поле",
		],
	);
	assert!(has_button(&w, "helm") && has_button(&w, "fixed"));
	click(&mut w, &["Отмена", "Назад", "＋ Поле", "auth", "＋ Поле"]);
	assert!(has_button(&w, "enabled") && !has_button(&w, "username"));
	for label in ["Элемент 3", "Элемент 4", "Элемент 5"] {
		click(
			&mut w,
			&["Отмена", "К началу", "listeners", label, "＋ Поле"],
		);
		assert!(!has_button(&w, "auth"));
		assert!(!has_button(&w, "agent") && !has_button(&w, "privateKeyPassphrase"));
		assert_eq!(has_button(&w, "via"), label != "Элемент 5");
	}
	click(
		&mut w,
		&["Отмена", "К началу", "upstreams", "1 · de", "＋ Поле"],
	);
	assert!(has_button(&w, "pool") && !has_button(&w, "address"));
	assert!(has_button(&w, "agent") && has_button(&w, "privateKeyPassphrase"));
	click(&mut w, &["Отмена", "Назад", "2 · fi", "＋ Поле"]);
	assert!(!has_button(&w, "pool") && !has_button(&w, "address"));
	assert!(!has_button(&w, "agent") && !has_button(&w, "privateKeyPassphrase"));
}

#[test]
fn explicit_anonymous_socks_and_password_only_dashboard() {
	let mut w = wizard(
		"listeners: [{name: socks-de,type: socks5,listen: '0.0.0.0:1081'}]\nupstreams: [{type: direct,name: local},{type: direct,name: other}]\ndashboard: {listen: '0.0.0.0:9091'}",
	);
	click(
		&mut w,
		&[
			"listeners",
			"1 · socks-de",
			"＋ Поле",
			"via",
			"＋ Элемент",
			"local",
			"К началу",
		],
	);
	assert!(crate::config::parse(w.value()).is_err());
	click(
		&mut w,
		&[
			"listeners",
			"1 · socks-de",
			"＋ Поле",
			"auth",
			"＋ Поле",
			"enabled",
			"Нет (false)",
		],
	);
	assert!(crate::config::parse(w.value()).is_ok());
	click(&mut w, &["Назад", "＋ Поле", "username", "Ввести значение"]);
	check_page(&w.input("proxy"));
	click(&mut w, &["Назад", "＋ Поле", "password", "Ввести значение"]);
	let secret = "SECRET, '}: value # ${HOME}";
	check_page(&w.input(secret));
	assert!(crate::config::parse(w.value()).is_err());
	click(
		&mut w,
		&[
			"Назад",
			"enabled",
			"Да (true)",
			"К началу",
			"dashboard",
			"＋ Поле",
			"auth",
			"＋ Поле",
			"password",
			"Ввести значение",
		],
	);
	check_page(&w.input("SECRET"));
	check_page(&press(&mut w, "К началу"));
	assert!(crate::config::parse(w.value()).is_ok());
	assert_eq!(
		w.value()["listeners"][0]["auth"]["password"].as_str(),
		Some(secret)
	);
	assert_eq!(
		w.value()["dashboard"]["auth"]["password"].as_str(),
		Some("SECRET")
	);
	let json = noyalib::to_string(w.value()).unwrap();
	assert_eq!(parse(&json).unwrap(), *w.value());
}

#[test]
fn multi_templates_fill_each_shared_input_once() {
	for name in ["Несколько SOCKS5 через SSH", "Несколько входов и туннель"]
	{
		let mut w = wizard("{}");
		click(&mut w, &["Шаблоны", name]);
		let mut passwords = 0;
		while w.waiting() {
			let prompt = w.page().text;
			let text = if prompt.contains("TELEGRAM_TOKEN") {
				assert!(prompt.contains("стартовые настройки Telegram"));
				"123:SECRET"
			} else if prompt.contains("TELEGRAM_ADMIN_ID") {
				"17"
			} else if prompt.contains("TUNNEL_TARGET") {
				"db.example.org:5432"
			} else if prompt.contains("PROXY_PASSWORD") {
				passwords += 1;
				"SECRET-'#"
			} else {
				"SECRET"
			};
			check_page(&w.input(text));
		}
		let cfg = crate::config::parse(w.value()).unwrap();
		assert_eq!(cfg.listeners.len(), 5);
		if passwords > 0 {
			assert_eq!(passwords, 1);
			for index in [1, 3] {
				assert_eq!(
					w.value()["listeners"][index]["auth"]["password"].as_str(),
					Some("SECRET-'#")
				);
			}
		} else {
			assert_eq!(cfg.names, ["de", "fi", "nl", "us"]);
			assert_eq!(cfg.listeners[4].route.via, [0, 1, 2, 3]);
			assert_eq!(w.value()["telegram"]["via"][0].as_str(), Some("fi"));
		}
	}
}

#[test]
fn https_relay_has_a_separate_hidden_password_and_requires_plain_vless_tls() {
	let mut w = wizard(
		"socks: {listen: '127.0.0.1:1080'}\nupstreams: [{type: vless, address: 'origin.invalid:443', uuid: 49ccf012-982f-477f-87cd-4735e12364f2}]",
	);
	click(&mut w, &["upstreams", "Элемент 1", "＋ Поле", "httpsRelay"]);
	for (key, value) in [("address", "edge.invalid:443"), ("ip", "192.0.2.1")] {
		click(&mut w, &["＋ Поле", key, "Ввести значение"]);
		check_page(&w.input(value));
		press(&mut w, "Назад");
	}
	click(&mut w, &["＋ Поле", "auth"]);
	for (key, value) in [("username", "test"), ("password", " SECRET:#' ")] {
		click(&mut w, &["＋ Поле", key, "Ввести значение"]);
		check_page(&w.input(value));
		check_page(&press(&mut w, "Назад"));
	}
	assert!(crate::config::parse(w.value()).is_ok());
	click(&mut w, &["Назад", "Назад", "＋ Поле"]);
	for key in ["flow", "reality", "turnRelay"] {
		assert!(!has_button(&w, key));
		assert!(w.input(key).text.contains("httpsRelay"));
	}
}

#[test]
fn turn_relay_blocks_alternative_transports_in_the_wizard() {
	let mut w = wizard(
		"socks: {listen: '127.0.0.1:1080'}\nupstreams: [{type: vless, address: 'origin.invalid:443', uuid: 49ccf012-982f-477f-87cd-4735e12364f2}]",
	);
	click(&mut w, &["upstreams", "Элемент 1", "＋ Поле", "turnRelay"]);
	click(&mut w, &["Назад", "＋ Поле"]);
	for key in ["flow", "reality", "httpsRelay"] {
		assert!(!has_button(&w, key));
		assert!(w.input(key).text.contains("turnRelay"));
	}
}

#[test]
fn turn_meeting_hides_the_link_and_excludes_manual_turn_settings() {
	let mut w = wizard(
		"listeners: [{name: app, type: turnUdp, turnRelay: {provider: vk, meetingLink: 'https://vk.com/call/join/SECRET'}}]",
	);
	click(&mut w, &["listeners", "1 · app", "turnRelay"]);
	check_page(&press(&mut w, "meetingLink"));
	click(&mut w, &["Назад", "＋ Поле"]);
	for key in ["auth", "ip", "caFile", "address", "transport"] {
		assert!(!has_button(&w, key));
		assert!(w.input(key).text.contains("meetingLink"));
	}
}

#[test]
fn ssh_agent_is_boolean_and_excludes_private_keys() {
	let mut w = wizard(
		"socks: {listen: '127.0.0.1:1080'}\nupstreams: [{type: ssh, host: ssh.example.org, username: test, serverHostKey: fixture}]",
	);
	click(&mut w, &["upstreams", "Элемент 1", "＋ Поле", "agent"]);
	assert!(!has_button(&w, "Раздел"));
	click(&mut w, &["Ввести значение"]);
	check_page(&w.input("SECRET"));
	assert!(w.waiting());
	w.input("true");
	assert_eq!(w.value()["upstreams"][0]["agent"].as_bool(), Some(true));
	assert!(crate::config::parse(w.value()).is_ok());
	click(&mut w, &["Назад", "＋ Поле"]);
	for key in ["privateKey", "privateKeyContent", "privateKeyPassphrase"] {
		assert!(!has_button(&w, key));
		assert!(w.input(key).text.contains("agent"));
		assert!(w.value()["upstreams"][0].get(key).is_none());
	}
	click(
		&mut w,
		&[
			"Отмена",
			"agent",
			"Нет (false)",
			"Назад",
			"＋ Поле",
			"privateKey",
			"Ввести значение",
		],
	);
	w.input("/path/to/key");
	click(&mut w, &["Назад", "agent"]);
	assert!(press(&mut w, "Да (true)").text.contains("privateKey"));
	assert_eq!(w.value()["upstreams"][0]["agent"].as_bool(), Some(false));
	press(&mut w, "Заменить YAML");
	assert!(w.input("true").text.contains("privateKey"));
	assert_eq!(w.value()["upstreams"][0]["agent"].as_bool(), Some(false));
	click(
		&mut w,
		&[
			"Отмена",
			"Назад",
			"privateKey",
			"Удалить",
			"Удалить",
			"agent",
			"Да (true)",
		],
	);
	assert_eq!(w.value()["upstreams"][0]["agent"].as_bool(), Some(true));
}

#[test]
fn ssh_inline_key_and_passphrase_are_literal_and_never_echoed() {
	let mut w = wizard(
		"socks: {listen: '127.0.0.1:1080'}\nupstreams: [{type: ssh, host: ssh.example.org, username: test}]",
	);
	click(
		&mut w,
		&[
			"upstreams",
			"Элемент 1",
			"＋ Поле",
			"privateKeyContent",
			"Ввести значение",
		],
	);
	let key = "-----BEGIN OPENSSH PRIVATE KEY-----\nSECRET\n-----END OPENSSH PRIVATE KEY-----\n";
	check_page(&w.input(key));
	click(&mut w, &["Назад", "＋ Поле"]);
	assert!(!has_button(&w, "privateKey"));
	assert!(!has_button(&w, "agent"));
	press(&mut w, "privateKeyPassphrase");
	assert!(!has_button(&w, "Да (true)") && !has_button(&w, "Список"));
	for secret in ["true", "01234", "  SECRET: # ${HOME}  "] {
		press(&mut w, "Ввести значение");
		check_page(&w.input(secret));
		assert_eq!(
			w.value()["upstreams"][0]["privateKeyPassphrase"].as_str(),
			Some(secret)
		);
	}
	press(&mut w, "Заменить YAML");
	check_page(&w.input("false"));
	assert!(w.waiting());
	check_page(&press(&mut w, "Отмена"));
	check_page(&press(&mut w, "Назад"));
	assert!(has_button(&w, "privateKeyPassphrase"));
	assert_eq!(
		w.value()["upstreams"][0]["privateKeyContent"].as_str(),
		Some(key)
	);
	assert_eq!(
		w.value()["upstreams"][0]["privateKeyPassphrase"].as_str(),
		Some("  SECRET: # ${HOME}  ")
	);
	assert!(crate::config::parse(w.value()).is_ok());
	assert_eq!(
		parse(&noyalib::to_string(w.value()).unwrap()).unwrap(),
		*w.value()
	);
}

#[test]
fn dedicated_sources_have_names_modes_and_typed_settings() {
	let mut w = wizard("mirror: {sources: {oci: {}}}");
	click(&mut w, &["mirror", "sources", "oci", "＋ Поле"]);
	check_page(&w.input("registry"));
	assert!(w.value()["mirror"]["sources"]["oci"]["registry"].is_mapping());
	click(&mut w, &["＋ Поле", "port", "Ввести значение"]);
	w.input("5443");
	let source = &w.value()["mirror"]["sources"]["oci"]["registry"];
	assert_eq!(source["port"].as_u64(), Some(5443));
	click(
		&mut w,
		&["Назад", "＋ Поле", "auth", "＋ Поле", "mode", "passthrough"],
	);
	assert_eq!(
		w.value()["mirror"]["sources"]["oci"]["registry"]["auth"]["mode"].as_str(),
		Some("passthrough")
	);
}

#[test]
fn web_template_values_survive_language_switches() {
	use crate::language::Language;
	let mut w = wizard("{}");
	Language::En.sync_scope(|| {
		click(&mut w, &["Templates", "Telegram WEB"]);
		assert!(w.input("https://invalid").text.contains("Enter a domain"));
		w.input("web.example.org");
		click(&mut w, &["auto", "Custom directory"]);
		w.input("/srv/public");
	});
	Language::Zh.sync_scope(|| {
		click(&mut w, &["https-lanes", "直连", "默认值"]);
		assert!(w.page().text.contains("草稿"));
	});
	let root = w.value();
	assert_eq!(root["upstreams"][0]["type"].as_str(), Some("direct"));
	assert_eq!(
		root["listeners"][0]["site"]["directory"].as_str(),
		Some("/srv/public")
	);
	assert!(root["listeners"][0].get("limits").is_none());
	noyalib::from_value::<crate::config::Config>(root).unwrap();
}
