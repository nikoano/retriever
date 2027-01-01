use crate::controller::{Action, Controller, Startup};
#[cfg(unix)]
use anyhow::Context as _;
use anyhow::Result;
use gpui_kit::{App, WeakEntity, Window};
#[cfg(not(target_os = "macos"))]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::time::Duration;

#[cfg(windows)]
pub use crate::install::autostart;

#[cfg(unix)]
pub fn autostart(enabled: bool) -> Result<()> {
	use std::{fs, io::Write};
	#[cfg(target_os = "linux")]
	let file = crate::store::directory()?
		.parent()
		.unwrap()
		.join("autostart/retriever-desktop.desktop");
	#[cfg(target_os = "macos")]
	let file = crate::store::directory()?
		.parent()
		.unwrap()
		.parent()
		.unwrap()
		.join("LaunchAgents/org.retriever.desktop.plist");
	if !enabled {
		if file.try_exists()? {
			fs::remove_file(file)?;
		}
		return Ok(());
	}
	let exe = std::env::current_exe()?;
	#[cfg(target_os = "linux")]
	let exe = std::env::var_os("APPIMAGE")
		.map(std::path::PathBuf::from)
		.unwrap_or(exe);
	let path = exe
		.to_str()
		.context("Путь к приложению должен быть в UTF-8")?;
	anyhow::ensure!(
		exe.is_absolute() && !path.chars().any(|c| c.is_control()),
		"Некорректный путь к приложению"
	);
	#[cfg(target_os = "linux")]
	let body = {
		let path = path
			.replace('\\', "\\\\\\\\")
			.replace('"', "\\\\\"")
			.replace('`', "\\\\`")
			.replace('$', "\\\\$")
			.replace('%', "%%");
		format!(
			"[Desktop Entry]\nType=Application\nName=Retriever Desktop\nExec=\"{path}\" --autostart\nTerminal=false\n"
		)
	};
	#[cfg(target_os = "macos")]
	let body = {
		let path = path
			.replace('&', "&amp;")
			.replace('<', "&lt;")
			.replace('>', "&gt;");
		format!(
			r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>Label</key><string>org.retriever.desktop</string><key>ProgramArguments</key><array><string>{path}</string><string>--autostart</string></array><key>RunAtLoad</key><true/></dict></plist>"#
		)
	};
	let dir = file.parent().unwrap();
	fs::create_dir_all(dir)?;
	let mut data = tempfile::NamedTempFile::new_in(dir)?;
	data.write_all(body.as_bytes())?;
	data.persist(file)?;
	Ok(())
}

fn icon() -> Result<Vec<u8>> {
	let input = std::io::Cursor::new(include_bytes!("../assets/tray.png"));
	let mut decoder = png::Decoder::new(input).read_info()?;
	let mut rgba = vec![0; 32 * 32 * 4];
	decoder.next_frame(&mut rgba)?;
	Ok(rgba)
}

#[cfg(target_os = "linux")]
mod linux {
	use super::*;
	use ksni::{TrayMethods, menu::StandardItem};
	use std::sync::mpsc::{Receiver, Sender};

	pub struct Item(Sender<&'static str>, Vec<u8>);
	impl ksni::Tray for Item {
		fn id(&self) -> String {
			"retriever-desktop".into()
		}
		fn title(&self) -> String {
			"Retriever Desktop".into()
		}
		fn icon_pixmap(&self) -> Vec<ksni::Icon> {
			vec![ksni::Icon {
				width: 32,
				height: 32,
				data: self.1.clone(),
			}]
		}
		fn activate(&mut self, _: i32, _: i32, _: Option<String>) {
			let _ = self.0.send("show");
		}
		fn tray_unavailable(&self, _: ksni::Error) -> bool {
			let _ = self.0.send("show");
			false
		}
		fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
			actions()
				.into_iter()
				.map(|(id, label)| {
					StandardItem {
						label: label.into(),
						activate: Box::new(move |t: &mut Self, _| {
							let _ = t.0.send(id);
						}),
						..Default::default()
					}
					.into()
				})
				.collect()
		}
	}
	pub struct Tray(ksni::Handle<Item>, Receiver<&'static str>);
	impl Tray {
		pub fn new() -> Result<Self> {
			let (tx, rx) = std::sync::mpsc::channel();
			let mut argb = icon()?;
			for p in argb.as_chunks_mut::<4>().0 {
				p.rotate_right(1);
			}
			let h = tokio::runtime::Handle::current().block_on(async {
				tokio::time::timeout(Duration::from_secs(2), Item(tx, argb).spawn()).await
			})??;
			Ok(Self(h, rx))
		}
		pub fn online(&self) -> bool {
			!self.0.is_stopped()
		}
		pub fn next(&self) -> Option<String> {
			self.1.try_recv().ok().map(String::from)
		}
	}
	pub fn visible(window: &Window, show: bool) -> Result<()> {
		use x11rb::{connection::Connection, protocol::xproto::ConnectionExt};
		let id = match HasWindowHandle::window_handle(window)
			.map_err(|e| anyhow::anyhow!("{e}"))?
			.as_raw()
		{
			RawWindowHandle::Xcb(w) => w.window.get(),
			RawWindowHandle::Xlib(w) => w.window.try_into()?,
			_ => anyhow::bail!("X11 window required"),
		};
		let (conn, _) = x11rb::connect(None)?;
		if show {
			conn.map_window(id)?.check()?;
		} else {
			conn.unmap_window(id)?.check()?;
		}
		conn.flush()?;
		Ok(())
	}
}

#[cfg(target_os = "linux")]
use linux::Tray;

fn actions() -> [(&'static str, &'static str); 4] {
	[
		("show", "Открыть Retriever"),
		("start", "Запустить"),
		("stop", "Остановить"),
		("quit", "Выход"),
	]
}
#[cfg(not(target_os = "linux"))]
struct Tray(tray_icon::TrayIcon);
#[cfg(not(target_os = "linux"))]
impl Tray {
	fn new() -> Result<Self> {
		use tray_icon::{
			Icon, TrayIconBuilder,
			menu::{Menu, MenuItem},
		};
		let menu = Menu::new();
		for (id, label) in actions() {
			menu.append(&MenuItem::with_id(id, label, true, None))?;
		}
		Ok(Self(
			TrayIconBuilder::new()
				.with_tooltip("Retriever Desktop")
				.with_icon(Icon::from_rgba(icon()?, 32, 32)?)
				.with_menu(Box::new(menu))
				.with_menu_on_left_click(false)
				.build()?,
		))
	}
	fn online(&self) -> bool {
		let _ = &self.0;
		true
	}
	fn next(&self) -> Option<String> {
		use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent, menu::MenuEvent};
		if let Ok(event) = MenuEvent::receiver().try_recv() {
			return Some(event.id.as_ref().to_string());
		}
		while let Ok(event) = TrayIconEvent::receiver().try_recv() {
			if matches!(
				event,
				TrayIconEvent::Click {
					button: MouseButton::Left,
					button_state: MouseButtonState::Up,
					..
				}
			) {
				return Some("show".into());
			}
		}
		None
	}
}

#[cfg(windows)]
fn hwnd(w: &Window) -> Option<windows_sys::Win32::Foundation::HWND> {
	if let RawWindowHandle::Win32(h) = HasWindowHandle::window_handle(w).ok()?.as_raw() {
		Some(h.hwnd.get() as _)
	} else {
		None
	}
}

fn visible(w: &mut Window, cx: &mut App, show: bool) {
	#[cfg(windows)]
	if let Some(handle) = hwnd(w) {
		use windows_sys::Win32::UI::WindowsAndMessaging::*;
		unsafe {
			let command = if !show {
				SW_HIDE
			} else if IsIconic(handle) != 0 {
				SW_RESTORE
			} else {
				SW_SHOW
			};
			ShowWindow(handle, command);
		}
	}
	#[cfg(target_os = "linux")]
	if linux::visible(w, show).is_err() && !show {
		w.minimize_window();
	}
	#[cfg(target_os = "macos")]
	if !show {
		cx.hide();
	}
	if show {
		cx.activate(true);
		w.activate_window();
	}
}

pub fn attach(
	w: &mut Window,
	cx: &mut App,
	control: Controller,
	view: WeakEntity<crate::ui::Desktop>,
	restart: Option<String>,
) {
	let tray = Tray::new().ok().map(std::rc::Rc::new);
	let on_close = control.clone();
	let handle = tray.clone();
	w.on_window_should_close(cx, move |w, cx| {
		if on_close.snapshot().options.close_to_tray && handle.as_ref().is_some_and(|t| t.online())
		{
			visible(w, cx, false);
		} else {
			on_close.send(Action::Quit);
		}
		false
	});
	let mut context = w.to_async(cx);
	cx.spawn(async move |cx| {
		let mut first = true;
		let signal = crate::store::directory().unwrap().join(".show");
		loop {
			cx.background_executor()
				.timer(Duration::from_millis(220))
				.await;
			if context
				.update(|w, cx| {
					let state = control.snapshot();
					if state.exit {
						cx.quit();
						return;
					}
					let mut show = signal.exists() && std::fs::remove_file(&signal).is_ok();
					if let Some(tray) = &tray {
						while let Some(id) = tray.next() {
							match id.as_str() {
								"start" if !state.running && !state.recovery_pending => {
									if view
										.upgrade()
										.is_some_and(|v| v.read(cx).can_start(&state, cx))
									{
										control.send_from(&state, Action::Start);
									} else {
										show = true;
									}
								}
								"stop" if state.running || state.recovery_pending => {
									control.send(Action::Stop)
								}
								"quit" => control.send(Action::Quit),
								"show" => show = true,
								_ => (),
							}
						}
						if first && state.startup == Startup::Ready && state.options.start_hidden {
							#[cfg(windows)]
							w.minimize_window();
							#[cfg(not(windows))]
							if tray.online() {
								visible(w, cx, false);
							}
						}
					}
					if show {
						visible(w, cx, true);
					}
					if first && state.startup != Startup::Pending {
						first = false;
						let confirmation = match state.startup {
							Startup::Ready => {
								crate::install::ready(restart.as_deref()).map(|_| false)
							}
							Startup::Failed => crate::install::failed(restart.as_deref()),
							Startup::Pending => unreachable!(),
						};
						match confirmation {
							Ok(false) => (),
							Ok(true) => control.send(Action::Quit),
							Err(error) => {
								crate::notice(&error);
								control.send(Action::Quit);
							}
						}
					}
				})
				.is_err()
			{
				break;
			}
		}
	})
	.detach();
}
