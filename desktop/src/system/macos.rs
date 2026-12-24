use super::*;

#[derive(Serialize, Deserialize)]
pub(super) enum Key {
	Proxy { service: String, secure: bool },
	Dns { service: String },
}

#[derive(Serialize, Deserialize, PartialEq)]
pub(super) enum Value {
	Proxy {
		enabled: bool,
		host: String,
		port: u16,
	},
	Dns(Vec<IpAddr>),
}

fn networksetup(args: &[&str]) -> Result<String> {
	let result = output(Command::new("/usr/sbin/networksetup").args(args))?;
	ensure!(
		!result.contains("** Error:") && !result.contains("not a recognized network service"),
		"macOS не применила настройки. Проверьте права и имя сетевой службы"
	);
	Ok(result)
}

fn proxy_value(raw: &str) -> Result<Value> {
	let field = |key| {
		raw.lines()
			.find_map(|line| line.strip_prefix(key))
			.map(str::trim)
			.context("Не удалось прочитать системный прокси macOS")
	};
	ensure!(
		field("Authenticated Proxy Enabled:")? == "0",
		"Системный прокси macOS настроен с авторизацией"
	);
	let enabled = match field("Enabled:")? {
		"Yes" => true,
		"No" => false,
		_ => bail!("Неизвестный режим прокси macOS"),
	};
	Ok(Value::Proxy {
		enabled,
		host: field("Server:")?.into(),
		port: field("Port:")?.parse()?,
	})
}

fn dns_value(raw: &str) -> Result<Value> {
	if raw.starts_with("There aren't any DNS Servers set on ") {
		return Ok(Value::Dns(Vec::new()));
	}
	ensure!(!raw.is_empty(), "Не удалось прочитать DNS macOS");
	Ok(Value::Dns(
		raw.lines()
			.map(str::parse)
			.collect::<std::result::Result<_, _>>()?,
	))
}

impl Key {
	pub(super) fn plan(
		proxy: Option<SocketAddr>,
		dns: Option<IpAddr>,
		adapter: &str,
	) -> Result<Vec<(Self, Value)>> {
		let mut plan = vec![];
		let service = adapter_name(adapter)?;
		if let Some(addr) = proxy {
			for secure in [false, true] {
				plan.push((
					Self::Proxy {
						service: service.into(),
						secure,
					},
					Value::Proxy {
						enabled: true,
						host: addr.ip().to_string(),
						port: addr.port(),
					},
				));
			}
		}
		if let Some(ip) = dns {
			plan.push((
				Self::Dns {
					service: service.into(),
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
			Self::Proxy { service, secure } => {
				let flag = if *secure {
					"-getsecurewebproxy"
				} else {
					"-getwebproxy"
				};
				proxy_value(&networksetup(&[flag, adapter_name(service)?])?)
			}
			Self::Dns { service } => {
				dns_value(&networksetup(&["-getdnsservers", adapter_name(service)?])?)
			}
		}
	}

	fn write(&self, value: &Value) -> Result<()> {
		match (self, value) {
			(
				Self::Proxy { service, secure },
				Value::Proxy {
					enabled,
					host,
					port,
				},
			) => {
				let service = adapter_name(service)?;
				let (flag, switch) = if *secure {
					("-setsecurewebproxy", "-setsecurewebproxystate")
				} else {
					("-setwebproxy", "-setwebproxystate")
				};
				if !host.is_empty() {
					networksetup(&[flag, service, host, &port.to_string(), "off"])?;
				}
				if !enabled {
					networksetup(&[switch, service, "off"])?;
				}
			}
			(Self::Dns { service }, Value::Dns(servers)) => {
				let mut args = vec![
					"-setdnsservers".to_owned(),
					adapter_name(service)?.to_owned(),
				];
				if servers.is_empty() {
					args.push("Empty".into());
				} else {
					args.extend(servers.iter().map(IpAddr::to_string));
				}
				networksetup(&args.iter().map(String::as_str).collect::<Vec<_>>())?;
			}
			_ => bail!("Некорректный журнал macOS"),
		}
		Ok(())
	}

	fn restored(&self, before: &Value, current: &Value) -> bool {
		// networksetup выключает прокси с пустой исходной конфигурацией, но сохраняет
		// в неактивных полях адрес последнего сервера.
		before == current
			|| matches!((before,current),
			(Value::Proxy {enabled:false, host,..},Value::Proxy {enabled:false,..}) if host.is_empty())
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn parse_networksetup() -> Result<()> {
		let disabled =
			proxy_value("Enabled: No\nServer: \nPort: 0\nAuthenticated Proxy Enabled: 0")?;
		let plan = Key::plan(Some("127.0.0.1:8080".parse()?), None, "Wi-Fi")?;
		assert!(plan[0].0.restored(
			&disabled,
			&proxy_value(
				"Enabled: No\nServer: 127.0.0.1\nPort: 8080\nAuthenticated Proxy Enabled: 0"
			)?
		));
		assert!(
			proxy_value(
				"Enabled: Yes\nServer: private\nPort: 1234\nAuthenticated Proxy Enabled: 1"
			)
			.is_err()
		);
		assert!(
			matches!(dns_value("There aren't any DNS Servers set on Wi-Fi.")?,Value::Dns(servers) if servers.is_empty())
		);
		assert!(dns_value("Unexpected response").is_err());
		Ok(())
	}
}
