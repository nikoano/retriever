use super::*;
use roxmltree::{Document, Node};
use serde::de::{MapAccess, Visitor};
use serde_json::value::RawValue;
use std::ops::Range;

// Восстановление опирается на конкретный ключ. При несовпадении не заменяем весь документ.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) enum Key {
	Docker(String, String),
	Json(Vec<String>),
	Toml(Vec<String>),
	Yaml(String),
	Nuget(String, String),
	Xml(String, String, String),
	Line(String, String),
	Netrc(String),
	Script,
}

impl Key {
	pub(super) fn label(&self) -> String {
		match self {
			Self::Json(keys) | Self::Toml(keys) => keys.join("."),
			Self::Yaml(path) => path.clone(),
			Self::Nuget(section, key) => format!("{section}/{key}"),
			Self::Docker(scope, key) => format!("proxies.{scope}.{key}"),
			Self::Xml(section, id, key) => format!("{section}/{id}/{key}"),
			Self::Line(section, key) if !section.is_empty() => format!("[{section}] {key}"),
			Self::Line(_, key) => key.clone(),
			Self::Script => "retriever.init.gradle".into(),
			Self::Netrc(host) => format!("machine {host}"),
		}
	}

	pub(super) fn edit(
		&self,
		source: &str,
		value: Option<&str>,
	) -> Result<(Option<String>, String)> {
		let bom = source.strip_prefix('\u{feff}').is_some();
		let text = source.trim_start_matches('\u{feff}');
		let nl = if text.contains("\r\n") || (text.is_empty() && cfg!(windows)) {
			"\r\n"
		} else {
			"\n"
		};
		let (old, mut out) = match self {
			Self::Json(keys) => json_field(
				text,
				&keys.iter().map(String::as_str).collect::<Vec<_>>(),
				value,
				nl,
			)?,
			Self::Toml(keys) => toml_field(text, keys, value, nl)?,
			Self::Yaml(path) => yaml_field(text, path, value, nl)?,
			Self::Nuget(section, key) => nuget(text, section, key, value, nl)?,
			Self::Docker(scope, key) => json_field(text, &["proxies", scope, key], value, nl)?,
			Self::Xml(section, id, key) => xml(text, section, id, key, value, nl)?,
			Self::Line(section, key) => line(text, section, key, value, nl)?,
			Self::Netrc(host) => netrc(text, host, value, nl)?,
			Self::Script => (
				(!text.is_empty()).then(|| text.to_owned()),
				value
					.unwrap_or_default()
					.replace("\r\n", "\n")
					.replace('\n', nl),
			),
		};
		if bom {
			out.insert(0, '\u{feff}');
		}
		Ok((old, out))
	}
}

fn replace(text: &str, range: Range<usize>, value: &str) -> String {
	let mut out = text.to_owned();
	out.replace_range(range, value);
	out
}
fn append(text: &str, pos: usize, line: &str, nl: &str) -> String {
	let sep = if pos > 0 && !text[..pos].ends_with('\n') {
		nl
	} else {
		""
	};
	replace(text, pos..pos, &format!("{sep}{line}{nl}"))
}

// RawValue сохраняет порядок, пробелы, экранирование и числа в чужих полях Docker.
struct Members;
impl<'de> Visitor<'de> for Members {
	type Value = Vec<(String, &'de RawValue)>;
	fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
		f.write_str("JSON object")
	}
	fn visit_map<A: MapAccess<'de>>(
		self,
		mut map: A,
	) -> std::result::Result<Self::Value, A::Error> {
		let mut entries = Vec::new();
		while let Some(pair) = map.next_entry()? {
			entries.push(pair)
		}
		Ok(entries)
	}
}

fn json_field(
	text: &str,
	keys: &[&str],
	value: Option<&str>,
	nl: &str,
) -> Result<(Option<String>, String)> {
	use serde::Deserializer;
	let text = if text.trim().is_empty() { "{}" } else { text };
	let mut parser = serde_json::Deserializer::from_str(text);
	let entries = (&mut parser).deserialize_map(Members).context(t(
		"Ожидается объект JSON в config.json",
		"Expected a JSON object in config.json",
		"config.json 中应为 JSON 对象",
	))?;
	parser.end().context(t(
		"Некорректный config.json",
		"Invalid config.json",
		"config.json 无效",
	))?;
	let mut found = entries
		.iter()
		.enumerate()
		.filter(|(_, (k, _))| k == keys[0]);
	let hit = found.next();
	ensure!(
		found.next().is_none(),
		t(
			"Повторяющийся ключ в config.json",
			"Duplicate key in config.json",
			"config.json 中存在重复键"
		)
	);
	let span = |raw: &RawValue| {
		let start = raw.get().as_ptr() as usize - text.as_ptr() as usize;
		start..start + raw.get().len()
	};
	if let Some((i, (_, raw))) = hit {
		let mut r = span(raw);
		let old = if keys.len() > 1 {
			let (old, inner) = json_field(raw.get(), &keys[1..], value, nl)?;
			// После отката пустой объект репозитория нарушает схему Composer.
			let composer = matches!(keys, ["packagist.org", _] | [_, "password" | "username"]);
			if value.is_some()
				|| !composer
				|| !inner
					.chars()
					.all(|c| c.is_whitespace() || c == '{' || c == '}')
			{
				return Ok((old, replace(text, r, &inner)));
			}
			let Some(old) = old else {
				return Ok((None, text.into()));
			};
			old
		} else {
			serde_json::from_str::<String>(raw.get()).context(t(
				"Значение JSON должно быть строкой",
				"JSON value must be a string",
				"JSON 值必须是字符串",
			))?
		};
		let new = if let Some(v) = value {
			serde_json::to_string(v)?
		} else {
			if i == 0 {
				r.start = text.find('{').unwrap() + 1;
				if entries.len() > 1 {
					r.end += text[r.end..].find(',').unwrap() + 1;
				}
			} else {
				r.start = span(entries[i - 1].1).end;
			}
			String::new()
		};
		return Ok((Some(old), replace(text, r, &new)));
	}
	let Some(v) = value else {
		return Ok((None, text.into()));
	};
	let mut json = serde_json::Value::String(v.into());
	for k in keys[1..].iter().rev() {
		json = serde_json::json!({(*k):json});
	}
	let pos = entries
		.last()
		.map(|(_, r)| span(r).end)
		.unwrap_or_else(|| text.find('{').unwrap() + 1);
	let comma = if entries.is_empty() { "" } else { "," };
	let pad = if text.contains('\n') {
		format!("{nl}{}", "\t".repeat(4usize.saturating_sub(keys.len())))
	} else {
		String::new()
	};
	let insert = format!("{comma}{pad}{}: {json}", serde_json::to_string(keys[0])?);
	Ok((None, replace(text, pos..pos, &insert)))
}

fn child<'a, 'b>(parent: Node<'a, 'b>, tag: &str) -> Result<Option<Node<'a, 'b>>> {
	let mut nodes = parent
		.children()
		.filter(|n| n.is_element() && n.tag_name().name() == tag);
	let first = nodes.next();
	ensure!(
		nodes.next().is_none(),
		tr!(
			"Повторяющийся элемент Maven {tag}",
			"Duplicate Maven element {tag}",
			"Maven 元素 {tag} 重复"
		)
	);
	Ok(first)
}

fn insert_xml(
	text: &str,
	node: Node<'_, '_>,
	entry: String,
	nl: &str,
	depth: usize,
) -> Result<String> {
	let r = node.range();
	let body = &text[r.clone()];
	let pad = "\t".repeat(depth);
	let add = format!("{nl}{pad}\t{entry}{nl}{pad}");
	if body.ends_with("/>") {
		return Ok(replace(
			text,
			r.end - 2..r.end,
			&format!(">{add}</{}>", node.tag_name().name()),
		));
	}
	let pos = r.start
		+ body
			.rfind("</")
			.context(t("Некорректный XML", "Invalid XML", "XML 无效"))?;
	Ok(replace(text, pos..pos, &add))
}

fn xml(
	text: &str,
	section: &str,
	id: &str,
	key: &str,
	value: Option<&str>,
	nl: &str,
) -> Result<(Option<String>, String)> {
	let text = if text.trim().is_empty() {
		"<settings></settings>"
	} else {
		text
	};
	let doc = Document::parse(text).context(t(
		"Некорректный settings.xml",
		"Invalid settings.xml",
		"settings.xml 无效",
	))?;
	let root = doc.root_element();
	ensure!(
		root.tag_name().name() == "settings" && text[root.range()].starts_with("<settings"),
		t(
			"Нужен Maven settings.xml",
			"Maven settings.xml required",
			"需要 Maven settings.xml"
		)
	);
	let tag = match section {
		"proxies" => "proxy",
		"mirrors" => "mirror",
		"servers" => "server",
		_ => anyhow::bail!(t(
			"Неизвестный раздел Maven",
			"Unknown Maven section",
			"未知 Maven 部分"
		)),
	};
	let escaped = value
		.unwrap_or_default()
		.replace('&', "&amp;")
		.replace('<', "&lt;")
		.replace('>', "&gt;");
	let field = format!("<{key}>{escaped}</{key}>");
	let record = format!("<{tag}><id>{id}</id>{field}</{tag}>");
	let Some(list) = child(root, section)? else {
		return Ok((
			None,
			insert_xml(
				text,
				root,
				format!("<{section}>{record}</{section}>"),
				nl,
				0,
			)?,
		));
	};
	let mut hit = None;
	for item in list
		.children()
		.filter(|n| n.is_element() && n.tag_name().name() == tag)
	{
		let current = child(item, "id")?
			.and_then(|n| n.text())
			.unwrap_or_default()
			.trim();
		if current == id {
			ensure!(
				hit.is_none(),
				t(
					"Повторяющийся id в settings.xml",
					"Duplicate id in settings.xml",
					"settings.xml 中的 id 重复"
				)
			);
			hit = Some(item);
		}
	}
	let Some(item) = hit else {
		return Ok((None, insert_xml(text, list, record, nl, 1)?));
	};
	let Some(node) = child(item, key)? else {
		return Ok((None, insert_xml(text, item, field, nl, 2)?));
	};
	ensure!(
		node.children().all(|n| n.is_text()) && node.attributes().len() == 0,
		t(
			"Сложный элемент XML оставлен без изменений",
			"Complex XML element left unchanged",
			"复杂的 XML 元素保持不变"
		)
	);
	let old = node.text().unwrap_or_default().to_owned();
	let mut range = node.range();
	if value.is_none()
		&& item.children().all(|n| {
			n == node
				|| n.has_tag_name("id")
				|| (n.is_text() && n.text().unwrap_or_default().trim().is_empty())
		}) {
		range = item.range()
	}
	Ok((
		Some(old),
		replace(text, range, if value.is_some() { &field } else { "" }),
	))
}

fn line(
	text: &str,
	section: &str,
	key: &str,
	value: Option<&str>,
	nl: &str,
) -> Result<(Option<String>, String)> {
	let mut pos = 0;
	let mut inside = section.is_empty();
	let mut insert = text.len();
	let mut seen = false;
	let mut hit = None;
	let mut continuation = false;
	for raw in text.split_inclusive('\n') {
		let start = pos;
		pos += raw.len();
		let s = raw.trim();
		if s.is_empty() || s.starts_with(['#', ';', '!']) {
			continue;
		}
		if continuation {
			continuation = s.ends_with('\\');
			continue;
		}
		continuation = s.ends_with('\\');
		if !section.is_empty() && s.starts_with('[') {
			if inside {
				insert = start
			}
			inside = s
				.split_once(']')
				.is_some_and(|(name, _)| name[1..].trim().eq_ignore_ascii_case(section));
			if inside {
				seen = true;
				insert = text.len()
			}
			continue;
		}
		if !inside {
			continue;
		}
		let end = s.find(['=', ' ', '\t']).unwrap_or(s.len());
		let mut name = &s[..end];
		if key.starts_with("systemProp.")
			|| key.starts_with("retrieverMirror.")
			|| section == "global"
		{
			name = name.split(':').next().unwrap();
		}
		if !name.eq_ignore_ascii_case(key) {
			continue;
		}
		ensure!(
			!continuation && hit.is_none() && s.len() > name.len(),
			tr!(
				"Повторяющийся или многострочный параметр {key}",
				"Duplicate or multiline setting {key}",
				"设置 {key} 重复或跨多行"
			)
		);
		let tail = s[name.len()..].trim_start();
		let tail = tail.strip_prefix(['=', ':']).unwrap_or(tail).trim_start();
		let from = start + raw.len() - raw.trim_start().len() + s.len() - tail.len();
		let comment = tail
			.match_indices(['#', ';'])
			.find(|(i, _)| *i > 0 && tail[..*i].ends_with(char::is_whitespace))
			.map(|(i, _)| i)
			.unwrap_or(tail.len());
		let old = tail[..comment].trim_end();
		let range = if value.is_some() {
			from..from + old.len()
		} else if comment < tail.len() {
			start..from + comment
		} else {
			start..pos
		};
		hit = Some((old.to_string(), range));
	}
	if let Some((old, r)) = hit {
		return Ok((Some(old), replace(text, r, value.unwrap_or_default())));
	}
	let Some(v) = value else {
		return Ok((None, text.into()));
	};
	let header = if section.is_empty() || seen {
		String::new()
	} else {
		format!("[{section}]{nl}")
	};
	let indent = if section.is_empty() { "" } else { "\t" };
	Ok((
		None,
		append(text, insert, &format!("{header}{indent}{key}={v}"), nl),
	))
}

fn netrc(
	text: &str,
	host: &str,
	value: Option<&str>,
	nl: &str,
) -> Result<(Option<String>, String)> {
	let mut pos = 0;
	let mut found = None;
	for raw in text.split_inclusive('\n') {
		let s = raw.trim();
		if !s.is_empty() && !s.starts_with('#') {
			let words = s.split_whitespace().collect::<Vec<_>>();
			ensure!(
				matches!(words.as_slice(), ["machine", _, "login", _, "password", _]),
				t(
					"Сложный формат netrc. Сохраните данные для зеркала вручную",
					"Complex netrc format. Save the mirror credentials manually",
					"netrc 格式复杂。请手动保存镜像凭据"
				)
			);
			if words[1] == host {
				ensure!(
					found.is_none(),
					t(
						"Повторяющийся адрес в netrc",
						"Duplicate address in netrc",
						"netrc 中存在重复地址"
					)
				);
				let end = pos
					+ if value.is_some() {
						raw.trim_end().len()
					} else {
						raw.len()
					};
				found = Some((raw.trim_end().to_owned(), pos..end));
			}
		}
		pos += raw.len();
	}
	if let Some((old, r)) = found {
		return Ok((Some(old), replace(text, r, value.unwrap_or_default())));
	}
	Ok((None, append(text, pos, value.unwrap_or_default(), nl)))
}

impl FilePlan {
	pub(super) fn current(&self, tool: Tool, scope: &str) -> Result<BTreeMap<String, Setting>> {
		let mut rows = BTreeMap::new();
		let Some(text) = self.body.as_deref().filter(|s| !s.trim().is_empty()) else {
			return Ok(rows);
		};
		let mut show = |key: Key, value: &str| {
			rows.insert(
				key.label(),
				Setting {
					current: Some(key.display_value(value, true)),
					proposed: None,
				},
			);
		};
		let line = |section: &str, name: &str| Key::Line(section.into(), name.into());
		let toml = |path: &str| Key::Toml(path.split('.').map(str::to_owned).collect());
		let keys = match tool {
			Tool::Docker => ["httpProxy", "httpsProxy", "allProxy", "noProxy"]
				.into_iter()
				.map(|key| Key::Docker(scope.into(), key.into()))
				.collect(),
			Tool::Gradle => [
				"http.proxyHost",
				"http.proxyPort",
				"https.proxyHost",
				"https.proxyPort",
				"http.nonProxyHosts",
				"socksProxyHost",
				"socksProxyPort",
				"socksNonProxyHosts",
			]
			.into_iter()
			.map(|key| line("", &format!("systemProp.{key}")))
			.collect(),
			Tool::Maven => {
				let doc = Document::parse(text).context(t(
					"Некорректный settings.xml",
					"Invalid settings.xml",
					"settings.xml 无效",
				))?;
				let root = doc.root_element();
				for (section, tag, fields) in [
					("mirrors", "mirror", &["mirrorOf", "url"][..]),
					(
						"proxies",
						"proxy",
						&["active", "protocol", "host", "port", "nonProxyHosts"][..],
					),
				] {
					let Some(list) = child(root, section)? else {
						continue;
					};
					for entry in list.children().filter(|n| n.tag_name().name() == tag) {
						let id = child(entry, "id")?
							.and_then(|n| n.text())
							.unwrap_or_default()
							.trim();
						for &name in fields {
							if let Some(v) = child(entry, name)?.and_then(|n| n.text()) {
								show(Key::Xml(section.into(), id.into(), name.into()), v);
							}
						}
					}
				}
				return Ok(rows);
			}
			Tool::Pip => vec![line("global", "index-url"), line("global", "proxy")],
			Tool::Npm | Tool::Pnpm => ["registry", "proxy", "https-proxy", "noproxy"]
				.into_iter()
				.map(|key| line("", key))
				.collect(),
			Tool::Git => vec![line("http", "proxy")],
			Tool::Yarn => ["npmRegistryServer", "httpProxy", "httpsProxy"]
				.into_iter()
				.map(|k| Key::Yaml(k.into()))
				.collect(),
			Tool::Bun => vec![toml("install.registry")],
			Tool::Uv => vec![toml("index-url")],
			Tool::Cargo => [
				"source.crates-io.replace-with",
				"source.retriever.registry",
				"registries.retriever.index",
				"http.proxy",
			]
			.into_iter()
			.map(toml)
			.collect(),
			Tool::Go => vec![line("", "GOPROXY")],
			Tool::Nuget => {
				let doc = Document::parse(text).context(t(
					"Проверьте NuGet.Config",
					"Check NuGet.Config",
					"请检查 NuGet.Config",
				))?;
				if let Some(sources) = child(doc.root_element(), "packageSources")? {
					for node in sources.children().filter(|n| n.has_tag_name("add")) {
						if let (Some(key), Some(value)) =
							(node.attribute("key"), node.attribute("value"))
						{
							show(Key::Nuget("packageSources".into(), key.into()), value);
						}
					}
				}
				vec![
					Key::Nuget("config".into(), "http_proxy".into()),
					Key::Nuget("config".into(), "no_proxy".into()),
				]
			}
			Tool::Composer => vec![Key::Json(vec![
				"repositories".into(),
				"packagist.org".into(),
				"url".into(),
			])],
			Tool::Gems => vec![
				Key::Yaml(":sources".into()),
				Key::Yaml(":http_proxy".into()),
			],
			Tool::Bundler => vec![Key::Yaml("BUNDLE_MIRROR__HTTPS://RUBYGEMS__ORG/".into())],
		};
		for key in keys {
			if let Some(value) = key.edit(text, None)?.0 {
				show(key, &value);
			}
		}
		Ok(rows)
	}

	// Maven выбирает первое точное совпадение central и первый активный прокси.
	// Старую запись сохраняем, переключение предлагаем отдельной правкой.
	pub(super) fn maven_switch(&mut self, section: &str, desired: &str) -> Result<()> {
		let Some(text) = self.body.as_deref().filter(|s| !s.trim().is_empty()) else {
			return Ok(());
		};
		let doc = Document::parse(text).context(t(
			"Некорректный settings.xml",
			"Invalid settings.xml",
			"settings.xml 无效",
		))?;
		let Some(list) = child(doc.root_element(), section)? else {
			return Ok(());
		};
		let mut changes = Vec::new();
		for entry in list.children().filter(|n| n.is_element()) {
			if entry.tag_name().name()
				!= if section == "mirrors" {
					"mirror"
				} else {
					"proxy"
				} {
				continue;
			}
			let id = child(entry, "id")?
				.and_then(|n| n.text())
				.unwrap_or_default()
				.trim();
			if id == desired {
				continue;
			}
			let (key, value) = if section == "mirrors" {
				let pattern = child(entry, "mirrorOf")?
					.and_then(|n| n.text())
					.unwrap_or_default()
					.trim();
				if pattern != "central" {
					continue;
				}
				("mirrorOf", "!central")
			} else {
				if child(entry, "active")?
					.and_then(|n| n.text())
					.is_some_and(|s| s.trim().eq_ignore_ascii_case("false"))
				{
					continue;
				}
				("active", "false")
			};
			ensure!(
				!id.is_empty()
					&& id
						.chars()
						.all(|c| c.is_ascii_alphanumeric() || ".-_".contains(c)),
				t(
					"Проверьте id действующего зеркала или прокси Maven",
					"Check the active Maven mirror or proxy ID",
					"请检查当前 Maven 镜像或代理的 ID"
				)
			);
			changes.push((id.to_string(), key, value));
		}
		for (id, key, value) in changes {
			self.set(
				Key::Xml(section.into(), id, key.into()),
				value.into(),
				false,
			)?;
			if let Some(c) = self.changes.last_mut() {
				c.selected = false;
			}
		}
		Ok(())
	}
}

fn toml_field(
	text: &str,
	keys: &[String],
	value: Option<&str>,
	nl: &str,
) -> Result<(Option<String>, String)> {
	use toml_edit::{DocumentMut, Item, Table, Value};
	let mut doc = text.parse::<DocumentMut>().map_err(|_| {
		anyhow::anyhow!(t(
			"Проверьте синтаксис TOML",
			"Check TOML syntax",
			"请检查 TOML 语法"
		))
	})?;
	let (key, parents) =
		keys.split_last()
			.context(t("Нет ключа TOML", "Missing TOML key", "缺少 TOML 键"))?;
	let mut table = doc.as_table_mut();
	for k in parents {
		if !table.contains_key(k) {
			if value.is_none() {
				return Ok((None, text.into()));
			}
			let mut new = Table::new();
			new.set_implicit(true);
			table.insert(k, Item::Table(new));
		}
		table = table.get_mut(k).and_then(Item::as_table_mut).context(t(
			"Ожидалась таблица TOML",
			"Expected a TOML table",
			"需要 TOML 表",
		))?;
	}
	let old = table
		.get(key)
		.map(|item| {
			let mut v = item
				.as_value()
				.context(t(
					"Ожидалось значение TOML",
					"Expected a TOML value",
					"需要 TOML 值",
				))?
				.clone();
			v.decor_mut().clear();
			Ok::<_, anyhow::Error>(v.to_string())
		})
		.transpose()?;
	if let Some(v) = value {
		let mut new = v.parse::<Value>().map_err(|_| {
			anyhow::anyhow!(t(
				"Проверьте значение TOML",
				"Check the TOML value",
				"请检查 TOML 值"
			))
		})?;
		if let Some(previous) = table.get(key).and_then(Item::as_value) {
			*new.decor_mut() = previous.decor().clone();
			if let Some(inline) = previous.as_inline_table() {
				ensure!(
					inline.iter().all(|(k, _)| matches!(k, "url" | "token")),
					t(
						"У реестра есть дополнительные параметры. Проверьте конфиг вручную",
						"Registry has additional settings. Check the configuration manually",
						"仓库有额外设置。请手动检查配置"
					)
				);
			}
		}
		table.insert(key, Item::Value(new));
	} else {
		table.remove(key);
		if table.is_empty()
			&& parents.len() == 2
			&& matches!(parents[0].as_str(), "source" | "registries")
		{
			table.set_implicit(true);
		}
	}
	Ok((old, doc.to_string().replace("\r\n", "\n").replace('\n', nl)))
}

fn yaml_field(
	text: &str,
	path: &str,
	value: Option<&str>,
	nl: &str,
) -> Result<(Option<String>, String)> {
	let mut doc = noyalib::cst::parse_document(text).map_err(|_| {
		anyhow::anyhow!(t(
			"Проверьте синтаксис YAML",
			"Check YAML syntax",
			"请检查 YAML 语法"
		))
	})?;
	let old = doc
		.as_value()
		.get_path(path)
		.map(serde_json::to_string)
		.transpose()?;
	if let Some(v) = value {
		let val = serde_json::from_str::<noyalib::Value>(v)?;
		doc.set_path(path, &val).map_err(|_| {
			anyhow::anyhow!(tr!(
				"Не удалось безопасно изменить параметр YAML {path}",
				"Could not safely edit YAML setting {path}",
				"无法安全地修改 YAML 设置 {path}"
			))
		})?;
	} else if old.is_some() {
		doc.remove(path).map_err(|_| {
			anyhow::anyhow!(tr!(
				"Не удалось безопасно удалить параметр YAML {path}",
				"Could not safely remove YAML setting {path}",
				"无法安全地删除 YAML 设置 {path}"
			))
		})?;
	}
	Ok((old, doc.to_string().replace("\r\n", "\n").replace('\n', nl)))
}

fn nuget(
	text: &str,
	section: &str,
	key: &str,
	value: Option<&str>,
	nl: &str,
) -> Result<(Option<String>, String)> {
	let text = if text.trim().is_empty() {
		"<configuration></configuration>"
	} else {
		text
	};
	let doc = Document::parse(text).context(t(
		"Проверьте NuGet.Config",
		"Check NuGet.Config",
		"请检查 NuGet.Config",
	))?;
	let mut node = doc.root_element();
	ensure!(
		node.has_tag_name("configuration"),
		t(
			"Нужен NuGet.Config",
			"NuGet.Config required",
			"需要 NuGet.Config"
		)
	);
	let escape = |s: &str| {
		s.replace('&', "&amp;")
			.replace('<', "&lt;")
			.replace('>', "&gt;")
			.replace('"', "&quot;")
	};
	let val = escape(value.unwrap_or_default());
	let tags = section.split('/').collect::<Vec<_>>();
	let mut entry = format!(r#"<add key="{key}" value="{val}" />"#);
	for (i, tag) in tags.iter().enumerate() {
		if let Some(next) = child(node, tag)? {
			node = next;
		} else {
			if value.is_none() {
				return Ok((None, text.into()));
			}
			for name in tags[i..].iter().rev() {
				entry = format!("<{name}>{entry}</{name}>");
			}
			return Ok((None, insert_xml(text, node, entry, nl, i)?));
		}
	}
	let mut matches = node.children().filter(|n| {
		n.has_tag_name("add")
			&& n.attribute("key")
				.is_some_and(|s| s.eq_ignore_ascii_case(key))
	});
	let Some(item) = matches.next() else {
		if value.is_none() {
			return Ok((None, text.into()));
		}
		return Ok((None, insert_xml(text, node, entry, nl, tags.len())?));
	};
	ensure!(
		matches.next().is_none(),
		tr!(
			"Повторяющийся параметр NuGet {key}",
			"Duplicate NuGet setting {key}",
			"NuGet 设置 {key} 重复"
		)
	);
	let attr = item.attribute_node("value").context(t(
		"Отсутствует значение NuGet",
		"Missing NuGet value",
		"缺少 NuGet 值",
	))?;
	let out = if value.is_some() {
		replace(text, attr.range_value(), &val.replace('\'', "&apos;"))
	} else {
		replace(text, item.range(), "")
	};
	Ok((Some(attr.value().to_owned()), out))
}
