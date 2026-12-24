mod pages;

use std::{collections::HashMap, sync::LazyLock};

const LANGS: [&str; 3] = ["en", "ru", "zh-CN"];
type Pages = HashMap<String, String>;

macro_rules! sites {
	($($variant:ident => $name:literal),+) => {
		#[derive(Clone, Copy, serde::Deserialize, Hash)]
		#[serde(rename_all = "kebab-case")]
		pub(crate) enum Theme { $($variant),+ }

		impl Theme {
			pub(crate) fn asset(&self, path: &str) -> Option<(&'static [u8], &'static str)> {
				match self {
					$(Self::$variant => {
						static PAGES: LazyLock<Pages> = LazyLock::new(|| pages::render(
							$name,
							include_str!(concat!("../../../sites/", $name, "/book.json")),
						));
						if path == "/cover.webp" {
							let photo = include_bytes!(concat!("../../../sites/", $name, "/cover.webp"));
							return Some((photo, "image/webp"));
						}
						lookup(&PAGES, path)
					}),+
				}
			}
		}

		#[cfg(test)]
		const ALL: &[(&str, Theme)] = &[$(($name, Theme::$variant)),+];
	};
}

sites!(
	Aggregates => "aggregates",
	Timber => "timber",
	Ceramics => "ceramics",
	NativePlants => "native-plants",
	ArchitecturalPhoto => "architectural-photo"
);

fn lookup(pages: &'static LazyLock<Pages>, path: &str) -> Option<(&'static [u8], &'static str)> {
	match path {
		"/site.css" => Some((
			include_bytes!("../../../sites/site.css"),
			"text/css; charset=utf-8",
		)),
		"/tool.js" => Some((
			include_bytes!("../../../sites/tool.js"),
			"text/javascript; charset=utf-8",
		)),
		"/favicon.svg" => Some((pages.get(path)?.as_bytes(), "image/svg+xml")),
		_ => {
			let path = path
				.strip_suffix("index.html")
				.filter(|p| p.ends_with('/'))
				.unwrap_or(path);
			let path = if path == "/" { "/en/" } else { path };
			if !path.ends_with('/') {
				return None;
			}
			Some((pages.get(path)?.as_bytes(), "text/html; charset=utf-8"))
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::collections::HashSet;

	#[test]
	fn all_pages_are_reachable_in_each_language_without_external_assets() {
		let links = regex::Regex::new(r#"(?:href|src)="([^"]+)""#).unwrap();
		for &(name, theme) in ALL {
			let parsed = serde_json::from_value::<Theme>(serde_json::json!(name)).unwrap();
			assert_eq!(parsed.asset("/"), theme.asset("/en/"));
			let mut queue = vec!["/en/"];
			let mut visited = HashSet::new();
			let mut titles = HashSet::new();
			while let Some(path) = queue.pop() {
				if !visited.insert(path) {
					continue;
				}
				let (bytes, mime) = theme.asset(path).unwrap_or_else(|| panic!("{name} {path}"));
				assert!(!bytes.is_empty());
				if !mime.starts_with("text/html") {
					continue;
				}
				let html = std::str::from_utf8(bytes).unwrap();
				let (_, tail) = path[1..].split_once('/').unwrap();
				for locale in LANGS {
					assert!(
						html.contains(&format!(r#"hreflang="{locale}" href="/{locale}/{tail}""#))
					);
				}
				assert_eq!(html.matches("<h1>").count(), 1);
				let title = html
					.split_once("<title>")
					.unwrap()
					.1
					.split_once("</title>")
					.unwrap()
					.0;
				assert!(titles.insert(title), "{name} {title}");
				assert_eq!(
					theme.asset(&format!("{path}index.html")),
					Some((bytes, mime))
				);
				for link in links.captures_iter(html) {
					let url = link.get(1).unwrap().as_str();
					assert!(url.starts_with('/') && !url.starts_with("//"));
					queue.push(url);
				}
			}
			assert_eq!(titles.len(), 30);
			assert_eq!(visited.len(), 34);
			for bad in [
				"/book.json",
				"/../site.css",
				"//",
				"/en/../../",
				"/en//",
				"/EN/",
				"/zh-CN/index.html/",
			] {
				assert!(theme.asset(bad).is_none());
			}
		}
	}
}
