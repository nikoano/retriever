use super::*;
use Route::{Direct, Proxy};
use anyhow::Result;
use std::fs;
use tokio::time::timeout;

fn offline() -> Result<Arc<Network>> {
	Network::new(vec![], false, false, true, &crate::net::Dns::default())
}

async fn load(yaml: &str) -> Result<Arc<Rules>> {
	let config: Config = noyalib::from_str(yaml)?;
	config.validate()?;
	Rules::load(config, offline()?).await
}

#[test]
fn geoip_needs_a_cache_directory_only_for_downloads() -> Result<()> {
	let rules = "directory: ''\nproxy: {countries: [DE]}";
	let cfg: Config = noyalib::from_str(rules)?;
	assert!(cfg.validate().is_err());
	let dir = tempfile::tempdir()?;
	let path = dir.path().join("countries.csv");
	fs::write(&path, "192.0.2.0,192.0.2.255,DE\n")?;
	let cfg: Config =
		noyalib::from_str(&format!("{rules}\ngeoIp: {{file: '{}'}}", path.display()))?;
	cfg.validate()
}

#[tokio::test]
async fn profiles_groups_boundary_wildcards_and_idn() -> Result<()> {
	for (group, name, probe) in [
		("ai", "openai", "chatgpt.com"),
		("ai", "anthropic", "claude.ai"),
		("ai", "gemini", "gemini.google.com"),
		("ai", "grok", "grok.com"),
		("ai", "perplexity", "perplexity.ai"),
		("social", "instagram", "instagram.com"),
		("social", "facebook", "facebook.com"),
		("social", "twitter", "x.com"),
		("social", "reddit", "reddit.com"),
		("messengers", "telegram", "t.me"),
		("messengers", "discord", "discord.com"),
		("messengers", "whatsapp", "wa.me"),
		("streaming", "youtube", "youtube.com"),
		("streaming", "spotify", "spotify.com"),
		("streaming", "netflix", "netflix.com"),
		("streaming", "twitch", "twitch.tv"),
		("streaming", "tiktok", "tiktok.com"),
		("development", "github", "github.com"),
		("development", "docker", "docker.io"),
		("development", "jetbrains", "jetbrains.com"),
		("russian-services", "russian-services", "yandex.ru"),
	] {
		for profile in [group, name] {
			let rules = load(&format!("proxy: {{profiles: [{profile}]}}")).await?;
			assert_eq!(rules.domain(probe), Some(Proxy), "{profile}");
			assert!(rules.explain(probe, None).contains(name));
			assert_eq!(rules.domain("unrelated.example.ru"), None);
		}
	}
	let rules = load(
		"proxy:
  domains: [Example.org, '*.partial.test', пример.рф, foo.one.example.org]
direct:
  domains: ['*.example.org', a.partial.test]",
	)
	.await?;
	for hostname in [
		"example.org",
		"foo.one.EXAMPLE.org.",
		"b.partial.test",
		"приМЕР.РФ",
		"xn--e1afmkfd.xn--p1ai",
	] {
		assert_eq!(rules.domain(hostname), Some(Proxy), "{hostname}");
	}
	for hostname in ["a.partial.test", "a.b.example.org", "EXAMPLE.example.org"] {
		assert_eq!(rules.domain(hostname), Some(Direct), "{hostname}");
	}
	for hostname in [
		"badexample.org",
		"example.org.invalid",
		"partial.test",
		"a.b%00",
		"1.1.1.1",
	] {
		assert_eq!(rules.domain(hostname), None, "{hostname}");
	}
	assert!(!rules.uses_ip());
	Ok(())
}

#[tokio::test]
async fn precedence_mixed_lists_and_files() -> Result<()> {
	let root = tempfile::tempdir()?;
	let path = root.path().join("list");
	fs::write(
		&path,
		"\u{feff}openai.com # comment\r\nchatgpt.com\nsub.openai.com\n192.0.2.0/24\n192.0.2.4\n2001:db8::1\n",
	)?;
	let rules = load(&format!(
		"direct:
  files: ['{}']
  domains: [both.test]
proxy:
  domains: [chatgpt.com, both.test]
  profiles: [openai]
  cidrs: [192.0.2.0/24, '2001:db8::/32']",
		path.display()
	))
	.await?;
	assert_eq!(rules.domain("both.test"), Some(Direct));
	assert_eq!(rules.domain("openai.com"), Some(Direct));
	assert_eq!(rules.domain("chatgpt.com"), Some(Proxy));
	assert!(rules.explain("openai.com", None).contains("файл №1"));
	assert!(
		!rules
			.explain("openai.com", None)
			.contains(&path.display().to_string())
	);
	assert!(rules.uses_ip());
	for (ip, route) in [
		("192.0.2.4", Direct),
		("192.0.2.1", Proxy),
		("::ffff:192.0.2.1", Proxy),
		("2001:db8::1", Direct),
		("2001:db8::2", Proxy),
	] {
		assert_eq!(rules.decide("other.test", Some(ip.parse()?)), route, "{ip}");
		assert_eq!(rules.decide("openai.com", Some(ip.parse()?)), Direct);
	}
	Ok(())
}

#[tokio::test]
async fn cidr_before_geo_before_default_and_manual_refresh() -> Result<()> {
	let root = tempfile::tempdir()?;
	let path = root.path().join("db.csv");
	fs::write(
		&path,
		"192.0.2.0,192.0.2.255,FR\n2001:db8::,2001:db8::ffff,DE\n",
	)?;
	let rules = load(&format!(
		"default: proxy
direct:
  countries: [fr, DE]
  cidrs: [192.0.2.8/30]
proxy:
  countries: [DE]
  cidrs: [192.0.2.8/30, 192.0.2.0/25]
  domains: [host.test]
geoIp: {{file: '{}'}}",
		path.display()
	))
	.await?;
	for (ip, route) in [
		("192.0.2.8", Direct),
		("192.0.2.11", Direct),
		("192.0.2.12", Proxy),
		("192.0.2.130", Direct),
		("2001:db8::1", Direct),
		("198.51.100.1", Proxy),
	] {
		assert_eq!(rules.decide("other.test", Some(ip.parse()?)), route, "{ip}");
		assert_eq!(rules.decide("host.test", Some(ip.parse()?)), Proxy);
	}
	let addr = Some("192.0.2.130".parse()?);
	assert!(rules.explain("other.test", addr).contains("FR"));
	assert!(rules.status().contains("GeoIP"));
	fs::write(&path, "broken")?;
	assert!(rules.refresh().await.is_err());
	assert!(rules.geo_refresh_failed());
	assert_eq!(rules.decide("other.test", addr), Direct);
	fs::write(&path, "192.0.2.0,192.0.2.255,US\n")?;
	rules.refresh().await?;
	assert!(!rules.geo_refresh_failed());
	assert_eq!(rules.decide("other.test", addr), Proxy);
	Ok(())
}

#[test]
fn rejects_empty_or_unsafe_rules() -> Result<()> {
	for rule in [
		"*",
		"*.com",
		"com",
		".",
		".example.com",
		"localhost",
		"::1",
		"127.0.0.1",
		"127.1",
		"0xa000001",
		"-a.b",
		"a-.b",
		"foo..bar",
		"a.b..",
		"a@b.c",
		"https://test.url",
		"a.b:80",
		"a.b\n",
		"%41.example.com",
	] {
		assert!(normalize(rule).is_none(), "{rule}");
	}
	assert!(normalize(&format!("{}.com", "a".repeat(64))).is_none());
	for input in [
		"{}",
		"default: proxy",
		"default: proxy\nproxy: {profiles: [ai]}",
		"default: proxy\ndirect: {profiles: [telegram]}\nproxy: {domains: [telegram.org,t.me,telegram.me,telegram.dog,telegra.ph,tdesktop.com,tcdn.me]}",
		"proxy: {profiles: [itdog-geoblock]}",
		"proxy: {domains: ['*.ru']}",
		"proxy: {cidrs: [192.0.2.0/33]}",
		"proxy: {countries: [ZZ]}",
		"proxy: {countries: [ABC]}",
		"proxy: {domains: [a.example]}\nrefreshInterval: 0s",
		"proxy: {sources: ['http://example.org/a']}",
		"proxy: {sources: ['https://127.0.0.1/domain']}",
		"proxy: {sources: ['https://u:pass@example.org/list']}",
		"proxy: {sources: ['https://example.org/list#fragment']}",
	] {
		let cfg: Config = noyalib::from_str(input)?;
		assert!(cfg.validate().is_err(), "{input}");
	}
	for obsolete in [
		"include: [example.org]",
		"exclude: [example.org]",
		"profiles: [youtube]",
	] {
		assert!(noyalib::from_str::<Config>(obsolete).is_err());
	}
	Ok(())
}

#[tokio::test]
async fn file_update_replaces_whole_snapshot() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let file = dir.path().join("list");
	let cache = dir.path().join("cache");
	fs::write(&file, "host.example")?;
	let rules = load(&format!(
		"directory: '{}'\nrefreshInterval: 25ms\ndefault: proxy\ndirect: {{files: ['{}']}}",
		cache.display(),
		file.display()
	))
	.await?;
	assert_eq!(rules.domain("host.example"), Some(Direct));
	for bad in ["", "\n# comment\n", "other.example\n*\n"] {
		fs::write(&file, bad)?;
		assert!(rules.refresh().await.is_err());
		assert!(rules.refresh_failed());
		assert_eq!(rules.domain("host.example"), Some(Direct));
		assert_eq!(rules.domain("other.example"), None);
	}
	fs::write(&file, "other.example")?;
	timeout(Duration::from_secs(3), async {
		while rules.domain("other.example").is_none() {
			sleep(Duration::from_millis(10)).await;
		}
	})
	.await?;
	assert!(!rules.refresh_failed());
	assert_eq!(rules.domain("host.example"), None);
	assert!(!cache.exists());
	Ok(())
}

#[tokio::test]
async fn individual_files_report_changes_even_when_another_list_breaks() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let a = dir.path().join("private-path-1");
	let b = dir.path().join("private-path-2");
	fs::write(&a, "one.test\n")?;
	fs::write(&b, "two.test\n")?;
	let rules = load(&format!(
		"direct: {{files: ['{}']}}\nproxy: {{files: ['{}']}}",
		a.display(),
		b.display()
	))
	.await?;
	let rows = rules.source_status();
	assert_eq!(rows.len(), 2);
	assert!(rows[0].starts_with("direct · файл №1 · OK"));
	assert!(rows[1].starts_with("proxy · файл №1 · OK"));
	for row in &rows {
		assert!(row.contains("изменение —") && row.contains("mtime"));
		assert!(!row.contains("private-path"));
	}
	assert!(rules.status().contains("изменение правил —"));
	fs::write(&b, "two.test\n")?;
	rules.refresh().await?;
	assert!(rules.source_status()[1].contains("изменение —"));
	fs::write(&a, "bad rule\n")?;
	fs::write(&b, "three.test\n")?;
	assert!(rules.refresh().await.is_err());
	let rows = rules.source_status();
	assert!(rows[0].contains("ошибка") && !rows[0].contains("успех —"));
	assert!(rows[1].contains("OK") && rows[1].contains("не применено"));
	assert!(!rows[1].contains("изменение —"));
	assert_eq!(rules.domain("two.test"), Some(Proxy));
	assert_eq!(rules.domain("three.test"), None);
	fs::write(&a, "one.test\n")?;
	rules.refresh().await?;
	assert_eq!(rules.domain("three.test"), Some(Proxy));
	assert!(rules.source_status()[0].contains("изменение —"));
	assert!(!rules.source_status()[1].contains("не применено"));
	assert!(!rules.status().contains("изменение правил —"));
	Ok(())
}
