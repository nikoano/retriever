#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(any(test, target_os = "macos"))]
#[path = "vpn/macos.rs"]
mod apple_vpn;
#[path = "../../shared/clients/mod.rs"]
mod clients;
mod controller;
mod install;
mod resume;
#[cfg(windows)]
mod service;
mod store;
mod subscription;
mod system;
mod tray;
mod ui;
#[cfg(any(windows, target_os = "linux"))]
mod vpn;
mod wifi;
#[path = "../../shared/wizard.rs"]
mod wizard;

use anyhow::Result;
use clap::Parser;
use controller::{Action, Controller};
use gpui_kit::*;
use std::{fs, process::ExitCode};

// До exec дочерний процесс может удерживать сокет или файловую блокировку другого теста.
#[cfg(test)]
static TEST_FORK: tokio::sync::RwLock<()> = tokio::sync::RwLock::const_new(());

fn notice(error: &anyhow::Error) {
	eprintln!("Retriever Desktop: {error}");
	rfd::MessageDialog::new()
		.set_title("Retriever Desktop")
		.set_level(rfd::MessageLevel::Error)
		.set_description(error.to_string())
		.show();
}

#[derive(Debug, Parser)]
#[command(name = "retriever-desktop", bin_name = "retriever-desktop", version)]
struct Launch {
	#[cfg(any(windows, target_os = "linux"))]
	#[arg(
		long,
		exclusive = true,
		help = "Снять блокировку и восстановить сеть после сбоя VPN"
	)]
	restore_vpn: bool,
	#[arg(long, hide = true)]
	autostart: bool,
	#[cfg(windows)]
	#[arg(long, help = "Запустить без установки")]
	portable: bool,
	#[cfg(windows)]
	#[arg(long, exclusive = true, hide = true)]
	service: bool,
	#[cfg(windows)]
	#[arg(
		long,
		exclusive = true,
		value_name = "YAML",
		help = "Установить службу Windows"
	)]
	install_service: Option<std::path::PathBuf>,
	#[cfg(windows)]
	#[arg(long, exclusive = true, help = "Обновить службу Windows")]
	update_service: bool,
	#[cfg(windows)]
	#[arg(long, exclusive = true, help = "Удалить службу Windows")]
	remove_service: bool,
	#[cfg(not(windows))]
	#[arg(long, exclusive = true, hide = true, num_args = 2, action = clap::ArgAction::Set, value_names = ["ACTION", "STAGE"])]
	desktop_maintenance: Vec<String>,
	#[cfg_attr(not(windows), arg(long, exclusive = true, hide = true))]
	#[cfg_attr(windows, arg(skip))]
	desktop_restarted: Option<String>,
}

fn main() -> ExitCode {
	let launch = match Launch::try_parse() {
		Ok(options) => options,
		Err(error) if !error.use_stderr() => {
			print!("{error}");
			return ExitCode::SUCCESS;
		}
		Err(error) => {
			#[cfg(windows)]
			notice(&error.into());
			#[cfg(not(windows))]
			eprint!("{error}");
			return ExitCode::from(2);
		}
	};
	if let Err(error) = run(&launch) {
		if !install::failed(launch.desktop_restarted.as_deref()).unwrap_or(false) {
			notice(&error);
		}
		return ExitCode::FAILURE;
	}
	ExitCode::SUCCESS
}

fn run(launch: &Launch) -> Result<()> {
	#[cfg(windows)]
	if service::dispatch(launch)? {
		return Ok(());
	}
	#[cfg(not(windows))]
	if install::startup(launch)? {
		return Ok(());
	}
	let restart = launch.desktop_restarted.clone();
	let dir = store::directory()?;
	fs::create_dir_all(&dir)?;
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
	}
	let lock = fs::File::options()
		.create(true)
		.truncate(false)
		.read(true)
		.write(true)
		.open(dir.join(".lock"))?;
	if let Err(e) = fs2::FileExt::try_lock_exclusive(&lock) {
		if e.kind() != std::io::ErrorKind::WouldBlock
			&& e.raw_os_error() != fs2::lock_contended_error().raw_os_error()
		{
			return Err(e.into());
		}
		#[cfg(any(windows, target_os = "linux"))]
		anyhow::ensure!(!launch.restore_vpn, "Отключите VPN в запущенном приложении");
		fs::write(dir.join(".show"), [])?;
		return Ok(());
	}
	#[cfg(any(windows, target_os = "linux"))]
	if launch.restore_vpn {
		return vpn::restore(&dir);
	}
	let _ = fs::remove_file(dir.join(".show"));
	std::env::set_current_dir(&dir)?;
	retriever_core::init();
	let _ = tracing_subscriber::fmt()
		.with_max_level(tracing::Level::WARN)
		.with_writer(std::io::stderr)
		.try_init();
	let runtime = tokio::runtime::Builder::new_multi_thread()
		.worker_threads(3)
		.enable_all()
		.build()?;
	let mut store = store::Store::new(dir.clone());
	let settings = runtime.block_on(store.load())?;
	#[cfg(windows)]
	let settings = {
		let mut settings = settings;
		settings.options.autostart = install::autostart_enabled();
		settings
	};
	let _entered = runtime.enter();
	let (control, worker) = Controller::start(store, settings);
	let app = control.clone();
	let locale = match app.snapshot().options.language.as_str() {
		"en" => "en",
		"zh-CN" => "zh-CN",
		_ => "ru",
	};
	gpui_kit::application()
		.with_assets(gpui_kit::assets::Assets)
		.run(move |cx| {
			gpui_kit::component::set_locale(locale);
			gpui_kit::init(cx);
			let options = WindowOptions {
				window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
					None,
					size(px(1200.), px(820.)),
					cx,
				))),
				window_min_size: Some(size(px(920.), px(640.))),
				titlebar: Some(TitlebarOptions {
					title: Some("Retriever Desktop".into()),
					..Default::default()
				}),
				app_id: Some("retriever-desktop".to_owned()),
				..Default::default()
			};
			let stage = restart.clone();
			let open = gpui_kit::open_window(options, cx, move |w, cx| {
				let view = cx.new(|cx| ui::Desktop::new(app.clone(), w, cx));
				tray::attach(w, cx, app, view.downgrade(), stage);
				view
			});
			cx.spawn(async move |cx| {
				if let Err(error) = open.await {
					if !install::failed(restart.as_deref()).unwrap_or(false) {
						notice(&error);
					}
					cx.update(|cx| cx.quit());
				}
			})
			.detach();
			cx.activate(true);
		});
	#[cfg(target_os = "macos")]
	retriever_apple::finish();
	control.send(Action::Quit);
	drop(control);
	let update = runtime.block_on(worker)?;
	#[cfg(any(windows, target_os = "linux"))]
	anyhow::ensure!(
		!vpn::pending(&dir),
		"VPN не завершён. Повторите восстановление с правами управления сетью."
	);
	system::restore(&dir)?;
	drop(lock);
	if let Some(package) = update {
		runtime.block_on(package.publish())?;
	}
	Ok(())
}
