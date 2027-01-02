use super::*;
use futures_util::{StreamExt, stream};

pub const DEFAULT_URL: &str = "https://registry-1.docker.io/v2/";

pub type RouteResults = Vec<(String, Option<String>)>;

pub struct Probe {
	pub kind: &'static str,
	pub response: Result<hyper::StatusCode>,
}

impl Probe {
	pub fn passed(&self) -> bool {
		self.response
			.as_ref()
			.is_ok_and(|status| !status.is_server_error())
	}
}

pub fn validate(url: &Url) -> Result<()> {
	https_target(url)?;
	ensure!(
		url.fragment().is_none(),
		t(
			"В адресе Doctor недопустим фрагмент",
			"doctor URL cannot include a fragment",
			"Doctor 地址不能包含片段"
		)
	);
	Ok(())
}

fn purpose(route: &crate::config::Route) -> Purpose<'static> {
	use crate::config::Role;
	match route.role {
		Role::Mirror => Purpose::Mirror,
		Role::Smart => Purpose::Smart(&[]),
		Role::Proxy => Purpose::Proxy,
	}
}
impl Network {
	// Разрешение имён в зеркале и SmartDNS строже, чем в обычном прокси.
	// Общий выход проверяется один раз для каждого используемого режима DNS.
	fn plan(&self) -> Vec<(usize, Purpose<'static>)> {
		let mut steps = Vec::new();
		for i in 0..self.exits.len() {
			let start = steps.len();
			for route in &self.routes {
				let mode = purpose(route);
				if route.via.contains(&i) && !steps[start..].contains(&(i, mode)) {
					steps.push((i, mode));
				}
			}
			if steps.len() == start {
				steps.push((i, self.diagnostic));
			}
		}
		steps
	}

	pub fn describe_checks(&self, probes: &[Probe]) -> (Vec<String>, RouteResults) {
		let plan = self.plan();
		let labels = plan
			.iter()
			.map(|(i, mode)| {
				let context = match mode {
					Purpose::Mirror => "mirror",
					Purpose::Smart(_) => "SmartDNS",
					_ => "proxy",
				};
				format!("{} ({context})", self.upstream_name(*i))
			})
			.collect();
		let routes = self
			.routes
			.iter()
			.map(|route| {
				let usable = route.via.iter().find(|i| {
					plan.iter()
						.zip(probes)
						.any(|(step, probe)| *step == (**i, purpose(route)) && probe.passed())
				});
				(
					route.name.clone(),
					usable.map(|i| self.upstream_name(*i).to_owned()),
				)
			})
			.collect();
		(labels, routes)
	}

	pub async fn probes(&self, url: &Url) -> Result<Vec<Probe>> {
		let (host, port) = https_target(url)?;
		let path = &url[url::Position::BeforePath..url::Position::AfterQuery];
		let authority = &url[url::Position::BeforeHost..url::Position::AfterPort];
		let mut results = Vec::with_capacity(self.exits.len());
		// Внутри одной проверки не используем резервные выходы и не затрагиваем статистику.
		let plan = self.plan();
		let mut pending = stream::iter(0..plan.len())
			.map(|idx| {
				let (i, mode) = plan[idx];
				async move {
					let check = async {
						let conn = self.exits[i]
							.connect(host, port, mode, Some(super::default_tls()))
							.await?;
						let req = Request::head(path)
							.header(header::HOST, authority)
							.body(Body::empty())?;
						Ok::<_, anyhow::Error>(exchange(conn, req).await?.status())
					};
					timeout(Duration::from_secs(30), check)
						.await
						.map_err(anyhow::Error::from)
						.and_then(|v| v)
				}
			})
			.buffered(8);
		let kinds: Vec<_> = self.upstream_stats().map(|v| v.0).collect();
		for &(i, _) in &plan {
			let kind = kinds[i];
			let response = pending.next().await.context("missing diagnostic result")?;
			results.push(Probe { kind, response });
		}
		Ok(results)
	}

	pub async fn doctor(&self, url: &Url) -> Result<()> {
		let (host, _) = https_target(url)?;
		ensure!(
			!self.exits.is_empty(),
			t(
				"Для Doctor нужны выходы",
				"doctor requires upstreams",
				"Doctor 需要出站"
			)
		);
		let mut failed = false;
		let probes = self.probes(url).await?;
		let (labels, routes) = self.describe_checks(&probes);
		let upstream = t("Выход", "upstream", "出站");
		for (label, probe) in labels.into_iter().zip(probes) {
			failed |= !probe.passed();
			match probe.response {
				Ok(s) => println!("{upstream} {label} -> {host}: TLS OK, HTTP {s}"),
				Err(e) if e.is::<tokio::time::error::Elapsed>() => {
					eprintln!(
						"{upstream} {label} -> {host}: {}",
						t("истекло время ожидания", "timeout", "超时")
					)
				}
				Err(e) => eprintln!("{upstream} {label} -> {host}: {e:#}"),
			}
		}
		for (name, via) in routes {
			println!(
				"{} {name} -> {}",
				t("Вход", "listener", "入站"),
				via.as_deref()
					.unwrap_or(t("недоступно", "unavailable", "不可用"))
			);
			failed |= via.is_none();
		}
		ensure!(
			!failed,
			t(
				"Не все проверки пройдены",
				"one or more checks failed",
				"部分检查失败"
			)
		);
		Ok(())
	}
}
