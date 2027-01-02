// Язык относится к одному вызову CLI, запросу TUI или сообщению Telegram.
// Параллельные администраторы не меняют язык друг друга.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Language {
	#[default]
	Ru,
	En,
	Zh,
}

tokio::task_local! {
	static LANGUAGE: Language;
}

impl Language {
	pub fn parse(locale: &str) -> Option<Self> {
		let code = locale.split(['-', '_', '.', '@']).next()?;
		match code.to_ascii_lowercase().as_str() {
			"ru" => Some(Self::Ru),
			"en" => Some(Self::En),
			"zh" => Some(Self::Zh),
			_ => None,
		}
	}

	pub fn code(self) -> &'static str {
		self.select("ru", "en", "zh-CN")
	}

	pub fn select<T>(self, ru: T, en: T, zh: T) -> T {
		match self {
			Self::Ru => ru,
			Self::En => en,
			Self::Zh => zh,
		}
	}

	pub fn current() -> Self {
		LANGUAGE.try_with(|lang| *lang).unwrap_or_default()
	}

	pub fn scope<F: Future>(self, future: F) -> impl Future<Output = F::Output> {
		LANGUAGE.scope(self, future)
	}

	pub fn sync_scope<T>(self, f: impl FnOnce() -> T) -> T {
		LANGUAGE.sync_scope(self, f)
	}
}

pub fn t<T>(ru: T, en: T, zh: T) -> T {
	Language::current().select(ru, en, zh)
}

#[macro_export]
macro_rules! tr {
	($ru:literal, $en:literal, $zh:literal $(, $($args:tt)*)?) => {
		match $crate::language::Language::current() {
			$crate::language::Language::Ru => format!($ru $(, $($args)*)?),
			$crate::language::Language::En => format!($en $(, $($args)*)?),
			$crate::language::Language::Zh => format!($zh $(, $($args)*)?),
		}
	};
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn language_tags_and_posix_locales() {
		for (tag, code) in [
			("ru_RU.UTF-8", "ru"),
			("EN-us", "en"),
			("zh-Hans", "zh-CN"),
			("zh_CN", "zh-CN"),
		] {
			assert_eq!(Language::parse(tag).unwrap().code(), code);
		}
		for tag in ["", "C.UTF-8", "russian", "de"] {
			assert_eq!(Language::parse(tag), None);
		}
	}

	#[tokio::test]
	async fn concurrent_and_nested_languages() {
		let render = |lang: Language| {
			lang.scope(async {
				tokio::task::yield_now().await;
				let key = Language::Ru.sync_scope(|| t("ключ", "key", "密钥"));
				tr!("RU {key} {}", "EN {key} {}", "中文 {key} {}", 1)
			})
		};
		let (en, zh) = tokio::join!(render(Language::En), render(Language::Zh));
		assert_eq!(en, "EN ключ 1");
		assert_eq!(zh, "中文 ключ 1");
		assert_eq!(Language::current(), Language::Ru);
	}
}
