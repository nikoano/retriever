use crate::controller::Options;
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use retriever_core::language::t;
use serde::{Deserialize, Serialize};
use std::{fs, io::Write, path::PathBuf};
use zeroize::Zeroizing;

pub fn directory() -> Result<PathBuf> {
	#[cfg(windows)]
	let path = PathBuf::from(std::env::var_os("APPDATA").context("APPDATA")?).join("Retriever");
	#[cfg(target_os = "macos")]
	let path = PathBuf::from(std::env::var_os("HOME").context("HOME")?)
		.join("Library/Application Support/Retriever");
	#[cfg(target_os = "linux")]
	let path = std::env::var_os("XDG_CONFIG_HOME")
		.map(PathBuf::from)
		.filter(|p| p.is_absolute())
		.or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
		.context("HOME")?
		.join("retriever-desktop");
	ensure!(path.is_absolute(), "Путь к профилю должен быть абсолютным");
	Ok(path)
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Profile {
	pub name: String,
	#[serde(default)]
	pub wifi: String,
	pub yaml: String,
	#[serde(default)]
	pub disabled: Vec<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub subscription: Option<crate::subscription::Subscription>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Settings {
	#[serde(default)]
	pub clients: crate::clients::Saved,
	pub active: usize,
	pub profiles: Vec<Profile>,
	pub options: Options,
}

impl Default for Settings {
	fn default() -> Self {
		Self {
			clients: Default::default(),
			active: 0,
			profiles: vec![Profile {
				name: "Основной".into(),
				wifi: String::new(),
				yaml: String::new(),
				disabled: vec![],
				subscription: None,
			}],
			options: Options {
				close_to_tray: true,
				language: "ru".into(),
				..Default::default()
			},
		}
	}
}
impl Settings {
	pub fn profile(&self) -> &Profile {
		&self.profiles[self.active]
	}
	pub fn add(&mut self, name: &str, duplicate: bool) -> Result<()> {
		let name = name.trim();
		ensure!(
			!name.is_empty() && name.chars().count() <= 64 && !name.chars().any(char::is_control),
			t(
				"Введите имя профиля (1–64 символа)",
				"Enter a profile name (1–64 characters)",
				"请输入配置文件名称（1 至 64 个字符）"
			)
		);
		ensure!(
			!self
				.profiles
				.iter()
				.any(|p| p.name.eq_ignore_ascii_case(name)),
			t(
				"Это имя уже занято",
				"This name is already in use",
				"此名称已被使用"
			)
		);
		let mut profile = if duplicate {
			self.profile().clone()
		} else {
			Profile {
				name: String::new(),
				wifi: String::new(),
				yaml: String::new(),
				disabled: vec![],
				subscription: None,
			}
		};
		profile.name = name.into();
		profile.wifi.clear();
		profile.subscription = None;
		self.active = self.profiles.len();
		self.profiles.push(profile);
		Ok(())
	}
	pub fn delete(&mut self) {
		self.profiles.remove(self.active);
		if self.profiles.is_empty() {
			self.profiles = Self::default().profiles;
		}
		self.active = self.active.min(self.profiles.len() - 1);
	}
}

const CURRENT_VERSION: u32 = if cfg!(target_os = "linux") { 2 } else { 1 };

#[derive(Serialize, Deserialize)]
struct Envelope {
	version: u32,
	data: String,
}

pub struct Store {
	pub dir: PathBuf,
	version: u32,
	#[cfg(not(windows))]
	key: Option<Zeroizing<Vec<u8>>>,
}

pub struct Pending {
	file: tempfile::NamedTempFile,
	path: PathBuf,
}

impl Pending {
	pub fn commit(self) -> Result<()> {
		self.file.persist(self.path).context(t(
			"Не удалось заменить файл настроек",
			"Could not replace the settings file",
			"无法替换设置文件",
		))?;
		Ok(())
	}
}

impl Store {
	pub fn new(dir: PathBuf) -> Self {
		Self {
			dir,
			version: CURRENT_VERSION,
			#[cfg(not(windows))]
			key: None,
		}
	}
	fn path(&self) -> PathBuf {
		self.dir.join("settings.json")
	}

	pub async fn load(&mut self) -> Result<Settings> {
		if !self.path().try_exists()? {
			return Ok(Settings::default());
		}
		let env: Envelope = serde_json::from_slice(&fs::read(self.path())?)?;
		if env.version != 1 && env.version != CURRENT_VERSION {
			bail!(
				"Неизвестный формат настроек v{}. Файл не изменён",
				env.version
			)
		}
		self.version = env.version;
		let plain = self.crypt(STANDARD.decode(&env.data)?, false).await?;
		let settings: Settings = serde_json::from_slice(&plain)?;
		ensure!(
			settings.active < settings.profiles.len(),
			t(
				"Нет активного профиля",
				"No active profile",
				"没有活动配置文件"
			)
		);
		Ok(settings)
	}

	pub async fn save(&mut self, settings: &Settings) -> Result<()> {
		self.prepare(settings).await?.commit()
	}

	pub async fn prepare(&mut self, settings: &Settings) -> Result<Pending> {
		let path = self.path();
		if path.try_exists()? {
			ensure!(
				path.symlink_metadata()?.file_type().is_file(),
				t(
					"Путь к настройкам занят другим объектом",
					"Another item already occupies the settings path",
					"设置路径已被其他对象占用"
				)
			);
		}
		let cipher = self.crypt(serde_json::to_vec(settings)?, true).await?;
		let env = Envelope {
			version: self.version,
			data: STANDARD.encode(cipher.as_slice()),
		};
		let mut file = tempfile::NamedTempFile::new_in(&self.dir)?;
		file.write_all(&serde_json::to_vec(&env)?)?;
		file.as_file().sync_all()?;
		Ok(Pending { file, path })
	}
	#[cfg(not(windows))]
	fn key_name(&self) -> Result<String> {
		#[cfg(target_os = "linux")]
		if self.version == 2 {
			use sha2::{Digest, Sha256};
			use std::os::unix::ffi::OsStrExt;
			let path = self.dir.canonicalize()?;
			let id = Sha256::digest(path.as_os_str().as_bytes());
			return Ok(format!("profiles-{}", STANDARD.encode(id)));
		}
		Ok("profiles".into())
	}

	pub async fn clear(&mut self) -> Result<Option<&'static str>> {
		if !self.path().try_exists()? {
			return Ok(None);
		}
		#[cfg(not(windows))]
		let key = self.key_name()?;
		fs::remove_file(self.path())?;
		self.version = CURRENT_VERSION;
		#[cfg(not(windows))]
		{
			self.key = None;
			// После удаления файла состояние интерфейса тоже нужно сбросить,
			// даже если хранилище ключей уже недоступно.
			if vault::delete(&key).await.is_err() {
				return Ok(Some(t(
					"Настройки сброшены. Не удалось удалить ключ из системного хранилища",
					"Settings reset. Could not remove the key from the system keychain.",
					"设置已重置。无法从系统密钥库中移除密钥。",
				)));
			}
		}
		Ok(None)
	}

	#[cfg(not(windows))]
	async fn crypt(&mut self, bytes: Vec<u8>, encrypt: bool) -> Result<Zeroizing<Vec<u8>>> {
		use ring::{
			aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
			rand::{SecureRandom, SystemRandom},
		};
		let mut data = Zeroizing::new(bytes);
		if self.key.is_none() {
			self.key = Some(
				vault::get(&self.key_name()?, encrypt && !self.path().try_exists()?)
					.await
					.context(t(
						"Не удалось открыть хранилище ключей системы. Разблокируйте его и повторите сохранение",
						"Could not open the system keychain. Unlock it and try saving again.",
						"无法打开系统密钥库。请解锁后重新保存。",
					))?,
			);
		}
		let key = LessSafeKey::new(
			UnboundKey::new(&AES_256_GCM, self.key.as_ref().unwrap())
				.map_err(|_| anyhow::anyhow!("Некорректный ключ профиля"))?,
		);
		let aad = Aad::from(if self.version == 1 {
			b"retriever-desktop:settings:v1"
		} else {
			b"retriever-desktop:settings:v2"
		});
		if encrypt {
			let mut nonce = [0; 12];
			SystemRandom::new()
				.fill(&mut nonce)
				.map_err(|_| anyhow::anyhow!("random"))?;
			key.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), aad, &mut *data)
				.map_err(|_| anyhow::anyhow!("Ошибка шифрования"))?;
			data.extend_from_slice(&nonce);
		} else {
			ensure!(data.len() >= 28, "Повреждён файл настроек");
			let len = data.len() - 12;
			let nonce = Nonce::try_assume_unique_for_key(&data[len..])
				.map_err(|_| anyhow::anyhow!("nonce"))?;
			let size = key
				.open_in_place(nonce, aad, &mut data[..len])
				.map_err(|_| {
					anyhow::anyhow!("Файл повреждён либо создан для другого пользователя")
				})?
				.len();
			data.truncate(size);
		}
		Ok(data)
	}

	#[cfg(windows)]
	async fn crypt(&mut self, input: Vec<u8>, encrypt: bool) -> Result<Zeroizing<Vec<u8>>> {
		use std::ptr::{null, null_mut};
		use windows_sys::Win32::{
			Foundation::LocalFree,
			Security::Cryptography::{
				CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
			},
		};
		let mut data = Zeroizing::new(input);
		let blob = CRYPT_INTEGER_BLOB {
			cbData: data.len().try_into()?,
			pbData: data.as_mut_ptr(),
		};
		let mut output = CRYPT_INTEGER_BLOB::default();
		// DPAPI выделяет память, вернуть её необходимо через LocalFree.
		unsafe {
			let ok = if encrypt {
				CryptProtectData(
					&blob,
					null(),
					null(),
					null(),
					null(),
					CRYPTPROTECT_UI_FORBIDDEN,
					&mut output,
				)
			} else {
				CryptUnprotectData(
					&blob,
					null_mut(),
					null(),
					null(),
					null(),
					CRYPTPROTECT_UI_FORBIDDEN,
					&mut output,
				)
			};
			if ok == 0 {
				return Err(std::io::Error::last_os_error().into());
			}
			let bytes = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
			let result = Zeroizing::new(bytes.to_vec());
			zeroize::Zeroize::zeroize(bytes);
			LocalFree(output.pbData.cast());
			Ok(result)
		}
	}
}

#[cfg(not(windows))]
mod vault {
	use super::*;
	use ring::rand::{SecureRandom, SystemRandom};
	const SERVICE: &str = "org.retriever.desktop";
	fn random() -> Result<Zeroizing<Vec<u8>>> {
		let mut key = Zeroizing::new(vec![0; 32]);
		SystemRandom::new()
			.fill(&mut key)
			.map_err(|_| anyhow::anyhow!("random"))?;
		Ok(key)
	}

	#[cfg(target_os = "linux")]
	async fn connect() -> Result<secret_service::SecretService<'static>> {
		Ok(secret_service::SecretService::connect(secret_service::EncryptionType::Dh).await?)
	}
	#[cfg(target_os = "linux")]
	pub async fn get(name: &str, create: bool) -> Result<Zeroizing<Vec<u8>>> {
		use std::collections::HashMap;
		let service = connect().await?;
		let attributes = HashMap::from([("application", SERVICE), ("key", name)]);
		let items = service.search_items(attributes.clone()).await?;
		if let Some(item) = items.unlocked.first().or_else(|| items.locked.first()) {
			if item.is_locked().await? {
				item.unlock().await?;
			}
			return Ok(Zeroizing::new(item.get_secret().await?));
		}
		ensure!(create, "Ключ профиля отсутствует");
		let key = random()?;
		let collection = service.get_default_collection().await?;
		if collection.is_locked().await? {
			collection.unlock().await?;
		}
		collection
			.create_item(
				"Retriever Desktop",
				attributes,
				&key,
				false,
				"application/octet-stream",
			)
			.await?;
		Ok(key)
	}
	#[cfg(target_os = "linux")]
	pub async fn delete(name: &str) -> Result<()> {
		// В Linux ключ v1 общий для всех каталогов настроек одного пользователя.
		if name == "profiles" {
			return Ok(());
		}
		let service = connect().await?;
		let items = service
			.search_items(std::collections::HashMap::from([
				("application", SERVICE),
				("key", name),
			]))
			.await?;
		for item in items.unlocked.iter().chain(&items.locked) {
			item.delete().await?;
		}
		Ok(())
	}

	#[cfg(target_os = "macos")]
	pub async fn get(name: &str, create: bool) -> Result<Zeroizing<Vec<u8>>> {
		use security_framework::passwords::{get_generic_password, set_generic_password};
		match get_generic_password(SERVICE, name) {
			Ok(bytes) => Ok(Zeroizing::new(bytes)),
			Err(error) if create && error.code() == -25300 => {
				let key = random()?;
				set_generic_password(SERVICE, name, &key)?;
				Ok(key)
			}
			Err(error) => Err(error.into()),
		}
	}
	#[cfg(target_os = "macos")]
	pub async fn delete(name: &str) -> Result<()> {
		Ok(security_framework::passwords::delete_generic_password(
			SERVICE, name,
		)?)
	}
}

#[cfg(test)]
pub fn fixture(dir: &std::path::Path) -> Store {
	let store = Store::new(dir.into());
	#[cfg(not(windows))]
	let store = Store {
		key: Some(Zeroizing::new(vec![37; 32])),
		..store
	};
	store
}

#[cfg(test)]
mod tests {
	use super::*;

	#[tokio::test]
	async fn version_one_profiles_load_without_rewriting_the_file() -> Result<()> {
		let root = tempfile::tempdir()?;
		let mut store = fixture(root.path());
		store.version = 1;
		let plain=br#"{"active":1,"profiles":[{"name":"old","yaml":""},{"name":"home","wifi":"home-network","yaml":"socks: {listen: '127.0.0.1:1080'}","disabled":["socks"]}],"options":{"language":"en","autoConnect":true}}"#;
		let encrypted = store.crypt(plain.to_vec(), true).await?;
		let envelope = serde_json::to_vec(
			&serde_json::json!({"version":1,"data":STANDARD.encode(encrypted.as_slice())}),
		)?;
		fs::write(store.path(), &envelope)?;
		let settings = fixture(root.path()).load().await?;
		assert_eq!(settings.profile().name, "home");
		assert_eq!(settings.profile().wifi, "home-network");
		assert_eq!(settings.profile().disabled, ["socks"]);
		assert_eq!(settings.options.language, "en");
		assert!(settings.options.auto_connect);
		assert!(!settings.options.system_dns);
		assert!(settings.profiles[0].wifi.is_empty());
		assert_eq!(fs::read(store.path())?, envelope);
		Ok(())
	}

	#[cfg(target_os = "linux")]
	#[tokio::test]
	async fn keys_follow_the_directory_and_legacy_reset_leaves_the_shared_key_alone() -> Result<()>
	{
		let first = tempfile::tempdir()?;
		let second = tempfile::tempdir()?;
		let mut store = fixture(first.path());
		let id = store.key_name()?;
		assert_ne!(id, fixture(second.path()).key_name()?);
		let alias = second.path().join("alias");
		std::os::unix::fs::symlink(first.path(), &alias)?;
		assert_eq!(id, fixture(&alias).key_name()?);
		store.version = 1;
		store.save(&Settings::default()).await?;
		let mut old = fixture(first.path());
		let settings = old.load().await?;
		assert_eq!(old.key_name()?, "profiles");
		old.save(&settings).await?;
		assert_eq!(
			serde_json::from_slice::<Envelope>(&fs::read(old.path())?)?.version,
			1
		);
		assert!(old.clear().await?.is_none());
		assert!(!old.path().exists() && old.key.is_none());
		assert_eq!(old.key_name()?, id);
		Ok(())
	}

	#[tokio::test]
	async fn encrypted_profile_survives_restart_and_rejects_tampering() -> Result<()> {
		let root = tempfile::tempdir()?;
		let mut store = fixture(root.path());
		let mut s = store.load().await?;
		s.profiles[0].yaml = "test: my-secret-field".into();
		s.add("Работа", true)?;
		s.profiles[1].disabled.push("ssh1".into());
		s.options.auto_connect = true;
		store.save(&s).await?;
		let encoded = fs::read_to_string(store.path())?;
		assert!(!encoded.contains("my-secret-field"));
		let mut next = fixture(root.path());
		let loaded = next.load().await?;
		assert_eq!(loaded.profile().name, "Работа");
		assert_eq!(loaded.profile().yaml, s.profile().yaml);
		assert_eq!(loaded.profile().disabled, vec!["ssh1"]);
		assert!(loaded.options.auto_connect);
		let mut envelope: Envelope = serde_json::from_str(&encoded)?;
		let mut body = STANDARD.decode(envelope.data)?;
		let i = body.len() / 2;
		body[i] ^= 7;
		envelope.data = STANDARD.encode(body);
		fs::write(next.path(), serde_json::to_vec(&envelope)?)?;
		assert!(next.load().await.is_err());
		Ok(())
	}

	#[test]
	fn profile_names_never_become_paths() -> Result<()> {
		let mut s = Settings::default();
		assert!(s.add("  ", false).is_err());
		s.add("Test", false)?;
		assert!(s.add("test", false).is_err());
		s.delete();
		s.delete();
		assert_eq!(s.profiles.len(), 1);
		assert_eq!(s.active, 0);
		Ok(())
	}
}
