use super::*;
use futures_util::{StreamExt, stream};

pub const DEFAULT_URL: &str = "https://registry-1.docker.io/v2/";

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
		"doctor URL cannot include a fragment"
	);
	Ok(())
}

impl Network {
	pub async fn probes(&self, url: &Url) -> Result<Vec<Probe>> {
		let (host, port) = https_target(url)?;
		let path = &url[url::Position::BeforePath..url::Position::AfterQuery];
		let authority = &url[url::Position::BeforeHost..url::Position::AfterPort];
		let mut results = Vec::with_capacity(self.exits.len());
		// Внутри одной проверки не используем резервные выходы и не затрагиваем статистику.
		let mut pending = stream::iter(0..self.exits.len())
			.map(|i| async move {
				let check = async {
					let conn = self.exits[i]
						.connect(host, port, self.diagnostic, true)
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
			})
			.buffered(8);
		for (kind, _, _) in self.upstream_stats() {
			let response = pending.next().await.context("missing diagnostic result")?;
			results.push(Probe { kind, response });
		}
		Ok(results)
	}

	pub async fn doctor(&self, url: &Url) -> Result<()> {
		let (host, _) = https_target(url)?;
		ensure!(!self.exits.is_empty(), "doctor requires upstreams");
		let mut failed = false;
		for (i, probe) in self.probes(url).await?.into_iter().enumerate() {
			failed |= !probe.passed();
			match probe.response {
				Ok(s) => println!("upstream {} -> {host}: TLS OK, HTTP {s}", i + 1),
				Err(e) if e.is::<tokio::time::error::Elapsed>() => {
					eprintln!("upstream {} -> {host}: timeout", i + 1)
				}
				Err(e) => eprintln!("upstream {} -> {host}: {e:#}", i + 1),
			}
		}
		ensure!(!failed, "one or more checks failed");
		Ok(())
	}
}
