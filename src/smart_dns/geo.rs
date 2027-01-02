use super::rules::age;
use crate::net::{self, Network};
use crate::{language::t, tr};
use anyhow::{Context, Result, bail, ensure};
use axum::body::{Body, to_bytes};
use flate2::read::MultiGzDecoder;
use hyper::{Request, header};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
	fs::{self, File},
	io::{BufRead, BufReader, Read, Write},
	net::IpAddr,
	path::{Path, PathBuf},
	sync::{Arc, RwLock},
	time::{Duration, SystemTime},
};
use time::OffsetDateTime;
use tokio::time::{sleep, timeout};
use url::{Position, Url};

const MAX_BYTES: usize = 96 * 1024 * 1024;
const MAX_DOWNLOAD: usize = 24 * 1024 * 1024;
const MAX_ROWS: usize = 1_500_000;

// ISO 3166-1 alpha-2 и используемый DB-IP код XK. ZZ означает неизвестную страну.
const COUNTRIES: &str = "AD AE AF AG AI AL AM AO AQ AR AS AT AU AW AX AZ BA BB BD BE BF BG BH BI BJ BL BM BN BO BQ BR BS BT BV BW BY BZ CA CC CD CF CG CH CI CK CL CM CN CO CR CU CV CW CX CY CZ DE DJ DK DM DO DZ EC EE EG EH ER ES ET FI FJ FK FM FO FR GA GB GD GE GF GG GH GI GL GM GN GP GQ GR GS GT GU GW GY HK HM HN HR HT HU ID IE IL IM IN IO IQ IR IS IT JE JM JO JP KE KG KH KI KM KN KP KR KW KY KZ LA LB LC LI LK LR LS LT LU LV LY MA MC MD ME MF MG MH MK ML MM MN MO MP MQ MR MS MT MU MV MW MX MY MZ NA NC NE NF NG NI NL NO NP NR NU NZ OM PA PE PF PG PH PK PL PM PN PR PS PT PW PY QA RE RO RS RU RW SA SB SC SD SE SG SH SI SJ SK SL SM SN SO SR SS ST SV SX SY SZ TC TD TF TG TH TJ TK TL TM TN TO TR TT TV TW TZ UA UG UM US UY UZ VA VC VE VG VI VN VU WF WS XK YE YT ZA ZM ZW";

pub fn valid_country(code: &str) -> bool {
	code.len() == 2
		&& code.bytes().all(|c| c.is_ascii_uppercase())
		&& COUNTRIES
			.as_bytes()
			.chunks(3)
			.any(|s| &s[..2] == code.as_bytes())
}

#[derive(Clone, Deserialize, Hash)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Config {
	file: Option<PathBuf>,
	url: Option<String>,
	#[serde(with = "awhile::serde")]
	refresh_interval: Duration,
}
impl Default for Config {
	fn default() -> Self {
		Self {
			file: None,
			url: None,
			refresh_interval: Duration::from_secs(86400),
		}
	}
}
impl Config {
	fn path(&self, directory: &Path) -> Result<PathBuf> {
		if let Some(path) = &self.file {
			return Ok(path.clone());
		}
		ensure!(
			!directory.as_os_str().is_empty(),
			"GeoIP cache directory is empty"
		);
		let key = Sha256::digest(self.url.as_deref().unwrap_or("dbip-country-lite-v1"));
		Ok(directory.join(format!(
			"geo-{}.csv.gz",
			base16ct::lower::encode_string(&key)
		)))
	}

	pub fn validate(&self, directory: &Path) -> Result<()> {
		ensure!(
			!(self.file.is_some() && self.url.is_some()),
			"choose either geoIp.file or geoIp.url"
		);
		ensure!(
			!self.refresh_interval.is_zero(),
			"geoIp.refreshInterval must be positive"
		);
		let path = self.path(directory)?;
		if self.file.is_some() {
			ensure!(fs::metadata(&path)?.is_file(), "expected GeoIP file");
			Table::file(&path).context("invalid GeoIP file")?;
		}
		if let Some(url) = &self.url {
			let url = Url::parse(url).context("invalid GeoIP URL")?;
			ensure!(
				url.scheme() == "https"
					&& url.username().is_empty()
					&& url.password().is_none()
					&& url.fragment().is_none()
					&& url.port() != Some(0)
					&& match url.host() {
						Some(url::Host::Ipv4(ip)) => net::public(ip.into()),
						Some(url::Host::Ipv6(ip)) => net::public(ip.into()),
						Some(url::Host::Domain(host)) => super::rules::normalize(host).is_some(),
						_ => false,
					},
				"geoIp.url requires a public HTTPS URL without credentials or fragment"
			);
		}
		Ok(())
	}
}

#[derive(PartialEq, Eq)]
struct Range<T> {
	from: T,
	to: T,
	code: [u8; 2],
}
fn add<T: Ord>(list: &mut Vec<Range<T>>, from: T, to: T, code: [u8; 2]) -> Result<()> {
	ensure!(
		from <= to && list.last().is_none_or(|last| last.to < from),
		"overlapping or unordered GeoIP ranges"
	);
	list.push(Range { from, to, code });
	Ok(())
}
fn find<T: Ord>(list: &[Range<T>], addr: T) -> Option<String> {
	let range = list.get(list.partition_point(|r| r.to < addr))?;
	(addr >= range.from && range.code != *b"ZZ")
		.then(|| String::from_utf8_lossy(&range.code).into_owned())
}

#[derive(Default, PartialEq, Eq)]
struct Table {
	v4: Vec<Range<u32>>,
	v6: Vec<Range<[u8; 16]>>,
}

impl Table {
	fn len(&self) -> usize {
		self.v4.len() + self.v6.len()
	}
	fn check_complete(&self) -> Result<()> {
		ensure!(
			self.v4.first().is_some_and(|r| r.from == 0)
				&& self.v4.last().is_some_and(|r| r.to == u32::MAX)
				&& self.v6.first().is_some_and(|r| r.from == [0; 16])
				&& self.v6.last().is_some_and(|r| r.to == [255; 16]),
			"incomplete DB-IP database"
		);
		Ok(())
	}
	fn country(&self, ip: IpAddr) -> Option<String> {
		match ip.to_canonical() {
			IpAddr::V4(a) => find(&self.v4, a.to_bits()),
			IpAddr::V6(a) => find(&self.v6, a.octets()),
		}
	}
	fn file(path: &Path) -> Result<(Self, Option<SystemTime>)> {
		let f = File::open(path)?;
		let meta = f.metadata()?;
		ensure!(meta.len() <= MAX_BYTES as u64, "GeoIP file too large");
		Ok((Self::read(f)?, meta.modified().ok()))
	}
	fn read(data: impl Read) -> Result<Self> {
		let mut input = BufReader::new(data);
		let gzip = input.fill_buf()?.starts_with(&[0x1f, 0x8b]);
		let reader: Box<dyn Read + '_> = if gzip {
			Box::new(MultiGzDecoder::new(input))
		} else {
			Box::new(input)
		};
		let mut reader = BufReader::new(reader);
		let mut table = Self::default();
		let mut bytes = 0;
		let mut text = String::new();
		let mut seen = [[false; 26]; 26];
		let mut known = false;
		loop {
			text.clear();
			let n = (&mut reader).take(256).read_line(&mut text)?;
			if n == 0 {
				break;
			}
			bytes += n;
			ensure!(
				n < 256 && bytes <= MAX_BYTES && table.len() < MAX_ROWS,
				"GeoIP table exceeds limits"
			);
			let line = text.trim();
			if line.is_empty() || line.starts_with('#') {
				continue;
			}
			let mut parts = line.split(',').map(str::trim);
			let from = parts
				.next()
				.context("missing first IP")?
				.parse::<IpAddr>()?;
			let to = parts.next().context("missing last IP")?.parse::<IpAddr>()?;
			let code: [u8; 2] = parts
				.next()
				.context("missing country")?
				.as_bytes()
				.try_into()?;
			ensure!(
				parts.next().is_none() && code.iter().all(u8::is_ascii_uppercase),
				"invalid GeoIP row"
			);
			if code != *b"ZZ" {
				let seen = &mut seen[(code[0] - b'A') as usize][(code[1] - b'A') as usize];
				if !*seen {
					ensure!(
						valid_country(std::str::from_utf8(&code)?),
						"invalid GeoIP country"
					);
					*seen = true;
				}
				known = true;
			}
			match (from, to) {
				(IpAddr::V4(a), IpAddr::V4(b)) => {
					add(&mut table.v4, a.to_bits(), b.to_bits(), code)?
				}
				(IpAddr::V6(a), IpAddr::V6(b)) => add(&mut table.v6, a.octets(), b.octets(), code)?,
				_ => bail!("mixed GeoIP address families"),
			}
		}
		ensure!(known, "empty GeoIP table");
		Ok(table)
	}
}

fn dbip_url(date: time::Date) -> Result<Url> {
	Ok(Url::parse(&format!(
		"https://download.db-ip.com/free/dbip-country-lite-{}-{:02}.csv.gz",
		date.year(),
		u8::from(date.month())
	))?)
}

struct Download {
	data: bytes::Bytes,
	modified: Option<SystemTime>,
}

async fn fetch(net: &Network, url: &Url) -> Result<Option<Download>> {
	let io = net.smart_https(url).await?;
	let req = Request::get(&url[Position::BeforePath..Position::AfterQuery])
		.header(
			header::HOST,
			&url[Position::BeforeHost..Position::AfterPort],
		)
		.header(
			header::USER_AGENT,
			concat!("Retriever/", env!("CARGO_PKG_VERSION")),
		)
		.header(header::ACCEPT_ENCODING, "identity")
		.body(Body::empty())?;
	let res = net::exchange(io, req).await?;
	if res.status() == 404 {
		return Ok(None);
	}
	ensure!(
		res.status() == 200,
		"GeoIP download returned HTTP {}",
		res.status()
	);
	let modified = res
		.headers()
		.get(header::LAST_MODIFIED)
		.and_then(|v| v.to_str().ok())
		.and_then(|v| httpdate::parse_http_date(v).ok());
	Ok(Some(Download {
		data: to_bytes(Body::new(res.into_body()), MAX_DOWNLOAD).await?,
		modified,
	}))
}

async fn download(net: &Network, cfg: &Config) -> Result<Download> {
	let data = if let Some(source) = &cfg.url {
		fetch(net, &Url::parse(source)?).await?
	} else {
		let today = OffsetDateTime::now_utc().date();
		match fetch(net, &dbip_url(today)?).await? {
			Some(data) => Some(data),
			None => {
				let previous = today
					.replace_day(1)?
					.previous_day()
					.context("invalid date")?;
				fetch(net, &dbip_url(previous)?).await?
			}
		}
	};
	data.context("GeoIP database not found")
}

fn store(bytes: &[u8], path: &Path, official: bool) -> Result<Table> {
	let fresh = Table::read(bytes)?;
	if official {
		fresh.check_complete()?;
	}
	let parent = path.parent().context("missing GeoIP directory")?;
	fs::create_dir_all(parent)?;
	let mut file = tempfile::NamedTempFile::new_in(parent)?;
	file.write_all(bytes)?;
	file.as_file().sync_all()?;
	file.persist(path)?;
	Ok(fresh)
}

#[derive(Default)]
struct Snapshot {
	table: Table,
	attempted: Option<SystemTime>,
	success: Option<SystemTime>,
	observed: Option<SystemTime>,
	modified: Option<SystemTime>,
	cached_at: Option<SystemTime>,
	failed: bool,
}

pub struct Database {
	cfg: Config,
	net: Arc<Network>,
	path: PathBuf,
	snapshot: RwLock<Snapshot>,
	refreshing: tokio::sync::Mutex<()>,
}

impl Database {
	pub async fn load(cfg: Config, net: Arc<Network>, directory: &Path) -> Result<Arc<Self>> {
		let path = cfg.path(directory)?;
		let read = path.clone();
		let started = SystemTime::now();
		let official = cfg.file.is_none() && cfg.url.is_none();
		let local = tokio::task::spawn_blocking(move || {
			let (table, modified) = Table::file(&read)?;
			if official {
				table.check_complete()?;
			}
			Ok::<_, anyhow::Error>((table, modified))
		})
		.await?;
		let snapshot = match local {
			// Время записи кеша не говорит, когда исходная база в последний раз менялась.
			Ok((table, cached_at)) if cfg.file.is_none() => Snapshot {
				table,
				cached_at,
				..Default::default()
			},
			Ok((table, modified)) => Snapshot {
				table,
				attempted: Some(started),
				success: Some(SystemTime::now()),
				modified,
				..Default::default()
			},
			Err(e) if cfg.file.is_some() => return Err(e.context("reading geoIp.file")),
			Err(_) => {
				let (table, modified) = Self::remote(&cfg, &net, path.clone()).await?;
				Snapshot {
					table,
					attempted: Some(started),
					success: Some(SystemTime::now()),
					modified,
					..Default::default()
				}
			}
		};
		let age = snapshot
			.success
			.or(snapshot.cached_at)
			.and_then(|date| date.elapsed().ok())
			.unwrap_or(cfg.refresh_interval);
		let db = Arc::new(Self {
			cfg,
			net: net.clone(),
			path,
			snapshot: RwLock::new(snapshot),
			refreshing: tokio::sync::Mutex::new(()),
		});
		let weak = Arc::downgrade(&db);
		let interval = db.cfg.refresh_interval;
		let stop = net.shutdown.stop.clone();
		tokio::spawn(async move {
			let mut wait = interval.saturating_sub(age);
			loop {
				tokio::select! {
					_ = stop.cancelled()=>break,
					_ = sleep(wait)=>{}
				}
				let Some(db) = weak.upgrade() else {
					break;
				};
				let result = tokio::select! {
					biased;
					_ = stop.cancelled() => break,
					result = db.refresh() => result,
				};
				if let Err(error) = result {
					tracing::warn!(%error,"GeoIP refresh failed, keeping previous data");
				}
				wait = interval;
			}
		});
		Ok(db)
	}
	async fn remote(
		cfg: &Config,
		net: &Network,
		path: PathBuf,
	) -> Result<(Table, Option<SystemTime>)> {
		let Download { data, modified } =
			timeout(Duration::from_secs(90), download(net, cfg)).await??;
		let official = cfg.url.is_none();
		let table = tokio::task::spawn_blocking(move || store(&data, &path, official)).await??;
		Ok((table, modified))
	}
	pub fn country(&self, ip: IpAddr) -> Option<String> {
		self.snapshot.read().unwrap().table.country(ip)
	}
	fn label(&self) -> &'static str {
		if self.cfg.file.is_some() {
			t("файл", "file", "文件")
		} else if self.cfg.url.is_some() {
			"HTTPS"
		} else {
			"DB-IP Lite (db-ip.com)"
		}
	}
	pub fn status(&self) -> String {
		let state = self.snapshot.read().unwrap();
		tr!(
			"GeoIP ({}) · {} диапазонов · {} {}{}",
			"GeoIP ({}) · {} ranges · {} {}{}",
			"GeoIP ({}) · {} 个范围 · {} {}{}",
			self.label(),
			state.table.len(),
			if state.success.is_some() {
				t("последний успех", "last success", "上次成功")
			} else {
				t("кеш", "cache", "缓存")
			},
			age(state.success.or(state.cached_at)),
			if state.failed {
				t(" · ошибка обновления", " · update failed", " · 更新失败")
			} else {
				""
			}
		)
	}
	pub fn source_status(&self) -> String {
		let state = self.snapshot.read().unwrap();
		let status = if state.failed {
			t("ошибка", "failed", "失败")
		} else if state.success.is_some() {
			"OK"
		} else {
			t("из кеша", "cached", "来自缓存")
		};
		let mut line = tr!(
			"GeoIP · {} · {status}\nПопытка {} · успех {} · изменение {}",
			"GeoIP · {} · {status}\nAttempt {} · success {} · change {}",
			"GeoIP · {} · {status}\n尝试 {} · 成功 {} · 变更 {}",
			self.label(),
			age(state.attempted),
			age(state.success),
			age(state.observed)
		);
		if let Some(cached) = state.cached_at {
			line.push_str(&tr!(
				" · активный кеш {}",
				" · active cache {}",
				" · 当前缓存 {}",
				age(Some(cached))
			));
		}
		if let Some(modified) = state.modified {
			let kind = if self.cfg.file.is_some() {
				"mtime"
			} else {
				"Last-Modified"
			};
			line.push_str(&format!(" · {kind} {}", age(Some(modified))));
		}
		line
	}
	pub fn refresh_failed(&self) -> bool {
		self.snapshot.read().unwrap().failed
	}
	pub async fn refresh(&self) -> Result<()> {
		let _guard = self.refreshing.lock().await;
		let started = SystemTime::now();
		let next = if let Some(path) = &self.cfg.file {
			let path = path.clone();
			tokio::task::spawn_blocking(move || Table::file(&path)).await?
		} else {
			Self::remote(&self.cfg, &self.net, self.path.clone()).await
		};
		// Сравниваем сами диапазоны, чтобы перепаковка gzip не считалась изменением.
		// Сравнение под общей блокировкой не задерживает параллельный поиск IP.
		let changed = next
			.as_ref()
			.is_ok_and(|(new, _)| self.snapshot.read().unwrap().table != *new);
		let mut state = self.snapshot.write().unwrap();
		state.attempted = Some(started);
		state.failed = next.is_err();
		let (table, modified) = next?;
		let now = SystemTime::now();
		state.success = Some(now);
		if changed {
			state.observed = Some(now);
		}
		state.modified = modified;
		state.cached_at = None;
		let old = std::mem::replace(&mut state.table, table);
		drop(state);
		drop(old);
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use flate2::{Compression, write::GzEncoder};
	const SAMPLE: &str =
		"1.1.1.0,1.1.1.255,AU\n2.2.2.0,2.2.2.255,ZZ\n2001:db8::,2001:db8::ffff,DE\n";

	#[test]
	fn ipv4_ipv6_and_gaps() -> Result<()> {
		let mut writer = GzEncoder::new(Vec::new(), Compression::fast());
		writer.write_all(SAMPLE.as_bytes())?;
		let gz = writer.finish()?;
		for data in [SAMPLE.as_bytes(), &gz] {
			let t = Table::read(data)?;
			for (addr, country) in [
				("1.1.1.0", Some("AU")),
				("1.1.1.255", Some("AU")),
				("::ffff:1.1.1.9", Some("AU")),
				("1.1.2.0", None),
				("2.2.2.1", None),
				("2001:db8::ffff", Some("DE")),
				("2001:db8:1::", None),
			] {
				assert_eq!(t.country(addr.parse()?).as_deref(), country);
			}
		}
		assert!(Table::read(&gz[..gz.len() - 2]).is_err());
		Ok(())
	}

	#[test]
	fn invalid_replacement_preserves_cache() -> Result<()> {
		let tmp = tempfile::tempdir()?;
		let file = tmp.path().join("geo");
		store(SAMPLE.as_bytes(), &file, false)?;
		for bad in [
			"",
			"1.1.1.9,1.1.1.8,DE",
			"1.1.1.1,::1,DE",
			"1.1.1.0,1.1.1.1,XY",
			"1.1.1.0,1.1.1.1,US\n1.1.1.1,1.1.1.9,RU",
		] {
			assert!(store(bad.as_bytes(), &file, false).is_err());
		}
		assert!(store(SAMPLE.as_bytes(), &file, true).is_err());
		assert_eq!(fs::read_to_string(file)?, SAMPLE);
		Ok(())
	}

	#[tokio::test]
	async fn incomplete_official_cache_is_rejected_at_startup() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let cfg = Config::default();
		fs::write(cfg.path(dir.path())?, SAMPLE)?;
		let net = Network::new(vec![], false, false, true, &Default::default())?;
		assert!(Database::load(cfg, net, dir.path()).await.is_err());
		Ok(())
	}

	#[tokio::test(start_paused = true)]
	async fn stopping_interrupts_pending_geoip_refresh() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let file = dir.path().join("countries.csv");
		fs::write(&file, SAMPLE)?;
		let cfg = Config {
			file: Some(file),
			refresh_interval: Duration::from_secs(10),
			..Default::default()
		};
		let net = Network::new(vec![], false, false, true, &Default::default())?;
		let db = Database::load(cfg, net.clone(), dir.path()).await?;
		let _guard = db.refreshing.lock().await;
		tokio::task::yield_now().await;
		tokio::time::advance(Duration::from_secs(11)).await;
		tokio::task::yield_now().await;
		assert_eq!(Arc::strong_count(&db), 2);
		net.shutdown.stop.cancel();
		tokio::task::yield_now().await;
		assert_eq!(Arc::strong_count(&db), 1);
		Ok(())
	}

	#[tokio::test]
	async fn manual_refresh_and_route_precedence() -> Result<()> {
		use super::super::rules::{Route, Rules};
		let tmp = tempfile::tempdir()?;
		let file = tmp.path().join("country.csv");
		fs::write(&file, SAMPLE)?;
		let rules = Rules::load(
			noyalib::from_str(&format!(
				"
default: proxy
direct:
  countries: [AU]
  domains: [direct.example.net]
proxy:
  cidrs: [1.1.1.0/29]
geoIp:
  file: '{}'
",
				file.display()
			))?,
			Network::new(vec![], false, false, true, &Default::default())?,
		)
		.await?;
		let check = |host, ip: &str| rules.decide(host, Some(ip.parse().unwrap()));
		assert_eq!(check("a.example.net", "1.1.1.2"), Route::Proxy);
		assert_eq!(check("direct.example.net", "1.1.1.2"), Route::Direct);
		assert_eq!(check("a.example.net", "1.1.1.8"), Route::Direct);
		assert_eq!(check("a.example.net", "2.2.2.2"), Route::Proxy);
		let mixed = ["1.1.1.8".parse()?, "2001:db8::1".parse()?];
		assert_eq!(rules.route_for("a.example.net", &mixed), Route::Proxy);
		assert_eq!(rules.route_for("direct.example.net", &mixed), Route::Direct);
		fs::write(&file, "broken")?;
		assert!(rules.refresh().await.is_err());
		assert_eq!(check("a.example.net", "1.1.1.8"), Route::Direct);
		fs::write(&file, SAMPLE.replace("AU", "US"))?;
		rules.refresh().await?;
		assert_eq!(check("a.example.net", "1.1.1.8"), Route::Proxy);
		Ok(())
	}
	#[tokio::test]
	async fn dates_track_observed_changes_not_successful_checks_or_mtime() -> Result<()> {
		let tmp = tempfile::tempdir()?;
		let file = tmp.path().join("private-name.csv");
		fs::write(&file, SAMPLE)?;
		let old = SystemTime::UNIX_EPOCH + Duration::from_secs(60);
		File::open(&file)?.set_modified(old)?;
		let cfg = Config {
			file: Some(file.clone()),
			..Default::default()
		};
		let net = Network::new(vec![], false, false, true, &Default::default())?;
		let db = Database::load(cfg, net.clone(), tmp.path()).await?;
		let dates = || {
			let s = db.snapshot.read().unwrap();
			(s.attempted, s.success, s.observed, s.modified)
		};
		let (attempted, success, changed, modified) = dates();
		assert!(attempted.is_some() && success.is_some());
		assert_eq!(changed, None);
		assert_eq!(modified, Some(old));
		assert!(db.source_status().contains("mtime"));
		assert!(!db.source_status().contains("private-name"));
		fs::write(&file, format!("# same table\n{SAMPLE}"))?;
		db.refresh().await?;
		let (_, checked, changed, modified) = dates();
		assert!(checked >= success);
		assert_eq!(changed, None);
		assert_ne!(modified, Some(old));
		fs::write(&file, SAMPLE.replace("AU", "US"))?;
		db.refresh().await?;
		let (when, applied, changed, modified) = dates();
		assert!(changed.is_some());
		assert_eq!(changed, applied);
		fs::write(&file, "broken")?;
		assert!(db.refresh().await.is_err());
		let (attempted, last, observed, valid_mtime) = dates();
		assert!(attempted >= when);
		assert_eq!((last, observed, valid_mtime), (applied, changed, modified));
		assert!(db.refresh_failed() && db.source_status().contains("ошибка"));
		assert_eq!(db.country("1.1.1.1".parse()?).as_deref(), Some("US"));
		fs::write(&file, SAMPLE.replace("AU", "US"))?;
		db.refresh().await?;
		assert!(!db.refresh_failed());
		assert_eq!(dates().2, changed);
		net.shutdown.stop.cancel();
		Ok(())
	}

	#[tokio::test]
	async fn restoring_cache_does_not_invent_external_check_or_change() -> Result<()> {
		let tmp = tempfile::tempdir()?;
		let url = "https://geo.example.org/sample?token=redacted";
		let cache = tmp.path().join(format!(
			"geo-{}.csv.gz",
			base16ct::lower::encode_string(&Sha256::digest(url))
		));
		fs::write(&cache, SAMPLE)?;
		let older = SystemTime::now() - Duration::from_secs(3600);
		File::open(&cache)?.set_modified(older)?;
		let cfg = Config {
			url: Some(url.into()),
			..Default::default()
		};
		let net = Network::new(vec![], false, false, true, &Default::default())?;
		let db = Database::load(cfg, net.clone(), tmp.path()).await?;
		let text = db.source_status();
		assert!(text.contains("активный кеш 1 ч"));
		assert!(!text.contains("redacted") && !text.contains("geo.example"));
		assert!(text.chars().count() <= 220);
		{
			let state = db.snapshot.read().unwrap();
			assert_eq!(
				(
					state.attempted,
					state.success,
					state.observed,
					state.modified
				),
				(None, None, None, None)
			);
		}
		assert!(db.refresh().await.is_err());
		assert!(db.source_status().contains("активный кеш 1 ч"));
		assert!(db.refresh_failed());
		assert_eq!(db.country("1.1.1.1".parse()?).as_deref(), Some("AU"));
		net.shutdown.stop.cancel();
		Ok(())
	}
}
