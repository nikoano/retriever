use std::io::{self, Read, Write};

use anyhow::{Context, Result, ensure};
use flate2::read::GzDecoder;
use lol_html::{HtmlRewriter, MemorySettings, Settings, element};
use serde_json::{Value, json};
use url::Position;

use super::{HELM_LOCAL, METADATA_LIMIT, Metadata, Route, composer_zip, release_path, safe_origin};

#[derive(Default)]
struct Output(Vec<u8>);

impl Write for Output {
	fn write(&mut self, data: &[u8]) -> io::Result<usize> {
		if data.len() > METADATA_LIMIT - self.0.len() {
			return Err(io::Error::other("metadata too large"));
		}
		self.0.extend_from_slice(data);
		Ok(data.len())
	}

	fn flush(&mut self) -> io::Result<()> {
		Ok(())
	}
}

pub(crate) fn encode_json(doc: &Value) -> Result<Vec<u8>> {
	let mut out = Output::default();
	serde_json::to_writer(&mut out, doc)?;
	Ok(out.0)
}

pub(crate) fn npm(doc: &mut Value, mut map: impl FnMut(&str) -> Result<String>) -> Result<()> {
	let mut update = |version: &mut Value| -> Result<()> {
		if let Some(Value::String(link)) = version.pointer_mut("/dist/tarball") {
			*link = map(link)?;
		}
		Ok(())
	};
	update(doc)?;
	if let Some(versions) = doc.get_mut("versions").and_then(Value::as_object_mut) {
		for version in versions.values_mut() {
			update(version)?;
		}
	}
	Ok(())
}

pub(crate) fn pypi(doc: &mut Value, mut map: impl FnMut(&str) -> Result<String>) -> Result<()> {
	if let Some(files) = doc.get_mut("files").and_then(Value::as_array_mut) {
		for file in files {
			if let Some(Value::String(link)) = file.get_mut("url") {
				*link = map(link)?;
			}
		}
	}
	Ok(())
}

pub(crate) fn pypi_html(
	body: &[u8],
	mut map: impl FnMut(&str) -> Result<Option<String>>,
) -> Result<Vec<u8>> {
	std::str::from_utf8(body)?;
	let settings = Settings::new()
		.with_memory_settings(MemorySettings::new().with_max_allowed_memory_usage(METADATA_LIMIT))
		.append_element_content_handler(element!(
			"a[href], area[href], link[href], base[href]",
			|el| {
				let raw = el.get_attribute("href").context("нет href")?;
				// lol_html возвращает атрибут с HTML-сущностями и не экранирует амперсанды при записи.
				if let Some(url) = map(&html_escape::decode_html_entities(&raw))? {
					el.set_attribute("href", &html_escape::encode_double_quoted_attribute(&url))?;
				}
				Ok(())
			}
		));
	let mut out = Output::default();
	let mut result = Ok(());
	let mut html = HtmlRewriter::new(settings, |chunk: &[u8]| {
		if result.is_ok() {
			result = out.write_all(chunk);
		}
	});
	html.write(body)?;
	html.end()?;
	result?;
	Ok(out.0)
}

pub(crate) fn nuget(
	doc: &mut Value,
	mut visit: impl FnMut(&str, &mut String) -> Result<()>,
) -> Result<()> {
	fn walk(
		v: &mut Value,
		key: &str,
		visit: &mut impl FnMut(&str, &mut String) -> Result<()>,
	) -> Result<()> {
		match v {
			Value::Object(entries) => {
				for (key, value) in entries {
					walk(value, key, visit)?;
				}
			}
			Value::Array(arr) => {
				for item in arr {
					walk(item, "", visit)?;
				}
			}
			Value::String(link) => visit(key, link)?,
			_ => (),
		}
		Ok(())
	}
	walk(doc, "", &mut visit)
}

pub(crate) fn helm(
	body: &[u8],
	filter: bool,
	mut map: impl FnMut(&str) -> Result<String>,
) -> Result<Vec<u8>> {
	use noyalib::Value;
	let mut index: Value = noyalib::from_slice(body)?;
	let entries = index
		.get_mut("entries")
		.and_then(Value::as_mapping_mut)
		.context("нет entries в index.yaml")?;
	for versions in entries.values_mut() {
		let versions = versions
			.as_sequence_mut()
			.context("ожидался список версий")?;
		for chart in versions.iter_mut() {
			let Some(Value::Sequence(urls)) = chart.get_mut("urls") else {
				continue;
			};
			for url in std::mem::take(urls) {
				match url
					.as_str()
					.context("ожидалась ссылка на чарт")
					.and_then(&mut map)
				{
					Ok(mapped) => urls.push(Value::String(mapped)),
					Err(_) if filter => (),
					Err(e) => return Err(e),
				}
			}
		}
		if filter {
			versions.retain(|v| {
				v.get("urls")
					.and_then(Value::as_sequence)
					.is_some_and(|urls| !urls.is_empty())
			});
		}
	}
	// Индекс уже представлен как Value, повторная сериализация через Serde копирует дерево.
	let yaml = noyalib::to_string_value(&index)?;
	ensure!(yaml.len() <= METADATA_LIMIT, "metadata too large");
	Ok(yaml.into_bytes())
}

impl Route {
	pub fn may_rewrite(&self) -> bool {
		self.metadata.is_some()
	}

	pub fn needs_rewrite(&self, content_type: &str) -> bool {
		match self.metadata {
			None => false,
			Some(Metadata::Npm) => content_type.contains("json"),
			Some(_) => true,
		}
	}

	pub fn rewrite(&self, body: &[u8], content_type: &str, public_base: &str) -> Result<Vec<u8>> {
		ensure!(
			body.len() <= METADATA_LIMIT,
			"слишком большой ответ с метаданными"
		);
		// NuGet возвращает gzip для registration5-gz даже при Accept-Encoding: identity.
		let mut unpacked = Vec::new();
		let body = if body.starts_with(&[0x1f, 0x8b]) {
			GzDecoder::new(body)
				.take(METADATA_LIMIT as u64 + 1)
				.read_to_end(&mut unpacked)?;
			ensure!(
				unpacked.len() <= METADATA_LIMIT,
				"слишком большой ответ после распаковки"
			);
			&unpacked[..]
		} else {
			body
		};

		let format = self.metadata.context("это не метаданные")?;
		match format {
			Metadata::Helm => return self.rewrite_helm(body, public_base),
			Metadata::PyPi
				if !content_type.contains("json") && !body.trim_ascii_start().starts_with(b"{") =>
			{
				return pypi_html(body, |link| {
					let Ok(url) = self.url.join(link) else {
						return Ok(None);
					};
					let known = match url.host_str() {
						Some("pypi.org") => url.path().starts_with("/simple/"),
						Some("files.pythonhosted.org") => url.path().starts_with("/packages/"),
						_ => false,
					};
					Ok((known
						&& url.scheme() == "https"
						&& url.port().is_none()
						&& url.username().is_empty()
						&& url.password().is_none())
					.then(|| format!("{public_base}/pypi{}", &url[Position::BeforePath..])))
				});
			}
			_ => (),
		}
		let mut doc: Value = serde_json::from_slice(body)?;
		match format {
			Metadata::Npm => npm(&mut doc, |link| {
				let url = self.url.join(link)?;
				ensure!(url.origin() == self.base.origin(), "архив npm вне реестра");
				Ok(format!("{public_base}/npm{}", &url[Position::BeforePath..]))
			})?,
			Metadata::PyPi => pypi(&mut doc, |link| {
				let url = self.url.join(link)?;
				ensure!(
					url.host_str() == Some("files.pythonhosted.org")
						&& url.path().starts_with("/packages/"),
					"файл PyPI вне репозитория"
				);
				Ok(format!(
					"{public_base}/pypi{}",
					&url[Position::BeforePath..]
				))
			})?,
			Metadata::Cargo => {
				doc = json!({"dl":format!("{public_base}/cargo/crates/{{crate}}/{{crate}}-{{version}}.crate"),"auth-required":self.authenticated});
			}
			Metadata::NuGet => nuget(&mut doc, |_, link| {
				for (prefix, route) in [
					("https://api.nuget.org/", "nuget"),
					("https://azuresearch-usnc.nuget.org/", "nuget/search"),
					("https://azuresearch-ussc.nuget.org/", "nuget/search"),
				] {
					if let Some(path) = link.strip_prefix(prefix) {
						*link = format!("{public_base}/{route}/{path}");
						break;
					}
				}
				Ok(())
			})?,
			Metadata::Composer => rewrite_composer(&mut doc, public_base),
			Metadata::Helm => unreachable!(),
		}
		encode_json(&doc)
	}

	fn rewrite_helm(&self, body: &[u8], public_base: &str) -> Result<Vec<u8>> {
		let name = self
			.source
			.strip_prefix("helm-")
			.context("неизвестный репозиторий Helm")?;
		let local = format!("{public_base}/helm/{name}/");
		helm(body, true, |link| {
			let remote = self.url.join(link)?;
			ensure!(
				safe_origin(&remote) && remote.query().is_none(),
				"недопустимая ссылка на чарт"
			);
			if let Some(path) = remote.as_str().strip_prefix(self.base.as_str()) {
				return Ok(
					if path.starts_with("github/") || path.starts_with("releases/") {
						format!("{local}{HELM_LOCAL}{path}")
					} else {
						format!("{local}{path}")
					},
				);
			}
			ensure!(
				remote.host_str() == Some("github.com")
					&& remote.port().is_none()
					&& release_path(remote.path()),
				"чарт вне репозитория"
			);
			Ok(format!("{local}github{}", remote.path()))
		})
	}
}

fn rewrite_composer(doc: &mut Value, local: &str) {
	if let Some(root) = doc
		.as_object_mut()
		.filter(|v| v.contains_key("metadata-url"))
	{
		root.insert(
			"metadata-url".into(),
			Value::String(format!("{local}/composer/p2/%package%.json")),
		);
		for k in [
			"providers-url",
			"providers-api",
			"metadata-changes-url",
			"notify-batch",
			"search",
			"list",
		] {
			root.remove(k);
		}
		if let Some(Value::Object(filter)) = root.get_mut("filter") {
			filter.insert(
				"summary-url".into(),
				Value::String(format!("{local}/composer/lists/all/summary.json")),
			);
		}
	}
	if let Some(groups) = doc.get_mut("packages").and_then(Value::as_object_mut) {
		for versions in groups.values_mut().filter_map(Value::as_array_mut) {
			for v in versions {
				if let Some(Value::String(link)) = v.pointer_mut("/dist/url")
					&& let Some(path) = link.strip_prefix("https://api.github.com/")
					&& composer_zip(path)
				{
					*link = format!("{local}/composer/github/{path}");
				}
			}
		}
	}
}
