use super::history::{Dates, History};
use super::{Config, Entry, Origin, Route, Snapshot, normalize, profiles};
use crate::net::{self, Network};
use anyhow::{Context, Result, ensure};
use axum::body::{Body, to_bytes};
use futures_util::{StreamExt, stream};
use hyper::{Request, header};
use sha2::{Digest, Sha256};
use std::{
	fs,
	io::{Read, Write},
	path::{Path, PathBuf},
	sync::Arc,
	time::{Duration, SystemTime},
};
use url::{Host, Position, Url};

const FILE_LIMIT: usize = 4 * 1024 * 1024;
const TOTAL_LIMIT: usize = 16 * 1024 * 1024;

const CACHE_MAGIC: &[u8; 4] = b"RDS1";
const META_LIMIT: usize = 32 * 1024;

struct Data {
	bytes: Vec<u8>,
	modified: Option<SystemTime>,
}

struct Remote {
	url: Url,
	entry: Entry,
}

fn read_file(path: &Path, limit: usize) -> Result<Data> {
	ensure!(fs::metadata(path)?.is_file(), "expected a regular file");
	let file = fs::File::open(path)?;
	let modified = file.metadata()?.modified().ok();
	let mut bytes = Vec::new();
	file.take((limit + 1) as u64).read_to_end(&mut bytes)?;
	ensure!(bytes.len() <= limit, "SmartDNS rule list too large");
	Ok(Data { bytes, modified })
}

impl Config {
	fn inputs(&self) -> Result<(Snapshot, Vec<Remote>)> {
		ensure!(
			!self.refresh_interval.is_zero(),
			"refreshInterval must be positive"
		);
		ensure!(
			self.direct.files.len() + self.proxy.files.len() <= 32
				&& self.direct.sources.len() + self.proxy.sources.len() <= 32,
			"too many SmartDNS files or sources"
		);
		let mut snapshot = Snapshot::default();
		let mut remotes = Vec::new();

		for (route, group) in [(Route::Direct, &self.direct), (Route::Proxy, &self.proxy)] {
			for name in &group.profiles {
				profiles::add(&mut snapshot, name, route)?;
			}
			let explicit = Entry {
				route,
				origin: Origin::Explicit,
			};
			for domain in &group.domains {
				snapshot
					.add_domain(domain, explicit)
					.with_context(|| format!("invalid {route}.domains"))?;
			}
			for network in &group.cidrs {
				snapshot
					.add_network(network, explicit)
					.with_context(|| format!("invalid {route}.cidrs"))?;
			}
			for country in &group.countries {
				let code = country.to_ascii_uppercase();
				ensure!(
					super::geo::valid_country(&code),
					"invalid ISO country code in {route}.countries"
				);
				snapshot.countries.entry(code).or_insert(explicit);
			}
			for (i, source) in group.sources.iter().enumerate() {
				let url = Url::parse(source).context("invalid SmartDNS source URL")?;
				ensure!(
					url.scheme() == "https"
						&& url.username().is_empty()
						&& url.password().is_none()
						&& url.fragment().is_none()
						&& url.port() != Some(0)
						&& match url.host() {
							Some(Host::Domain(host)) => normalize(host).is_some(),
							Some(Host::Ipv4(ip)) => net::public(ip.into()),
							Some(Host::Ipv6(ip)) => net::public(ip.into()),
							None => false,
						},
					"expected a public HTTPS source without credentials or fragment"
				);
				remotes.push(Remote {
					url,
					entry: Entry {
						route,
						origin: Origin::Source(i + 1),
					},
				});
			}
		}
		if !remotes.is_empty() {
			ensure!(
				!self.directory.as_os_str().is_empty(),
				"empty SmartDNS directory"
			);
		}
		Ok((snapshot, remotes))
	}

	fn files(&self, snapshot: &mut Snapshot, history: &History) -> Result<()> {
		let mut first = None;
		let mut size = 0;
		for (route, group) in [(Route::Direct, &self.direct), (Route::Proxy, &self.proxy)] {
			for (i, path) in group.files.iter().enumerate() {
				let entry = Entry {
					route,
					origin: Origin::File(i + 1),
				};
				let started = SystemTime::now();
				let result = read_file(path, FILE_LIMIT).and_then(|data| {
					size += data.bytes.len();
					ensure!(size <= TOTAL_LIMIT, "local SmartDNS lists too large");
					Ok(data)
				});
				if let Err(error) = parse(snapshot, entry, history, started, result) {
					first.get_or_insert(error);
				}
			}
		}
		first.map_or(Ok(()), Err)
	}

	fn local(&self) -> Result<(Snapshot, Vec<Remote>)> {
		let (mut snapshot, remotes) = self.inputs()?;
		self.files(&mut snapshot, &History::new(self))?;
		// В check не загружаем HTTPS-списки. После получения проверяем все маршруты ещё раз.
		if remotes.is_empty() || self.proxy_default() && self.direct.sources.is_empty() {
			snapshot.check(self.default)?;
		}
		Ok((snapshot, remotes))
	}

	pub fn validate(&self) -> Result<()> {
		self.local()?;
		if self.uses_countries() {
			self.geo_ip.validate(&self.directory)?;
		}
		Ok(())
	}

	fn cache_path(&self, sources: &[Remote]) -> PathBuf {
		// Ответ из direct нельзя использовать для proxy после изменения конфигурации.
		let mut hash = Sha256::new();
		for source in sources {
			hash.update(source.entry.route.to_string());
			hash.update(b"\0");
			hash.update(source.url.as_str());
			hash.update(b"\n");
		}
		self.directory.join(format!(
			"rules-{}.bin",
			base16ct::lower::encode_string(&hash.finalize())
		))
	}
}

fn parse(
	snapshot: &mut Snapshot,
	entry: Entry,
	history: &History,
	started: SystemTime,
	input: Result<Data>,
) -> Result<Data> {
	let result = input.and_then(|data| {
		snapshot.parse(std::str::from_utf8(&data.bytes)?, entry)?;
		Ok(data)
	});
	history.checked(
		entry,
		started,
		result
			.as_ref()
			.ok()
			.map(|d| (d.bytes.as_slice(), d.modified)),
	);
	result.with_context(|| format!("reading {} {}", entry.route, entry.origin))
}

async fn fetch(net: &Network, source: &Remote) -> Result<Data> {
	let url = &source.url;
	let socket = net.smart_https(url).await?;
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
	let res = net::exchange(socket, req).await?;
	ensure!(
		res.status() == 200,
		"SmartDNS source returned HTTP {}",
		res.status()
	);
	let modified = res
		.headers()
		.get(header::LAST_MODIFIED)
		.and_then(|v| v.to_str().ok())
		.and_then(|date| httpdate::parse_http_date(date).ok());
	let bytes = to_bytes(Body::new(res.into_body()), FILE_LIMIT).await?;
	Ok(Data {
		bytes: bytes.to_vec(),
		modified,
	})
}

type Attempt = Option<(SystemTime, Result<Data>)>;

async fn download(net: &Network, sources: &[Remote]) -> Vec<Attempt> {
	let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
	let jobs = sources
		.iter()
		.enumerate()
		.map(|(index, source)| async move {
			if tokio::time::Instant::now() >= deadline {
				return (index, None);
			}
			let started = SystemTime::now();
			let result = tokio::time::timeout_at(deadline, fetch(net, source))
				.await
				.context("SmartDNS source timeout")
				.and_then(|response| response);
			(index, Some((started, result)))
		})
		.collect::<Vec<_>>();
	// Медленный источник не задерживает свободные слоты. В кеш пишем в порядке конфигурации.
	let mut jobs = stream::iter(jobs).buffer_unordered(4);
	let mut size = 0;
	let mut attempts = (0..sources.len()).map(|_| None).collect::<Vec<_>>();
	while let Some((index, next)) = jobs.next().await {
		attempts[index] = next.map(|(at, result)| {
			let checked = result.and_then(|data| {
				size += data.bytes.len();
				ensure!(size <= TOTAL_LIMIT, "remote SmartDNS lists too large");
				Ok(data)
			});
			(at, checked)
		});
	}
	attempts
}

fn apply(
	snapshot: &mut Snapshot,
	sources: &[Remote],
	cache: Data,
	default: Route,
	history: &History,
) -> Result<()> {
	let mut data = cache.bytes.as_slice();
	// В старом формате за длиной сразу шёл текст. Его время проверки и изменения неизвестно.
	let dates: Vec<Dates> = if let Some(mut tail) = data.strip_prefix(CACHE_MAGIC) {
		let mut header = [0; 4];
		tail.read_exact(&mut header)?;
		let size = u32::from_be_bytes(header) as usize;
		ensure!(
			size <= META_LIMIT && size <= tail.len(),
			"invalid SmartDNS cache metadata size"
		);
		let (json, rest) = tail.split_at(size);
		data = rest;
		serde_json::from_slice(json)?
	} else {
		vec![Dates::default(); sources.len()]
	};
	ensure!(
		dates.len() == sources.len() && data.len() <= TOTAL_LIMIT + 4 * sources.len(),
		"invalid SmartDNS source count or size"
	);
	let mut records = Vec::new();
	for source in sources {
		let mut header = [0; 4];
		data.read_exact(&mut header)?;
		let size = u32::from_be_bytes(header) as usize;
		ensure!(
			size <= FILE_LIMIT && size <= data.len(),
			"invalid SmartDNS rule list size"
		);
		let (text, rest) = data.split_at(size);
		snapshot
			.parse(std::str::from_utf8(text)?, source.entry)
			.with_context(|| format!("parsing {} {}", source.entry.route, source.entry.origin))?;
		records.push((source.entry, text));
		data = rest;
	}
	ensure!(
		data.is_empty(),
		"unexpected trailing data in SmartDNS cache"
	);
	snapshot.check(default)?;
	for ((entry, text), date) in records.into_iter().zip(dates) {
		history.restore(entry, text, date, cache.modified);
	}
	Ok(())
}

// Даже если один источник не ответил, отдельно проверяем остальные. Снимок публикуем целиком.
fn combine(
	snapshot: &mut Snapshot,
	sources: &[Remote],
	attempts: Vec<Attempt>,
	history: &History,
	default: Route,
) -> Result<Vec<u8>> {
	let mut first = None;
	let mut data = Vec::new();
	for (source, attempt) in sources.iter().zip(attempts) {
		let Some((at, input)) = attempt else {
			history.skipped(source.entry);
			first.get_or_insert_with(|| anyhow::anyhow!("SmartDNS source deadline exceeded"));
			continue;
		};
		match parse(snapshot, source.entry, history, at, input) {
			Ok(body) => {
				data.extend_from_slice(&(body.bytes.len() as u32).to_be_bytes());
				data.extend_from_slice(&body.bytes);
			}
			Err(error) => {
				first.get_or_insert(error);
			}
		}
	}
	if let Some(error) = first {
		return Err(error);
	}
	snapshot.check(default)?;
	Ok(data)
}

fn store(path: &Path, data: &[u8], dates: &[Dates]) -> Result<()> {
	let dir = path.parent().context("missing SmartDNS directory")?;
	fs::create_dir_all(dir)?;
	let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
	if !dates.is_empty() {
		let metadata = serde_json::to_vec(dates)?;
		ensure!(
			metadata.len() <= META_LIMIT,
			"SmartDNS cache metadata too large"
		);
		tmp.write_all(CACHE_MAGIC)?;
		tmp.write_all(&(metadata.len() as u32).to_be_bytes())?;
		tmp.write_all(&metadata)?;
	}
	tmp.write_all(data)?;
	tmp.as_file().sync_all()?;
	tmp.persist(path)?;
	Ok(())
}

pub(super) async fn snapshot(
	cfg: Arc<Config>,
	net: &Network,
	startup: bool,
	history: Arc<History>,
) -> Result<(Snapshot, bool)> {
	let default = cfg.default;
	let local_history = history.clone();
	let (mut next, sources, path, cached, files) =
		tokio::task::spawn_blocking(move || -> Result<_> {
			let (mut local, sources) = cfg.inputs()?;
			let files = cfg.files(&mut local, &local_history);
			let path = cfg.cache_path(&sources);
			let mut cached = false;
			if startup && files.is_ok() && !sources.is_empty() && path.exists() {
				let restore = read_file(&path, TOTAL_LIMIT + 4 * sources.len() + META_LIMIT + 8)
					.and_then(|data| apply(&mut local, &sources, data, default, &local_history));
				if restore.is_ok() {
					cached = true;
				} else {
					tracing::warn!("invalid SmartDNS cache, fetching fresh domain lists");
					local = cfg.local()?.0;
				}
			}
			Ok((local, sources, path, cached, files))
		})
		.await??;
	if !sources.is_empty() && !cached {
		let attempts = download(net, &sources).await;
		let remote_history = history.clone();
		next = tokio::task::spawn_blocking(move || -> Result<_> {
			let data = combine(&mut next, &sources, attempts, &remote_history, default)?;
			files?;
			store(&path, &data, &remote_history.remote_dates())?;
			Ok(next)
		})
		.await??;
	} else {
		files?;
		next.check(default)?;
	}
	history.publish(cached);
	Ok((next, cached))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::net::Dns;

	fn frame(text: &str) -> Vec<u8> {
		let mut bytes = (text.len() as u32).to_be_bytes().to_vec();
		bytes.extend_from_slice(text.as_bytes());
		bytes
	}

	#[test]
	fn remote_size_limit_counts_the_lists_without_frame_headers() -> Result<()> {
		let mut cfg = Config::default();
		cfg.proxy.sources = vec!["https://lists.example.org/source".into(); 4];
		let body = "full.example\n#";
		let mut bytes = frame(&format!("{body}{}", "x".repeat(FILE_LIMIT - body.len()))).repeat(4);
		let check = |cfg: &Config, bytes| {
			let (mut base, sources) = cfg.inputs()?;
			apply(
				&mut base,
				&sources,
				Data {
					bytes,
					modified: None,
				},
				cfg.default,
				&History::new(cfg),
			)
		};
		check(&cfg, bytes.clone())?;
		cfg.proxy
			.sources
			.push("https://lists.example.org/extra".into());
		bytes.extend(frame("over.example"));
		assert!(check(&cfg, bytes).is_err());
		Ok(())
	}

	#[tokio::test]
	async fn slow_first_list_does_not_block_the_next_available_download_slot() -> Result<()> {
		use tokio::io::{AsyncBufReadExt, BufReader};
		let proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
		let exit = noyalib::from_str(&format!("type: http\naddress: '{}'", proxy.local_addr()?))?;
		let net = Network::new(vec![exit], false, false, true, &Dns::default())?;
		let mut cfg = Config::default();
		cfg.proxy.sources = (8000..8005)
			.map(|port| format!("https://1.1.1.1:{port}/list"))
			.collect();
		let (_, sources) = cfg.inputs()?;
		// Только локальная заглушка CONNECT. Первое соединение закроется после пятого запроса.
		let mock = async {
			let mut first = None;
			for _ in 0..5 {
				let mut socket = BufReader::new(proxy.accept().await?.0);
				let mut line = String::new();
				socket.read_line(&mut line).await?;
				if line.starts_with("CONNECT 1.1.1.1:8000 ") {
					first = Some(socket);
				}
			}
			assert!(first.is_some());
			Ok::<_, anyhow::Error>(())
		};
		let (attempts, result) = tokio::time::timeout(Duration::from_secs(3), async {
			tokio::join!(download(&net, &sources), mock)
		})
		.await?;
		result?;
		assert!(attempts.iter().all(Option::is_some));
		Ok(())
	}

	#[test]
	fn cache_restores_remote_times_and_legacy_frames_without_inventing_dates() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let mut cfg = Config {
			directory: dir.path().to_owned(),
			..Default::default()
		};
		cfg.direct
			.sources
			.push("https://test.example/private?token=redacted".into());
		cfg.proxy
			.sources
			.push("https://test.example/private-proxy".into());
		let (_, sources) = cfg.inputs()?;
		let path = cfg.cache_path(&sources);
		let bytes = [frame("a.example"), frame("b.example")].concat();
		let previous = SystemTime::now() - Duration::from_secs(7200);
		let modified = previous - Duration::from_secs(86400);
		let dates = [
			Dates {
				attempted: Some(previous - Duration::from_secs(30)),
				success: Some(previous),
				observed: None,
				modified: Some(modified),
			},
			Dates {
				attempted: Some(previous),
				success: Some(previous),
				observed: Some(previous),
				modified: None,
			},
		];
		for metadata in [dates.as_slice(), &[]] {
			store(&path, &bytes, metadata)?;
			fs::File::options()
				.write(true)
				.open(&path)?
				.set_modified(previous)?;
			let history = History::new(&cfg);
			let cache = read_file(&path, TOTAL_LIMIT + META_LIMIT + 8)?;
			apply(
				&mut Snapshot::default(),
				&sources,
				cache,
				cfg.default,
				&history,
			)?;
			history.publish(true);
			let rows = history.statuses();
			assert_eq!(rows.len(), 2);
			assert!(rows[0].contains("кеш 2 ч") && rows[0].contains("изменение —"));
			assert!(
				rows.iter()
					.all(|s| !s.contains("private") && !s.contains("redacted"))
			);
			if metadata.is_empty() {
				assert!(rows[0].contains("Попытка —"));
				assert!(rows[0].contains("успех —"));
			} else {
				assert_eq!(history.remote_dates(), dates);
				assert!(rows[0].contains("Last-Modified"));
				assert!(rows[1].contains("изменение 2 ч"));
			}
			let next = vec![
				Some((SystemTime::now(), Err(anyhow::anyhow!("timeout")))),
				Some((
					SystemTime::now(),
					Ok(Data {
						bytes: b"new.example".to_vec(),
						modified: None,
					}),
				)),
			];
			assert!(
				combine(
					&mut Snapshot::default(),
					&sources,
					next,
					&history,
					cfg.default
				)
				.is_err()
			);
			let rows = history.statuses();
			assert!(rows[0].contains("ошибка"));
			assert_eq!(
				history.remote_dates()[0].success,
				metadata.first().and_then(|dates| dates.success)
			);
			assert!(rows[1].contains("не применено") && !rows[1].contains("изменение —"));
			let previous_dates = history.remote_dates();
			assert!(
				combine(
					&mut Snapshot::default(),
					&sources,
					vec![None, None],
					&history,
					cfg.default
				)
				.is_err()
			);
			assert_eq!(history.remote_dates(), previous_dates);
			assert!(history.statuses()[0].contains("не проверен"));
			let mut restored = Snapshot::default();
			apply(
				&mut restored,
				&sources,
				read_file(&path, TOTAL_LIMIT + META_LIMIT + 8)?,
				cfg.default,
				&history,
			)?;
			assert!(restored.domain("b.example").is_some());
		}
		Ok(())
	}

	#[tokio::test]
	async fn previous_downloads_are_bound_to_source_and_direction() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let mut config = Config {
			default: Route::Proxy,
			directory: dir.path().to_owned(),
			..Default::default()
		};
		config
			.direct
			.sources
			.push("https://lists.example.org/direct?token=redacted".into());
		config
			.proxy
			.sources
			.push("https://lists.example.org/proxy".into());
		config.proxy.domains.push("explicit.test".into());
		let history = History::new(&config);
		let (mut base, urls) = config.local()?;
		let cache = config.cache_path(&urls);
		let direct = frame("example.org\n192.0.2.0/28\nexplicit.test");
		let proxy = frame("example.org\nsub.example.org\n192.0.2.2");
		let good = [direct.clone(), proxy.clone()].concat();
		apply(
			&mut base,
			&urls,
			Data {
				bytes: good.clone(),
				modified: None,
			},
			config.default,
			&history,
		)?;
		store(&cache, &good, &[])?;
		for bad in [
			frame(""),
			frame("# comment"),
			frame("bad rule"),
			vec![0, 0, 0, 20],
		] {
			let mut local = config.local()?.0;
			assert!(
				apply(
					&mut local,
					&urls,
					Data {
						bytes: [direct.clone(), bad].concat(),
						modified: None
					},
					config.default,
					&history
				)
				.is_err()
			);
		}
		config.direct.sources.append(&mut config.proxy.sources);
		assert_ne!(config.cache_path(&config.local()?.1), cache);
		config.proxy.sources = config.direct.sources.split_off(1);
		let net = Network::new(vec![], false, false, true, &Dns::default())?;
		let rules = super::super::Rules::load(config, net.clone()).await?;
		assert!(rules.refresh().await.is_err());
		assert_eq!(rules.domain("example.org"), Some(Route::Direct));
		assert_eq!(rules.domain("sub.example.org"), Some(Route::Proxy));
		assert_eq!(rules.domain("explicit.test"), Some(Route::Proxy));
		assert_eq!(
			rules.decide("other.test", Some("192.0.2.2".parse()?)),
			Route::Proxy
		);
		assert_eq!(
			rules.decide("other.test", Some("192.0.2.3".parse()?)),
			Route::Direct
		);
		let reason = rules.explain("example.org", None);
		assert!(reason.contains("HTTPS") && !reason.contains("token"));
		assert_eq!(fs::read(&cache)?, good);
		net.shutdown.stop.cancel();
		Ok(())
	}
}
