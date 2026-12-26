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
	for (label, key) in page.rows.iter().flatten() {
		assert!(!label.contains("SECRET") && !key.contains("SECRET"));
		assert!(key.is_ascii() && key.len() <= 38);
		assert!(key.starts_with("w-") || key.starts_with("draft-") || key == "config");
	}
}

#[test]
fn templates_are_literal_cancelable_and_complete() {
	for (label, _) in TEMPLATES {
		let mut w = wizard("{}");
		click(&mut w, &["Шаблоны", label]);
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
			"← Назад",
			"＋ Поле",
			"uuid",
			"Ввести значение",
		],
	);
	assert!(w.waiting());
	let secret = "true";
	w.input(secret);
	click(
		&mut w,
		&["← Назад", "＋ Поле", "address", "Ввести значение"],
	);
	w.input("example.org:443");
	assert_eq!(w.value()["upstreams"][0]["type"].as_str(), Some("vless"));
	assert_eq!(w.value()["upstreams"][0]["uuid"].as_str(), Some(secret));
	assert_eq!(
		w.value()["upstreams"][0]["address"].as_str(),
		Some("example.org:443")
	);
	click(&mut w, &["← Назад", "Удалить"]);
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
	check_page(&press(&mut w, "← Назад"));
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
			"← Назад",
			"Элемент 9",
			"Удалить",
			"Удалить",
		],
	);
	assert_eq!(
		w.value()["telegram"]["admins"].as_sequence().unwrap().len(),
		8
	);
	click(
		&mut w,
		&["← Назад", "＋ Поле", "notifications", "Да (true)"],
	);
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
	assert!(w.input(&fragment).text.contains(LIMIT));
	assert!(w.waiting());
	assert_eq!(w.value()["telegram"]["admins"][0].as_u64(), Some(42));
	let mut w = wizard("socks: {listen: SECRET}");
	click(&mut w, &["socks", "listen", "Ввести значение"]);
	assert!(w.input(&"x".repeat(MAX_BYTES)).text.contains(LIMIT));
	assert_eq!(w.value()["socks"]["listen"].as_str(), Some("SECRET"));
}
