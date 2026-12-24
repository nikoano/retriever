// SSID — только удобная привязка. Доверие к сетям она не устанавливает.
#[cfg(unix)]
use std::process::Stdio;

#[cfg(unix)]
async fn output(program: &str, args: &[&str]) -> Option<String> {
	let mut command = tokio::process::Command::new(program);
	command
		.args(args)
		.kill_on_drop(true)
		.stdin(Stdio::null())
		.stderr(Stdio::null());
	let result = command.output().await.ok()?;
	if !result.status.success() {
		return None;
	}
	String::from_utf8(result.stdout).ok()
}

#[cfg(target_os = "linux")]
pub async fn current() -> Option<String> {
	// Используем только уже известные NetworkManager сети.
	let list = output(
		"nmcli",
		&[
			"-t",
			"-e",
			"no",
			"-f",
			"ACTIVE,SSID",
			"device",
			"wifi",
			"list",
			"--rescan",
			"no",
		],
	)
	.await?;
	list.lines()
		.find_map(|s| s.strip_prefix("yes:"))
		.filter(|s| !s.is_empty())
		.map(str::to_owned)
}

#[cfg(windows)]
pub async fn current() -> Option<String> {
	tokio::task::spawn_blocking(wlan::connected_ssid)
		.await
		.ok()
		.flatten()
}

#[cfg(any(windows, test))]
fn ssid(bytes: &[u8; 32], len: u32) -> Option<String> {
	// SSID задан длиной в байтах. Замена некорректных символов или trim могут выбрать чужой профиль.
	let text = std::str::from_utf8(bytes.get(..len as usize)?).ok()?;
	(!text.is_empty() && !text.chars().any(char::is_control)).then(|| text.to_owned())
}

#[cfg(windows)]
mod wlan {
	use std::ptr::{NonNull, null, null_mut};
	use windows_sys::Win32::{
		Foundation::{ERROR_SUCCESS, HANDLE},
		NetworkManagement::WiFi::{
			WLAN_API_VERSION_2_0, WLAN_CONNECTION_ATTRIBUTES, WLAN_INTERFACE_INFO, WlanCloseHandle,
			WlanEnumInterfaces, WlanFreeMemory, WlanOpenHandle, WlanQueryInterface,
			wlan_interface_state_connected, wlan_intf_opcode_current_connection,
		},
	};

	struct Client(HANDLE);

	impl Drop for Client {
		fn drop(&mut self) {
			unsafe {
				WlanCloseHandle(self.0, null());
			}
		}
	}

	struct Buffer<T>(NonNull<T>);

	impl<T> Drop for Buffer<T> {
		fn drop(&mut self) {
			unsafe {
				WlanFreeMemory(self.0.as_ptr().cast());
			}
		}
	}

	pub(super) fn connected_ssid() -> Option<String> {
		let mut raw = null_mut();
		let mut version = 0;
		if unsafe { WlanOpenHandle(WLAN_API_VERSION_2_0, null(), &mut version, &mut raw) }
			!= ERROR_SUCCESS
		{
			return None;
		}
		let client = Client(raw);
		let mut list = null_mut();
		if unsafe { WlanEnumInterfaces(client.0, null(), &mut list) } != ERROR_SUCCESS {
			return None;
		}
		let _list = Buffer(NonNull::new(list)?);
		// Последнее поле WLAN_INTERFACE_INFO_LIST — массив переменной длины.
		let interfaces = unsafe {
			std::slice::from_raw_parts(
				(&raw const (*list).InterfaceInfo).cast::<WLAN_INTERFACE_INFO>(),
				(*list).dwNumberOfItems as usize,
			)
		};
		interfaces
			.iter()
			.filter(|i| i.isState == wlan_interface_state_connected)
			.find_map(|iface| client.ssid(iface))
	}

	impl Client {
		fn ssid(&self, iface: &WLAN_INTERFACE_INFO) -> Option<String> {
			let mut raw = null_mut();
			let mut size = 0;
			let status = unsafe {
				WlanQueryInterface(
					self.0,
					&iface.InterfaceGuid,
					wlan_intf_opcode_current_connection,
					null(),
					&mut size,
					&mut raw,
					null_mut(),
				)
			};
			if status != ERROR_SUCCESS {
				return None;
			}
			let info = Buffer(NonNull::new(raw)?.cast::<WLAN_CONNECTION_ATTRIBUTES>());
			if (size as usize) < size_of::<WLAN_CONNECTION_ATTRIBUTES>() {
				return None;
			}
			// Для current_connection API возвращает WLAN_CONNECTION_ATTRIBUTES.
			let info = unsafe { info.0.as_ref() };
			if info.isState != wlan_interface_state_connected {
				return None;
			}
			let network = &info.wlanAssociationAttributes.dot11Ssid;
			super::ssid(&network.ucSSID, network.uSSIDLength)
		}
	}
}

#[cfg(target_os = "macos")]
pub async fn current() -> Option<String> {
	let list = output("/usr/sbin/networksetup", &["-listallhardwareports"]).await?;
	let wifi = list
		.split("\n\n")
		.find(|p| p.contains("Wi-Fi") || p.contains("AirPort"))?;
	let iface = wifi.lines().find_map(|l| l.strip_prefix("Device: "))?;
	let line = output("/usr/sbin/networksetup", &["-getairportnetwork", iface]).await?;
	airport_ssid(&line).map(str::to_owned)
}

#[cfg(any(target_os = "macos", test))]
fn airport_ssid(line: &str) -> Option<&str> {
	line.trim_end_matches(['\r', '\n'])
		.strip_prefix("Current Wi-Fi Network: ")
		.filter(|name| !name.is_empty() && !name.chars().any(char::is_control))
}

#[cfg(test)]
mod tests {
	use super::{airport_ssid, ssid};

	#[test]
	fn airport_output_preserves_trailing_spaces() {
		assert_eq!(
			airport_ssid("Current Wi-Fi Network:  office  \r\n"),
			Some(" office  ")
		);
		assert_eq!(airport_ssid("Current Wi-Fi Network: \n"), None);
		assert_eq!(
			airport_ssid("You are not associated with an AirPort network."),
			None
		);
	}

	#[test]
	fn ssid_is_exact_and_length_delimited() {
		for name in [" Офис: Wi-Fi ", "网络", "12345678901234567890123456789012"] {
			let mut bytes = [0xff; 32];
			bytes[..name.len()].copy_from_slice(name.as_bytes());
			assert_eq!(ssid(&bytes, name.len() as u32).as_deref(), Some(name));
		}
	}

	#[test]
	fn invalid_or_hidden_network_cannot_select_a_profile() {
		assert!(ssid(&[b'a'; 32], 0).is_none());
		assert!(ssid(&[b'a'; 32], 33).is_none());
		assert!(ssid(&[0xff; 32], 1).is_none());
		assert!(ssid(&[0; 32], 4).is_none());
	}
}
