use super::*;
use windows_registry::{CURRENT_USER, LOCAL_MACHINE};
use windows_sys::Win32::Networking::WinInet::{
	INTERNET_OPTION_REFRESH, INTERNET_OPTION_SETTINGS_CHANGED, InternetSetOptionW,
};

const INTERNET: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";

#[derive(Serialize, Deserialize)]
pub(super) enum Key {
	ProxyServer,
	ProxyEnable,
	Dns { guid: String, v6: bool },
}

#[derive(Serialize, Deserialize, PartialEq)]
pub(super) enum Value {
	Server(Option<String>),
	Enabled(Option<u32>),
	Dns(Vec<IpAddr>),
}

fn optional<T>(value: windows_registry::Result<T>) -> Result<Option<T>> {
	match value {
		Ok(value) => Ok(Some(value)),
		Err(e) if e.code().0 as u32 == 0x80070002 => Ok(None),
		Err(e) => Err(e.into()),
	}
}

fn powershell(script: &str) -> Result<Command> {
	let root = std::env::var_os("SystemRoot").context("Не найден Windows PowerShell")?;
	let mut cmd =
		Command::new(Path::new(&root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"));
	cmd.args([
		"-NoLogo",
		"-NoProfile",
		"-NonInteractive",
		"-Command",
		script,
	]);
	Ok(cmd)
}

fn valid_guid(guid: &str) -> Result<()> {
	ensure!(
		guid.len() == 36
			&& guid.bytes().enumerate().all(|(i, b)| {
				if matches!(i, 8 | 13 | 18 | 23) {
					b == b'-'
				} else {
					b.is_ascii_hexdigit()
				}
			}),
		"Не удалось определить GUID сетевого адаптера"
	);
	Ok(())
}

impl Key {
	pub(super) fn plan(
		proxy: Option<SocketAddr>,
		dns: Option<IpAddr>,
		adapter: &str,
	) -> Result<Vec<(Self, Value)>> {
		let mut plan = vec![];
		if let Some(addr) = proxy {
			let key = CURRENT_USER.open(INTERNET)?;
			ensure!(
				optional(key.get_string("AutoConfigURL"))?.is_none_or(|url| url.is_empty()),
				"В настройках Windows уже задан сценарий автонастройки прокси"
			);
			plan.push((
				Self::ProxyServer,
				Value::Server(Some(format!("http={addr};https={addr}"))),
			));
			plan.push((Self::ProxyEnable, Value::Enabled(Some(1))));
		}
		if let Some(ip) = dns {
			let guid = output(
				powershell(
					r#"
				$ErrorActionPreference='Stop'
				$network = Get-NetAdapter | Where-Object { $_.Name -eq $env:RETR_ADAPTER }
				if (@($network).Count -ne 1) { exit 1 }
				([guid]$network.InterfaceGuid).ToString('D')
			"#,
				)?
				.env("RETR_ADAPTER", adapter_name(adapter)?),
			)?;
			valid_guid(&guid)?;
			plan.push((
				Self::Dns {
					guid,
					v6: ip.is_ipv6(),
				},
				Value::Dns(vec![ip]),
			));
		}
		Ok(plan)
	}
}

impl Setting for Key {
	type Value = Value;
	fn read(&self) -> Result<Value> {
		match self {
			Self::ProxyServer => Ok(Value::Server(optional(
				CURRENT_USER.open(INTERNET)?.get_string("ProxyServer"),
			)?)),
			Self::ProxyEnable => Ok(Value::Enabled(optional(
				CURRENT_USER.open(INTERNET)?.get_u32("ProxyEnable"),
			)?)),
			Self::Dns { guid, v6 } => {
				valid_guid(guid)?;
				let family = if *v6 { "Tcpip6" } else { "Tcpip" };
				let path = format!(
					r"SYSTEM\CurrentControlSet\Services\{family}\Parameters\Interfaces\{{{guid}}}"
				);
				// Список от DHCP нельзя записывать обратно как статический.
				let servers = optional(LOCAL_MACHINE.open(path)?.get_string("NameServer"))?
					.unwrap_or_default();
				let addresses = servers
					.split([',', ' ', ';'])
					.filter(|s| !s.is_empty())
					.map(str::parse)
					.collect::<std::result::Result<Vec<IpAddr>, _>>()?;
				ensure!(
					addresses.iter().all(|ip| ip.is_ipv6() == *v6),
					"Не удалось прочитать DNS адаптера"
				);
				Ok(Value::Dns(addresses))
			}
		}
	}

	fn write(&self, value: &Value) -> Result<()> {
		if let (Self::Dns { guid, v6 }, Value::Dns(servers)) = (self, value) {
			valid_guid(guid)?;
			ensure!(
				servers.iter().all(|ip| ip.is_ipv6() == *v6),
				"Некорректные адреса DNS в журнале"
			);
			// В команду не подставляются ни имя подключения, ни данные из журнала.
			output(powershell(r#"
				$ErrorActionPreference='Stop'
				$network = Get-NetAdapter | Where-Object { [guid]$_.InterfaceGuid -eq [guid]$env:RETR_GUID }
				if (@($network).Count -ne 1) { exit 1 }
				$settings = Get-DnsClientServerAddress -InterfaceIndex $network.ifIndex -AddressFamily $env:RETR_FAMILY
				if (@($settings).Count -ne 1) { exit 1 }
				if ($env:RETR_DNS) {
					$settings | Set-DnsClientServerAddress -ServerAddresses ($env:RETR_DNS.Split(','))
				} else {
					$settings | Set-DnsClientServerAddress -ResetServerAddresses
				}
			"#)?.env("RETR_GUID",guid)
				.env("RETR_FAMILY",if *v6 {"IPv6"}else{"IPv4"})
				.env("RETR_DNS",servers.iter().map(IpAddr::to_string).collect::<Vec<_>>().join(",")))
				.context("Windows не разрешила изменить DNS. Нужны права на настройку адаптера")?;
			return Ok(());
		}
		let key = CURRENT_USER.options().write().open(INTERNET)?;
		match (self, value) {
			(Self::ProxyServer, Value::Server(Some(host))) => {
				key.set_string("ProxyServer", host)?
			}
			(Self::ProxyServer, Value::Server(None)) => key.remove_value("ProxyServer")?,
			(Self::ProxyEnable, Value::Enabled(Some(enabled))) => {
				key.set_u32("ProxyEnable", *enabled)?
			}
			(Self::ProxyEnable, Value::Enabled(None)) => key.remove_value("ProxyEnable")?,
			_ => bail!("Некорректный журнал Windows"),
		}
		Ok(())
	}

	fn flush(&self, _restoring: bool) -> Result<()> {
		if matches!(self, Self::Dns { .. }) {
			return Ok(());
		}
		for option in [INTERNET_OPTION_SETTINGS_CHANGED, INTERNET_OPTION_REFRESH] {
			// Эти опции WinINet относятся ко всей сессии, буфер и дескриптор не нужны.
			let ok = unsafe { InternetSetOptionW(std::ptr::null(), option, std::ptr::null(), 0) };
			ensure!(ok != 0, "WinINet не применил настройки прокси");
		}
		Ok(())
	}
}
