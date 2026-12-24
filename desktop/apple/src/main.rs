#[cfg(target_os = "macos")]
fn main() {
	retriever_apple::run(backend::prepare);
}

#[cfg(not(target_os = "macos"))]
fn main() -> anyhow::Result<()> {
	anyhow::bail!("Системное расширение требует macOS")
}

#[cfg(any(test, target_os = "macos"))]
mod backend {
	use anyhow::{Result, ensure};
	use retriever_apple::{DNS4, DNS6, MTU, Tunnel, V4, V6};
	use retriever_core::{
		engine, profile,
		tun::{Options, Vpn},
	};
	use std::{net::IpAddr, sync::Arc};
	use tokio::{
		io::{AsyncRead, AsyncWrite},
		runtime::Runtime,
		task::JoinHandle,
	};
	use tokio_util::sync::CancellationToken;

	struct Session {
		runtime: Runtime,
		vpn: Arc<Vpn>,
		cancel: CancellationToken,
		task: Option<JoinHandle<()>>,
	}

	pub fn prepare<D: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
		payload: &str,
	) -> Result<Box<dyn Tunnel<D>>> {
		retriever_core::init();
		let data: serde_json::Value = serde_json::from_str(payload)?;
		let connection = profile::import(data["link"].as_str().unwrap_or_default())?;
		let mut cfg = retriever_core::parse(&engine::document(&connection.yaml)?)?;
		if !data["dns"].is_null() {
			cfg.dns = serde_json::from_value(data["dns"].clone())?;
			cfg.dns.validate()?;
		}
		let options = Options {
			listener: "apps".into(),
			routes: vec![],
			sources: vec![format!("{V4}/32").parse()?, format!("{V6}/128").parse()?],
			exclude: vec![],
			mtu: MTU,
		};
		let runtime = Runtime::new()?;
		let vpn = runtime.block_on(Vpn::prepare_with_dns(
			cfg,
			options,
			[DNS4.parse()?, DNS6.parse()?],
		))?;
		ensure!(
			!vpn.endpoints().is_empty()
				&& vpn
					.endpoints()
					.iter()
					.all(|endpoint| !endpoint.addr.ip().is_loopback()),
			"Требуется удалённый выход"
		);
		Ok(Box::new(Session {
			runtime,
			vpn: Arc::new(vpn),
			cancel: CancellationToken::new(),
			task: None,
		}))
	}

	impl<D: AsyncRead + AsyncWrite + Unpin + Send + 'static> Tunnel<D> for Session {
		fn remote(&self) -> IpAddr {
			self.vpn.endpoints()[0].addr.ip()
		}

		fn start(&mut self, device: D, failed: Box<dyn FnOnce() + Send>) {
			let vpn = self.vpn.clone();
			let stop = self.cancel.clone();
			self.task = Some(self.runtime.spawn(async move {
				let _ = vpn.run(device, stop.clone()).await;
				if !stop.is_cancelled() {
					failed();
				}
			}));
		}

		fn recover(&self) {
			self.vpn.recover();
		}

		fn stop(mut self: Box<Self>) {
			self.cancel.cancel();
			self.runtime.block_on(async {
				if let Some(task) = self.task.take() {
					let _ = task.await;
				}
				self.vpn.close().await;
			});
		}
	}

	#[cfg(test)]
	mod tests {
		use super::*;
		use tokio::io::{DuplexStream, duplex};

		#[test]
		fn lost_packet_flow_signals_failure() -> Result<()> {
			let mut session = prepare::<DuplexStream>(r#"{"link":"socks5://192.0.2.1:8080"}"#)?;
			let (device, peer) = duplex(4096);
			let (tx, rx) = std::sync::mpsc::channel();
			session.start(device, Box::new(move || tx.send(()).unwrap()));
			drop(peer);
			rx.recv_timeout(std::time::Duration::from_secs(5))?;
			session.stop();
			Ok(())
		}

		#[test]
		fn turn_uses_the_relay_as_the_only_remote() -> Result<()> {
			let private = retriever_core::credentials::turn_keypair()?;
			let public = retriever_core::credentials::turn_keypair()?;
			let mut value = serde_json::json!({"type":"socks5", "address":"proxy.invalid:1080","turnRelay":{
				"address":"turn.invalid:3478", "ip":"192.0.2.3", "peer":"192.0.2.4:56000",
				"privateKeyContent":private.lines().next().unwrap().split_once('=').unwrap().1,
				"publicKey":public.lines().last().unwrap().split_once('=').unwrap().1,
				"auth":{"username":"user","password":"fixture"}}});
			let settings = |v: &serde_json::Value| -> Result<_> {
				let yaml = serde_json::json!({"upstreams":[v]}).to_string();
				let connection = profile::exports(&yaml)?.pop().unwrap();
				Ok(serde_json::json!({"link":connection.link}).to_string())
			};
			let session = prepare::<DuplexStream>(&settings(&value)?)?;
			assert_eq!(session.remote(), "192.0.2.3".parse::<IpAddr>()?);
			session.stop();
			value["turnRelay"]["ip"] = serde_json::json!("127.0.0.1");
			assert!(prepare::<DuplexStream>(&settings(&value)?).is_err());
			Ok(())
		}

		#[test]
		fn accepts_only_portable_remote_connections() -> Result<()> {
			for input in [
				r#"{"link":"socks5://127.0.0.1:8080"}"#,
				r#"{"link":"socks5://10.218.0.2:8080"}"#,
				r#"{"link":"socks5://192.0.2.1:8080","dns":{"mode":"system"}}"#,
				r#"{"link":"socks5://192.0.2.1:8080","dns":{"file":"/etc/hosts"}}"#,
				r#"{"upstreams":[{"type":"direct"}]}"#,
			] {
				assert!(prepare::<DuplexStream>(input).is_err());
			}
			let mut session = prepare::<DuplexStream>(r#"{"link":"socks5://192.0.2.1:8080"}"#)?;
			assert_eq!(session.remote(), "192.0.2.1".parse::<IpAddr>()?);
			let (device, _peer) = duplex(4096);
			let (tx, rx) = std::sync::mpsc::channel();
			session.start(device, Box::new(move || tx.send(()).unwrap()));
			session.recover();
			session.stop();
			assert!(rx.try_recv().is_err());
			Ok(())
		}
	}
}
