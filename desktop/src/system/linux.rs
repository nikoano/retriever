use super::*;

#[derive(Serialize, Deserialize)]
pub(super) enum Key {
	HttpHost,
	HttpPort,
	HttpsHost,
	HttpsPort,
	Mode,
	Dns { adapter: String, uuid: String },
}

#[derive(Serialize, Deserialize, PartialEq)]
pub(super) enum Value {
	Gnome(String),
	Dns([String; 4]),
}

fn nmcli(args: &[&str]) -> Result<String> {
	output(
		Command::new("/usr/bin/nmcli")
			.args(["--wait", "10", "--escape", "no"])
			.args(args),
	)
}

fn active_uuid(adapter: &str) -> Result<String> {
	let id = nmcli(&[
		"-g",
		"GENERAL.CON-UUID",
		"device",
		"show",
		adapter_name(adapter)?,
	])?;
	ensure!(
		id.len() == 36 && id.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-'),
		"Нет активного подключения NetworkManager для этого интерфейса"
	);
	Ok(id)
}

fn gsettings(args: &[&str]) -> Result<String> {
	output(Command::new("/usr/bin/gsettings").args(args))
}

fn dns_values(raw: &str) -> Result<[String; 4]> {
	let mut items = raw.lines();
	let mut values = [String::new(), String::new(), String::new(), String::new()];
	for (i, dst) in values.iter_mut().enumerate() {
		let value = items
			.next()
			.context("Не удалось прочитать параметры DNS NetworkManager")?;
		*dst = if i % 2 == 0 {
			if value.is_empty() || value == "--" {
				continue;
			}
			let ips: Vec<_> = value.split(',').map(str::trim).collect();
			ensure!(
				ips.iter()
					.all(|ip| ip.parse::<IpAddr>().is_ok_and(|a| a.is_ipv4() == (i == 0))),
				"Поддерживаются только обычные адреса DNS в NetworkManager"
			);
			ips.join(",")
		} else {
			ensure!(
				matches!(value, "yes" | "no"),
				"Не удалось определить режим DNS NetworkManager"
			);
			value.to_owned()
		};
	}
	ensure!(
		items.next().is_none(),
		"Неоднозначные параметры NetworkManager"
	);
	Ok(values)
}

impl Key {
	pub(super) fn plan(
		proxy: Option<SocketAddr>,
		dns: Option<IpAddr>,
		adapter: &str,
	) -> Result<Vec<(Self, Value)>> {
		let mut plan = vec![];
		if let Some(addr) = proxy {
			ensure!(
				gsettings(&["get", "org.gnome.system.proxy.http", "use-authentication"])?
					== "false",
				"Системный прокси GNOME настроен с авторизацией. Отключите её перед переключением"
			);
			let host = format!("'{}'", addr.ip());
			let port = addr.port().to_string();
			plan.extend([
				(Self::HttpHost, Value::Gnome(host.clone())),
				(Self::HttpPort, Value::Gnome(port.clone())),
				(Self::HttpsHost, Value::Gnome(host)),
				(Self::HttpsPort, Value::Gnome(port)),
				(Self::Mode, Value::Gnome("'manual'".into())),
			]);
		}
		if let Some(ip) = dns {
			let uuid = active_uuid(adapter)?;
			let mut values = [String::new(), "yes".into(), String::new(), "yes".into()];
			values[if ip.is_ipv4() { 0 } else { 2 }] = ip.to_string();
			plan.push((
				Self::Dns {
					adapter: adapter.to_owned(),
					uuid,
				},
				Value::Dns(values),
			));
		}
		Ok(plan)
	}

	fn gnome(&self) -> Result<(&'static str, &'static str)> {
		Ok(match self {
			Self::HttpHost => ("org.gnome.system.proxy.http", "host"),
			Self::HttpPort => ("org.gnome.system.proxy.http", "port"),
			Self::HttpsHost => ("org.gnome.system.proxy.https", "host"),
			Self::HttpsPort => ("org.gnome.system.proxy.https", "port"),
			Self::Mode => ("org.gnome.system.proxy", "mode"),
			Self::Dns { .. } => bail!("Некорректный параметр GNOME"),
		})
	}
}

impl Setting for Key {
	type Value = Value;

	fn read(&self) -> Result<Value> {
		if let Self::Dns { uuid, .. } = self {
			let raw = nmcli(&[
				"-g",
				"ipv4.dns,ipv4.ignore-auto-dns,ipv6.dns,ipv6.ignore-auto-dns",
				"connection",
				"show",
				"uuid",
				uuid,
			])?;
			return Ok(Value::Dns(dns_values(&raw)?));
		}
		let (schema, key) = self.gnome()?;
		Ok(Value::Gnome(gsettings(&["get", schema, key])?))
	}

	fn write(&self, value: &Value) -> Result<()> {
		match (self, value) {
			(Self::Dns { adapter, uuid }, Value::Dns(values)) => {
				adapter_name(adapter)?;
				ensure!(
					uuid.len() == 36 && uuid.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-'),
					"Некорректный UUID в журнале"
				);
				let [v4, auto4, v6, auto6] = dns_values(&values.join("\n"))?;
				nmcli(&[
					"connection",
					"modify",
					"--temporary",
					"uuid",
					uuid,
					"ipv4.dns",
					&v4,
					"ipv4.ignore-auto-dns",
					&auto4,
					"ipv6.dns",
					&v6,
					"ipv6.ignore-auto-dns",
					&auto6,
				])?;
			}
			(_, Value::Gnome(value)) => {
				let (schema, key) = self.gnome()?;
				gsettings(&["set", schema, key, value])?;
			}
			_ => bail!("Некорректный журнал NetworkManager"),
		}
		Ok(())
	}

	fn flush(&self, restoring: bool) -> Result<()> {
		if let Self::Dns { adapter, uuid } = self {
			// Если пользователь сменил сеть, не перезапускаем новое подключение.
			let active = active_uuid(adapter);
			if active.as_ref().is_ok_and(|id| id == uuid) {
				nmcli(&["device", "reapply", adapter])?;
			} else if !restoring {
				bail!("Активное подключение изменилось при настройке DNS");
			}
		}
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn preserves_manual_and_dhcp_addresses() -> Result<()> {
		assert_eq!(dns_values("\nno\n\nno")?, ["", "no", "", "no"]);
		assert_eq!(
			dns_values("192.0.2.1, 192.0.2.2\nyes\n2001:db8::1\nno")?,
			["192.0.2.1,192.0.2.2", "yes", "2001:db8::1", "no"]
		);
		assert!(dns_values("192.0.2.1#resolver.invalid\nyes\n\nno").is_err());
		Ok(())
	}
}
