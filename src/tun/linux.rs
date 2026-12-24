use super::*;

pub async fn linux(
	cfg: Config,
	name: &str,
	listener: String,
	sources: Vec<IpNet>,
	routes: Vec<String>,
	exclude: Vec<IpNet>,
) -> Result<()> {
	nix::net::if_::if_nametoindex(name).context("expected an existing TUN interface")?;
	ensure!(
		std::path::Path::new("/dev/net/tun").try_exists()?,
		"missing /dev/net/tun"
	);
	let device = tun_rs::DeviceBuilder::new()
		.name(name)
		.inherit_enable_state()
		.build_async()?;
	let options = Options {
		listener,
		sources,
		routes,
		exclude,
		mtu: device.mtu()?,
	};
	let stop = CancellationToken::new();
	let task = run(cfg, options, Device(device), stop.clone());
	tokio::pin!(task);
	tokio::select! {
		result=&mut task=>result,
		result=runtime::signal()=>{
			stop.cancel();
			task.await?;
			result
		}
	}
}
