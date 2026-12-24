// Служба не использует настройки, хранилище паролей и каталог приложения пользователя.
use anyhow::{Context, Result, bail, ensure};
use retriever_core::engine::{Engine, document, validate};
use sha2::{Digest, Sha256};
use std::{
	ffi::{OsStr, OsString},
	fs::{self, File},
	io::{self, Read},
	os::windows::{
		ffi::{OsStrExt, OsStringExt},
		fs::MetadataExt,
	},
	path::{Path, PathBuf},
	ptr, thread,
	time::{Duration, Instant},
};
use windows_service::{
	define_windows_service,
	service::{
		Service, ServiceAccess, ServiceControl, ServiceControlAccept, ServiceErrorControl,
		ServiceExitCode, ServiceInfo, ServiceSidType, ServiceStartType, ServiceState,
		ServiceStatus, ServiceType,
	},
	service_control_handler::{self, ServiceControlHandlerResult, ServiceStatusHandle},
	service_dispatcher,
	service_manager::{ServiceManager, ServiceManagerAccess},
};
use windows_sys::Win32::{
	Foundation::LocalFree,
	Security::{
		Authorization::{
			ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
			SDDL_REVISION_1,
		},
		LookupAccountNameW, SECURITY_ATTRIBUTES, SECURITY_MAX_SID_SIZE,
	},
	Storage::FileSystem::{CreateDirectoryW, FILE_ATTRIBUTE_REPARSE_POINT},
	System::Com::CoTaskMemFree,
	UI::Shell::{FOLDERID_ProgramFiles, SHGetKnownFolderPath},
};
use zeroize::Zeroizing;

const NAME: &str = "Retriever";
const DISPLAY: &str = "Retriever Service";
const ACCOUNT: &str = r"NT AUTHORITY\LocalService";
const PRIVATE: &str = "private";
const DATA: &str = "data";
const CONFIG: &str = "config.yaml";
const OWNER: &str = "retriever-service.sha256";

fn wide(s: &OsStr) -> Vec<u16> {
	s.encode_wide().chain([0]).collect()
}

// Обе Win32-функции возвращают строку UTF-16 с завершающим нулём.
unsafe fn string(p: *const u16) -> OsString {
	let mut n = 0;
	unsafe {
		while *p.add(n) != 0 {
			n += 1;
		}
		OsString::from_wide(std::slice::from_raw_parts(p, n))
	}
}

fn root() -> Result<PathBuf> {
	let mut ptr = ptr::null_mut();
	// Путь системного каталога получаем у Windows, не из окружения процесса.
	unsafe {
		ensure!(
			SHGetKnownFolderPath(&FOLDERID_ProgramFiles, 0, ptr::null_mut(), &mut ptr) >= 0
				&& !ptr.is_null(),
			"Не найден каталог Program Files"
		);
		let path = PathBuf::from(string(ptr));
		CoTaskMemFree(ptr.cast());
		Ok(path.join(DISPLAY))
	}
}

fn service_sid() -> Result<String> {
	let account = wide(OsStr::new(r"NT SERVICE\Retriever"));
	let mut buf = [0u32; SECURITY_MAX_SID_SIZE as usize / 4];
	let mut size = size_of_val(&buf) as u32;
	let mut domain = [0u16; 256];
	let mut len = domain.len() as u32;
	let mut kind = 0;
	let mut ptr = ptr::null_mut();
	// Буфер SID выровнен и имеет максимальный размер, строка выделяется LocalAlloc.
	unsafe {
		let sid = buf.as_mut_ptr().cast();
		if LookupAccountNameW(
			ptr::null(),
			account.as_ptr(),
			sid,
			&mut size,
			domain.as_mut_ptr(),
			&mut len,
			&mut kind,
		) == 0
			|| ConvertSidToStringSidW(sid, &mut ptr) == 0
		{
			return Err(io::Error::last_os_error().into());
		}
		let text = string(ptr);
		LocalFree(ptr.cast());
		let text = text.to_string_lossy().into_owned();
		ensure!(
			text.starts_with("S-1-5-80-"),
			"Не удалось определить SID службы"
		);
		Ok(text)
	}
}

// ACL применяется при создании. В каталог с правом записи службы нельзя класть EXE или YAML.
fn create_dir(path: &Path, account: &str, access: &str) -> Result<()> {
	let name = wide(path.as_os_str());
	let acl = wide(OsStr::new(&format!(
		"O:BAD:P(A;OICI;FA;;;BA)(A;OICI;FA;;;SY)(A;OICI;{access};;;{account})"
	)));
	let mut descriptor = ptr::null_mut();
	unsafe {
		if ConvertStringSecurityDescriptorToSecurityDescriptorW(
			acl.as_ptr(),
			SDDL_REVISION_1,
			&mut descriptor,
			ptr::null_mut(),
		) == 0
		{
			return Err(io::Error::last_os_error().into());
		}
		let attrs = SECURITY_ATTRIBUTES {
			nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
			lpSecurityDescriptor: descriptor,
			bInheritHandle: 0,
		};
		let status = CreateDirectoryW(name.as_ptr(), &attrs);
		let error = io::Error::last_os_error();
		LocalFree(descriptor);
		if status == 0 {
			return Err(error.into());
		}
	}
	Ok(())
}

fn checked(path: &Path, directory: bool) -> Result<()> {
	let m = path.symlink_metadata()?;
	ensure!(
		m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
			&& if directory { m.is_dir() } else { m.is_file() },
		"Неожиданный тип файла службы"
	);
	Ok(())
}

fn digest(file: &Path) -> Result<String> {
	checked(file, false)?;
	let mut hash = Sha256::new();
	let mut input = File::open(file)?;
	let mut buf = [0; 65536];
	loop {
		let n = input.read(&mut buf)?;
		if n == 0 {
			break;
		}
		hash.update(&buf[..n]);
	}
	let mut s = String::new();
	for byte in hash.finalize() {
		use std::fmt::Write as _;
		write!(s, "{byte:02x}")?;
	}
	Ok(s)
}

fn create(path: &Path, mut input: impl Read) -> Result<()> {
	// Создаём новый файл с унаследованной ACL, не переносим права из каталога загрузок.
	let mut file = File::create_new(path)?;
	if let Err(error) = io::copy(&mut input, &mut file).and_then(|_| file.sync_all()) {
		drop(file);
		let _ = fs::remove_file(path);
		return Err(error.into());
	}
	Ok(())
}

fn image(root: &Path, exe: &Path) -> Result<PathBuf> {
	Ok(root.join(format!("retriever-{}.exe", digest(exe)?)))
}

fn info(exe: &Path, start_type: ServiceStartType) -> ServiceInfo {
	ServiceInfo {
		name: NAME.into(),
		display_name: DISPLAY.into(),
		service_type: ServiceType::OWN_PROCESS,
		start_type,
		error_control: ServiceErrorControl::Normal,
		executable_path: exe.into(),
		launch_arguments: vec!["--service".into()],
		dependencies: vec![],
		account_name: Some(ACCOUNT.into()),
		account_password: None,
	}
}

fn running(service: &Service) -> Result<bool> {
	wait_for_status(|| Ok(service.query_status()?.current_state), false)
}

fn wait_for_status(
	mut query: impl FnMut() -> Result<ServiceState>,
	stopping: bool,
) -> Result<bool> {
	let start = Instant::now();
	loop {
		match query()? {
			ServiceState::Running if !stopping => return Ok(true),
			ServiceState::Stopped => return Ok(false),
			// SCM может вернуть Running до того, как рабочая задача опубликует StopPending.
			ServiceState::Running | ServiceState::StartPending | ServiceState::StopPending => {
				ensure!(
					start.elapsed() < Duration::from_secs(200),
					"Истекло время ожидания SCM"
				);
				thread::sleep(Duration::from_millis(200));
			}
			_ => bail!("Служба в неподдерживаемом состоянии"),
		}
	}
}

fn start(service: &Service) -> Result<()> {
	service.start::<&str>(&[])?;
	ensure!(
		running(service)?,
		"Служба не запустилась. Проверьте конфигурацию, права и доступность портов"
	);
	Ok(())
}

fn stop(service: &Service) -> Result<()> {
	if running(service)? {
		service.stop()?;
		wait_for_status(|| Ok(service.query_status()?.current_state), true)?;
	}
	Ok(())
}

fn access() -> ServiceAccess {
	ServiceAccess::QUERY_CONFIG
		| ServiceAccess::QUERY_STATUS
		| ServiceAccess::START
		| ServiceAccess::STOP
		| ServiceAccess::CHANGE_CONFIG
		| ServiceAccess::DELETE
}

fn install(manager: &ServiceManager, dir: &Path, source: &Path) -> Result<()> {
	let raw = Zeroizing::new(fs::read_to_string(source)?);
	let yaml = Zeroizing::new(noyalib::to_string(&document(&raw)?)?);
	let exe = std::env::current_exe()?;
	let target = image(dir, &exe)?;
	create_dir(dir, "LS", "GRGX")
		.context("Каталог Retriever Service уже существует или недоступен")?;
	let mut service = None;
	let private = dir.join(PRIVATE);
	let attempt = || -> Result<()> {
		create(&target, File::open(exe)?)?;
		let svc = service
			.insert(manager.create_service(&info(&target, ServiceStartType::Disabled), access())?);
		svc.set_config_service_sid_info(ServiceSidType::Unrestricted)?;
		let sid = service_sid()?;
		create_dir(&private, &sid, "GRGX")?;
		create_dir(&dir.join(DATA), &sid, "0x1301bf")?;
		create(&private.join(CONFIG), yaml.as_bytes())?;
		create(
			&private.join(OWNER),
			digest(&private.join(CONFIG))?.as_bytes(),
		)?;
		svc.change_config(&info(&target, ServiceStartType::AutoStart))?;
		start(svc)
	};
	if let Err(error) = attempt() {
		if let Some(svc) = service {
			stop(&svc)?;
			svc.delete()?;
		}
		for file in [private.join(OWNER), private.join(CONFIG), target] {
			let _ = fs::remove_file(file);
		}
		for path in [private, dir.join(DATA), dir.to_owned()] {
			let _ = fs::remove_dir(path);
		}
		return Err(error);
	}
	Ok(())
}

fn managed_path(root: &Path, command: &Path) -> Result<PathBuf> {
	let quoted = command.to_str().context("Неизвестный путь службы")?;
	let id = quoted
		.strip_prefix(&format!("\"{}\\retriever-", root.display()))
		.and_then(|v| v.strip_suffix(".exe\" --service"))
		.context("Другой путь службы Retriever")?;
	ensure!(
		id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()),
		"Неизвестное имя EXE службы"
	);
	Ok(root.join(format!("retriever-{id}.exe")))
}

fn maintain(manager: &ServiceManager, dir: &Path, remove: bool) -> Result<()> {
	let svc = manager.open_service(NAME, access())?;
	let private = dir.join(PRIVATE);
	for d in [dir, &private, &dir.join(DATA)] {
		checked(d, true)?;
	}
	let marker = private.join(OWNER);
	checked(&marker, false)?;
	let guard = File::options().read(true).write(true).open(&marker)?;
	guard.try_lock().context("Служба уже обновляется")?;
	let mut expected = String::new();
	(&guard).take(65).read_to_string(&mut expected)?;
	ensure!(
		expected == digest(&private.join(CONFIG))?,
		"Снимок службы изменён вне установщика"
	);
	let cfg = svc.query_config()?;
	ensure!(
		cfg.service_type == ServiceType::OWN_PROCESS
			&& cfg.display_name == DISPLAY
			&& cfg
				.account_name
				.as_deref()
				.and_then(OsStr::to_str)
				.is_some_and(|s| s.eq_ignore_ascii_case(ACCOUNT))
			&& cfg.dependencies.is_empty(),
		"Обнаружена чужая или изменённая служба Retriever"
	);
	let old = managed_path(dir, &cfg.executable_path)?;
	ensure!(
		old == image(dir, &old)?,
		"Файл службы изменён вне установщика"
	);
	let exe = std::env::current_exe()?;
	ensure!(
		exe != old,
		"Запустите команду из отдельного доверенного EXE"
	);
	if remove {
		stop(&svc)?;
		svc.delete()?;
		drop(guard);
		fs::remove_file(old)?;
		fs::remove_file(private.join(CONFIG))?;
		fs::remove_file(marker)?;
		fs::remove_dir(private)?;
		// Пользовательские файлы и кеши не удаляем.
		if let Err(error) = fs::remove_dir(dir.join(DATA)) {
			if error.kind() == io::ErrorKind::DirectoryNotEmpty {
				return Ok(());
			}
			return Err(error.into());
		}
		fs::remove_dir(dir)?;
		return Ok(());
	}
	let new = image(dir, &exe)?;
	if old == new {
		return Ok(());
	}
	let was_running = running(&svc)?;
	create(&new, File::open(&exe)?)?;
	let switch = || -> Result<()> {
		stop(&svc)?;
		svc.change_config(&info(&new, cfg.start_type))?;
		if was_running {
			start(&svc)?;
		}
		Ok(())
	};
	if let Err(error) = switch() {
		stop(&svc)?;
		svc.change_config(&info(&old, cfg.start_type))?;
		if was_running {
			start(&svc)?;
		}
		fs::remove_file(new)?;
		return Err(error);
	}
	fs::remove_file(old)?;
	Ok(())
}

pub fn dispatch(launch: &crate::Launch) -> Result<bool> {
	if launch.service {
		service_dispatcher::start(NAME, ffi_main)?;
		return Ok(true);
	}
	if launch.install_service.is_none() && !launch.remove_service && !launch.update_service {
		return Ok(false);
	}
	let manager = ServiceManager::local_computer(
		None::<&str>,
		ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
	)
	.context("Для управления службой Windows нужны права администратора")?;
	let dir = root()?;
	if let Some(yaml) = &launch.install_service {
		install(&manager, &dir, yaml)?;
	} else {
		maintain(&manager, &dir, launch.remove_service)?;
	}
	Ok(true)
}

define_windows_service!(ffi_main, service_main);

fn state(
	handle: &ServiceStatusHandle,
	state: ServiceState,
	checkpoint: u32,
	failed: bool,
) -> Result<()> {
	handle.set_service_status(ServiceStatus {
		service_type: ServiceType::OWN_PROCESS,
		current_state: state,
		controls_accepted: if state == ServiceState::Running {
			ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN
		} else {
			ServiceControlAccept::empty()
		},
		exit_code: if failed {
			ServiceExitCode::ServiceSpecific(1)
		} else {
			ServiceExitCode::NO_ERROR
		},
		checkpoint,
		wait_hint: if checkpoint > 0 {
			Duration::from_secs(30)
		} else {
			Duration::ZERO
		},
		process_id: None,
	})?;
	Ok(())
}

async fn pending<T>(
	handle: &ServiceStatusHandle,
	status: ServiceState,
	work: impl Future<Output = Result<T>>,
) -> Result<T> {
	tokio::pin!(work);
	let mut checkpoint = 1;
	loop {
		state(handle, status, checkpoint, false)?;
		tokio::select! {
			result=&mut work=>return result,
			_=tokio::time::sleep(Duration::from_secs(5))=>checkpoint+=1,
		}
	}
}

async fn run_service(
	handle: &ServiceStatusHandle,
	mut stop: tokio::sync::mpsc::Receiver<()>,
) -> Result<()> {
	let engine = pending(handle, ServiceState::StartPending, async {
		retriever_core::init();
		let dir = root()?;
		let private = dir.join(PRIVATE);
		let data = dir.join(DATA);
		for d in [&dir, &private, &data] {
			checked(d, true)?;
		}
		std::env::set_current_dir(data)?;
		let path = private.join(CONFIG);
		checked(&path, false)?;
		let yaml = Zeroizing::new(fs::read_to_string(path)?);
		// Подстановки уже выполнены в контексте установщика. Не читаем переменные службы повторно.
		let doc = noyalib::from_str(&yaml)?;
		validate(&doc)?;
		Engine::start(doc).await
	})
	.await?;
	state(handle, ServiceState::Running, 0, false)?;
	let mut resume = crate::resume::Monitor::default();
	loop {
		tokio::select! {
			_=stop.recv()=>break,
			()=resume.changed()=>engine.recover(),
			_=tokio::time::sleep(Duration::from_secs(1))=>{
				ensure!(!engine.is_finished(),"Служба остановлена");
			}
		}
	}
	pending(handle, ServiceState::StopPending, engine.stop()).await
}

fn service_main(_: Vec<OsString>) {
	let (tx, rx) = tokio::sync::mpsc::channel(1);
	let Ok(handle) = service_control_handler::register(NAME, move |event| match event {
		ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
		ServiceControl::Stop | ServiceControl::Shutdown => {
			let _ = tx.try_send(());
			ServiceControlHandlerResult::NoError
		}
		_ => ServiceControlHandlerResult::NotImplemented,
	}) else {
		return;
	};
	let result = tokio::runtime::Runtime::new()
		.map_err(anyhow::Error::from)
		.and_then(|runtime| runtime.block_on(run_service(&handle, rx)));
	let _ = state(&handle, ServiceState::Stopped, 0, result.is_err());
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn stop_waits_for_stopped_even_if_scm_still_reports_running() -> Result<()> {
		let mut states = [
			ServiceState::Running,
			ServiceState::StopPending,
			ServiceState::Stopped,
		]
		.into_iter();
		assert!(!wait_for_status(
			|| states.next().context("лишний запрос состояния"),
			true
		)?);
		assert!(states.next().is_none());
		assert!(wait_for_status(|| Ok(ServiceState::Running), false)?);
		assert!(wait_for_status(|| bail!("SCM недоступен"), true).is_err());
		Ok(())
	}

	#[test]
	fn only_our_quoted_executable_and_exact_switch_are_accepted() {
		let dir = Path::new(r"C:\Program Files\Retriever Service");
		let id = "a".repeat(64);
		let command = format!("\"{}\\retriever-{id}.exe\" --service", dir.display());
		assert_eq!(
			managed_path(dir, Path::new(&command)).unwrap(),
			dir.join(format!("retriever-{id}.exe"))
		);
		for bad in [
			format!("{command} extra"),
			command.replace("Program Files", "Users"),
			command.replace(&id, "..\\fake"),
		] {
			assert!(managed_path(dir, Path::new(&bad)).is_err());
		}
	}
}
