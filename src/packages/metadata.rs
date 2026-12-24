use std::{
	io::{self, Read, Write},
	sync::LazyLock,
};

use anyhow::{Context, Result, ensure};
use flate2::read::GzDecoder;
use serde_json::{Value, json};

use super::{METADATA_LIMIT, Metadata, Route, composer_zip, release_path};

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

		match self.metadata.context("это не метаданные")? {
			Metadata::Helm => self.rewrite_helm(body, public_base),
			Metadata::PyPi
				if !content_type.contains("json") && !body.trim_ascii_start().starts_with(b"{") =>
			{
				let html = std::str::from_utf8(body)?;
				static LINKS: LazyLock<regex::Regex> = LazyLock::new(|| {
					regex::Regex::new(
						r#"https://files\.pythonhosted\.org/packages/|https://pypi\.org/simple/|href="/simple/"#,
					)
					.unwrap()
				});
				let mut out = Output::default();
				let mut offset = 0;
				for found in LINKS.find_iter(html) {
					out.write_all(&body[offset..found.start()])?;
					let (prefix, path) = match found.as_str() {
						"https://files.pythonhosted.org/packages/" => ("", "packages"),
						"https://pypi.org/simple/" => ("", "simple"),
						_ => ("href=\"", "simple"),
					};
					write!(out, "{prefix}{public_base}/pypi/{path}/")?;
					offset = found.end();
				}
				out.write_all(&body[offset..])?;
				Ok(out.0)
			}
			format => {
				let mut doc: Value = serde_json::from_slice(body)?;
				match format {
					Metadata::Npm => {
						let update = |v: &mut Value| -> Result<()> {
							if let Some(Value::String(tarball)) = v.pointer_mut("/dist/tarball") {
								let url = self.url.join(tarball)?;
								ensure!(
									url.origin() == self.base.origin(),
									"архив npm вне реестра"
								);
								*tarball = format!(
									"{public_base}/npm{}",
									&url[url::Position::BeforePath..]
								);
							}
							Ok(())
						};
						update(&mut doc)?;
						if let Some(versions) =
							doc.get_mut("versions").and_then(Value::as_object_mut)
						{
							for version in versions.values_mut() {
								update(version)?;
							}
						}
					}
					Metadata::PyPi => {
						if let Some(files) = doc.get_mut("files").and_then(Value::as_array_mut) {
							for file in files {
								if let Some(Value::String(link)) = file.get_mut("url") {
									let url = self.url.join(link)?;
									ensure!(
										url.host_str() == Some("files.pythonhosted.org")
											&& url.path().starts_with("/packages/"),
										"файл PyPI вне репозитория"
									);
									*link = format!(
										"{public_base}/pypi{}",
										&url[url::Position::BeforePath..]
									);
								}
							}
						}
					}
					Metadata::Cargo => {
						doc = json!({"dl":format!("{public_base}/cargo/crates/{{crate}}/{{crate}}-{{version}}.crate"),"auth-required":self.authenticated});
					}
					Metadata::NuGet => rewrite_nuget(&mut doc, public_base),
					Metadata::Composer => rewrite_composer(&mut doc, public_base),
					Metadata::Helm => unreachable!(),
				}
				let mut out = Output::default();
				serde_json::to_writer(&mut out, &doc)?;
				Ok(out.0)
			}
		}
	}

	fn rewrite_helm(&self, body: &[u8], public_base: &str) -> Result<Vec<u8>> {
		use noyalib::Value;
		let mut index: Value = noyalib::from_slice(body)?;
		let name = self
			.source
			.strip_prefix("helm-")
			.context("неизвестный репозиторий Helm")?;
		let local = format!("{public_base}/helm/{name}/");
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
				urls.retain_mut(|v| {
					let Some(link) = v.as_str() else {
						return false;
					};
					let Ok(remote) = self.url.join(link) else {
						return false;
					};
					if remote.scheme() != "https"
						|| remote.query().is_some()
						|| remote.fragment().is_some()
					{
						return false;
					}
					let mapped = if let Some(path) =
						remote.as_str().strip_prefix(self.base.as_str())
					{
						format!("{local}{path}")
					} else if remote.host_str() == Some("github.com") && release_path(remote.path())
					{
						format!("{local}github{}", remote.path())
					} else {
						return false;
					};
					*v = Value::String(mapped);
					true
				});
			}
			versions.retain(|v| {
				v.get("urls")
					.and_then(Value::as_sequence)
					.is_some_and(|urls| !urls.is_empty())
			});
		}
		// Индекс уже представлен как Value, повторная сериализация через Serde копирует дерево.
		let yaml = noyalib::to_string_value(&index)?;
		ensure!(yaml.len() <= METADATA_LIMIT, "metadata too large");
		Ok(yaml.into_bytes())
	}
}

fn rewrite_nuget(v: &mut Value, local: &str) {
	match v {
		Value::Array(arr) => arr.iter_mut().for_each(|item| rewrite_nuget(item, local)),
		Value::Object(map) => map.values_mut().for_each(|item| rewrite_nuget(item, local)),
		Value::String(link) => {
			for (prefix, route) in [
				("https://api.nuget.org/", "nuget"),
				("https://azuresearch-usnc.nuget.org/", "nuget/search"),
				("https://azuresearch-ussc.nuget.org/", "nuget/search"),
			] {
				if let Some(path) = link.strip_prefix(prefix) {
					*link = format!("{local}/{route}/{path}");
					break;
				}
			}
		}
		_ => {}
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
