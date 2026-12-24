use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
	fs,
	net::{IpAddr, SocketAddr},
	path::Path,
	process::{Command, Stdio},
};
use tempfile::NamedTempFile;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

const JOURNAL: &str = "system-restore.json";

pub fn pending(dir: &Path) -> bool {
	dir.join(JOURNAL).try_exists().unwrap_or(true)
}

pub fn restore(dir: &Path) -> Result<()> {
	restore_with::<Native>(dir)
}

pub struct Plan(Vec<(Native, <Native as Setting>::Value)>);

impl Plan {
	pub fn prepare(proxy: Option<SocketAddr>, dns: Option<IpAddr>, adapter: &str) -> Result<Self> {
		if let Some(addr) = proxy {
			ensure!(
				addr.ip().to_canonical().is_loopback() && addr.port() != 0,
				"Нужен локальный HTTP-прокси"
			);
		}
		if let Some(ip) = dns {
			ensure!(ip.to_canonical().is_loopback(), "Нужен локальный DNS");
		}
		if proxy.is_none() && dns.is_none() {
			return Ok(Self(Vec::new()));
		}
		let steps = Native::plan(proxy, dns, adapter.trim())?;
		// Проверяем доступность всех параметров до смены портов. Перед записью читаем их заново.
		for (key, _) in &steps {
			key.read()?;
		}
		Ok(Self(steps))
	}

	pub fn apply(self, dir: &Path) -> Result<()> {
		if self.0.is_empty() {
			return Ok(());
		}
		install(dir, self.0)
	}
}

#[cfg(target_os = "linux")]
use linux::Key as Native;
#[cfg(target_os = "macos")]
use macos::Key as Native;
#[cfg(windows)]
use windows::Key as Native;

trait Setting: Serialize + DeserializeOwned {
	type Value: Serialize + DeserializeOwned + PartialEq;
	fn read(&self) -> Result<Self::Value>;
	fn write(&self, value: &Self::Value) -> Result<()>;
	fn flush(&self, _restoring: bool) -> Result<()> {
		Ok(())
	}
	fn restored(&self, before: &Self::Value, current: &Self::Value) -> bool {
		before == current
	}
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Change<K, V> {
	key: K,
	before: V,
	applied: V,
}

fn journal<K: Serialize, V: Serialize>(dir: &Path, changes: &[Change<K, V>]) -> Result<()> {
	let mut file = NamedTempFile::new_in(dir)?;
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		file.as_file()
			.set_permissions(fs::Permissions::from_mode(0o600))?;
	}
	serde_json::to_writer(&mut file, changes)?;
	file.as_file().sync_all()?;
	file.persist(dir.join(JOURNAL))?;
	#[cfg(unix)]
	fs::File::open(dir)?.sync_all()?;
	Ok(())
}

fn install<K: Setting>(dir: &Path, plan: Vec<(K, K::Value)>) -> Result<()> {
	fs::create_dir_all(dir)?;
	ensure!(
		!dir.join(JOURNAL).try_exists()?,
		"Сначала нужно восстановить предыдущие настройки сети"
	);
	let mut changed = Vec::new();
	let apply = || -> Result<()> {
		for (key, applied) in plan {
			let before = key.read()?;
			if before == applied {
				continue;
			}
			changed.push(Change {
				key,
				before,
				applied,
			});
			// Журнал должен пережить аварийное завершение между записью и проверкой.
			journal(dir, &changed)?;
			let step = changed.last().unwrap();
			step.key.write(&step.applied)?;
			step.key.flush(false)?;
			ensure!(
				step.key.read()? == step.applied,
				"ОС не применила настройки сети"
			);
		}
		Ok(())
	};
	if let Err(error) = apply() {
		if let Err(rollback) = restore_with::<K>(dir) {
			bail!("{error:#}. Не удалось восстановить настройки сети: {rollback:#}");
		}
		return Err(error);
	}
	Ok(())
}

fn restore_with<K: Setting>(dir: &Path) -> Result<()> {
	let path = dir.join(JOURNAL);
	let file = match fs::File::open(&path) {
		Ok(file) => file,
		Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
		Err(e) => return Err(e.into()),
	};
	let steps: Vec<Change<K, K::Value>> =
		serde_json::from_reader(file).context("Повреждён журнал восстановления сети")?;
	let mut retry = Vec::new();
	let mut failure = None;
	for step in steps.into_iter().rev() {
		let rollback = || -> Result<()> {
			// Пользователь или администратор могли изменить параметр во время работы.
			let current = step.key.read()?;
			if current == step.applied {
				step.key.write(&step.before)?;
				step.key.flush(true)?;
				ensure!(
					step.key.restored(&step.before, &step.key.read()?),
					"ОС не восстановила настройки сети"
				);
			} else if current == step.before {
				// После сбоя запись могла сохраниться до уведомления работающей сети.
				step.key.flush(true)?;
			}
			Ok(())
		};
		if let Err(error) = rollback() {
			retry.push(step);
			failure.get_or_insert(error);
		}
	}
	if let Some(error) = failure {
		retry.reverse();
		journal(dir, &retry)?;
		return Err(error);
	}
	fs::remove_file(path)?;
	Ok(())
}

fn adapter_name(name: &str) -> Result<&str> {
	ensure!(
		!name.is_empty()
			&& name.len() <= 255
			&& !name.starts_with('-')
			&& !name.contains(char::is_control),
		"Укажите имя сетевого адаптера или службы"
	);
	Ok(name)
}

fn output(cmd: &mut Command) -> Result<String> {
	#[cfg(windows)]
	{
		use std::os::windows::process::CommandExt;
		cmd.creation_flags(0x08000000);
	}
	let program = cmd.get_program().to_string_lossy().into_owned();
	let result = cmd
		.env("LC_ALL", "C")
		.stdin(Stdio::null())
		.output()
		.with_context(|| format!("Не удалось запустить {program}"))?;
	ensure!(
		result.status.success(),
		"Ошибка {program}. Проверьте права и имя сетевого подключения"
	);
	Ok(String::from_utf8(result.stdout)?
		.trim_end_matches(['\r', '\n'])
		.to_owned())
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::cell::RefCell;

	#[derive(Clone, Copy, Serialize, Deserialize)]
	enum Fake {
		Proxy,
		Dns,
	}

	#[derive(Default)]
	struct Machine {
		values: [u8; 2],
		fail_on: Option<u8>,
	}

	thread_local! {
		static MOCK: RefCell<Machine> = RefCell::default();
	}

	impl Setting for Fake {
		type Value = u8;
		fn read(&self) -> Result<u8> {
			Ok(MOCK.with_borrow(|m| m.values[*self as usize]))
		}
		fn write(&self, value: &u8) -> Result<()> {
			MOCK.with_borrow_mut(|m| {
				m.values[*self as usize] = *value;
				ensure!(m.fail_on != Some(*value), "Ошибка после изменения");
				Ok(())
			})
		}
	}

	#[test]
	fn recovers_after_restart_preserving_manual_change() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let path = dir.path().join(JOURNAL);
		MOCK.with_borrow_mut(|m| *m = Machine::default());
		install(dir.path(), vec![(Fake::Proxy, 2), (Fake::Dns, 3)])?;
		assert!(path.is_file());
		#[cfg(unix)]
		{
			use std::os::unix::fs::PermissionsExt;
			assert_eq!(path.metadata()?.permissions().mode() & 0o777, 0o600);
		}
		assert!(install(dir.path(), vec![(Fake::Dns, 4)]).is_err());
		Fake::Proxy.write(&5)?;
		restore_with::<Fake>(dir.path())?;
		assert_eq!(Fake::Proxy.read()?, 5);
		assert_eq!(Fake::Dns.read()?, 0);
		assert!(!path.exists());
		restore_with::<Fake>(dir.path())?;
		Ok(())
	}

	#[test]
	fn rolls_back_partial_failure() -> Result<()> {
		let dir = tempfile::tempdir()?;
		MOCK.with_borrow_mut(|m| {
			*m = Machine {
				values: [1, 2],
				fail_on: Some(4),
			}
		});
		assert!(install(dir.path(), vec![(Fake::Proxy, 3), (Fake::Dns, 4)]).is_err());
		assert_eq!(Fake::Proxy.read()?, 1);
		assert_eq!(Fake::Dns.read()?, 2);
		assert!(!dir.path().join(JOURNAL).exists());
		Ok(())
	}

	#[test]
	fn failed_restore_keeps_only_pending_settings() -> Result<()> {
		let dir = tempfile::tempdir()?;
		MOCK.with_borrow_mut(|m| {
			*m = Machine {
				values: [1, 2],
				fail_on: Some(2),
			}
		});
		install(dir.path(), vec![(Fake::Proxy, 3), (Fake::Dns, 4)])?;
		assert!(restore_with::<Fake>(dir.path()).is_err());
		assert_eq!(Fake::Proxy.read()?, 1);
		let pending: Vec<Change<Fake, u8>> =
			serde_json::from_slice(&fs::read(dir.path().join(JOURNAL))?)?;
		assert_eq!(pending.len(), 1);
		assert!(matches!(pending[0].key, Fake::Dns));
		Fake::Proxy.write(&3)?;
		restore_with::<Fake>(dir.path())?;
		assert_eq!(Fake::Proxy.read()?, 3);
		Ok(())
	}

	#[test]
	fn blocks_untrusted_values_before_platform_calls() -> Result<()> {
		for invalid in ["", "--help", "adapter\nname"] {
			assert!(adapter_name(invalid).is_err());
		}
		let dir = tempfile::tempdir()?;
		assert!(Plan::prepare(Some("0.0.0.0:3128".parse()?), None, "").is_err());
		assert!(Plan::prepare(None, Some("8.8.8.8".parse()?), "").is_err());
		fs::write(dir.path().join(JOURNAL), "invalid")?;
		assert!(restore_with::<Fake>(dir.path()).is_err());
		assert_eq!(fs::read(dir.path().join(JOURNAL))?, b"invalid");
		Ok(())
	}
}
