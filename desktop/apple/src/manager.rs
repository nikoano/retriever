use crate::IDENTIFIER;
use anyhow::{Context, Result, bail, ensure};
use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::{
	AnyThread, DefinedClass, define_class, msg_send,
	rc::Retained,
	runtime::{AnyObject, ProtocolObject},
};
use objc2_foundation::{
	NSArray, NSData, NSDictionary, NSError, NSObject, NSObjectProtocol, NSString, ns_string,
};
use objc2_network_extension::*;
use objc2_system_extensions::*;
use std::{
	cell::RefCell,
	sync::{
		atomic::{AtomicBool, Ordering},
		mpsc,
	},
	time::{Duration, Instant},
};

static EXITING: AtomicBool = AtomicBool::new(false);

// После выхода из AppKit главная очередь больше не принимает запросы контроллера.
pub fn finish() {
	EXITING.store(true, Ordering::Release);
	if let Ok(m) = manager() {
		unsafe { m.connection().stopVPNTunnel() }
	}
}

type Reply<T> = mpsc::Sender<Result<T>>;

// Менеджер и его делегат остаются на главной очереди AppKit.
// Поток контроллера ждёт только результаты операций без указателей Objective-C.
thread_local! {
	static MANAGER: RefCell<Option<Retained<NETunnelProviderManager>>> = const { RefCell::new(None) };
	static ACTIVATION: RefCell<Option<Retained<Activation>>> = const { RefCell::new(None) };
}

fn request<T: Send + 'static>(work: impl FnOnce(Reply<T>) + Send + 'static) -> Result<T> {
	ensure!(
		objc2::MainThreadMarker::new().is_none(),
		"VPN требует фонового потока"
	);
	let (tx, rx) = mpsc::channel();
	DispatchQueue::main().exec_async(move || {
		if !EXITING.load(Ordering::Acquire) {
			work(tx);
		}
	});
	let deadline = Instant::now() + Duration::from_secs(90);
	while !EXITING.load(Ordering::Acquire) && Instant::now() < deadline {
		match rx.recv_timeout(Duration::from_millis(250)) {
			Ok(result) => return result,
			Err(mpsc::RecvTimeoutError::Disconnected) => break,
			Err(mpsc::RecvTimeoutError::Timeout) => (),
		}
	}
	bail!("Нет ответа от Network Extension")
}

fn manager() -> Result<Retained<NETunnelProviderManager>> {
	MANAGER
		.with_borrow(Clone::clone)
		.context("Нет настроек VPN Retriever")
}

fn check(error: *mut NSError) -> Result<()> {
	if let Some(error) = unsafe { error.as_ref() } {
		bail!("Network Extension: {} ({})", error.domain(), error.code());
	}
	Ok(())
}

define_class!(
	#[unsafe(super = NSObject)]
	#[ivars = Reply<()>]
	struct Activation;

	unsafe impl NSObjectProtocol for Activation {}

	unsafe impl OSSystemExtensionRequestDelegate for Activation {
		#[unsafe(method(request:actionForReplacingExtension:withExtension:))]
		fn replace(&self, _: &OSSystemExtensionRequest, old: &OSSystemExtensionProperties,
			new: &OSSystemExtensionProperties) -> OSSystemExtensionReplacementAction {
			let version = |ext: &OSSystemExtensionProperties| unsafe {
				ext.bundleVersion().to_string().split('.').map(str::parse::<u64>).collect::<Result<Vec<_>, _>>()
			};
			match (version(old), version(new)) {
				(Ok(old), Ok(new)) if new >= old => OSSystemExtensionReplacementAction::Replace,
				_ => OSSystemExtensionReplacementAction::Cancel,
			}
		}

		#[unsafe(method(requestNeedsUserApproval:))]
		fn approval(&self, _: &OSSystemExtensionRequest) {
			let _ = self.ivars().send(Err(anyhow::anyhow!("Разрешите системное расширение Retriever в настройках macOS и повторите подключение")));
		}

		#[unsafe(method(request:didFinishWithResult:))]
		fn finish(&self, _: &OSSystemExtensionRequest, result: OSSystemExtensionRequestResult) {
			let _ = self.ivars().send(if result == OSSystemExtensionRequestResult::Completed {
				Ok(())
			} else {
				Err(anyhow::anyhow!("Перезагрузите Mac для завершения установки расширения"))
			});
		}

		#[unsafe(method(request:didFailWithError:))]
		fn fail(&self, _: &OSSystemExtensionRequest, error: &NSError) {
			let _ = self.ivars().send(Err(anyhow::anyhow!("System Extensions: {} ({})", error.domain(), error.code())));
		}
	}
);

fn activate() -> Result<()> {
	request(|tx| unsafe {
		let delegate: Retained<Activation> =
			msg_send![super(Activation::alloc().set_ivars(tx)), init];
		let req = OSSystemExtensionRequest::activationRequestForExtension_queue(
			&NSString::from_str(IDENTIFIER),
			DispatchQueue::main(),
		);
		req.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
		ACTIVATION.set(Some(delegate));
		OSSystemExtensionManager::sharedManager().submitRequest(&req);
	})
}

pub fn load() -> Result<bool> {
	request(|tx| unsafe {
		let completion = RcBlock::new(move |items: *mut NSArray<NETunnelProviderManager>, err| {
			let result = check(err).map(|_| {
				let found = items.as_ref().and_then(|list| {
					list.to_vec().into_iter().find(|item| {
						item.protocolConfiguration().is_some_and(|p| {
							p.downcast_ref::<NETunnelProviderProtocol>()
								.and_then(|protocol| protocol.providerBundleIdentifier())
								.is_some_and(|id| id.to_string() == IDENTIFIER)
						})
					})
				});
				let active = found
					.as_ref()
					.is_some_and(|m| !disconnected(m.connection().status()));
				MANAGER.set(found);
				active
			});
			let _ = tx.send(result);
		});
		NETunnelProviderManager::loadAllFromPreferencesWithCompletionHandler(&completion);
	})
}

fn disconnected(status: NEVPNStatus) -> bool {
	matches!(status, NEVPNStatus::Disconnected | NEVPNStatus::Invalid)
}

fn status() -> Result<NEVPNStatus> {
	request(|tx| {
		let _ = tx.send(manager().map(|m| unsafe { m.connection().status() }));
	})
}

pub fn connected() -> Result<bool> {
	Ok(!disconnected(status()?))
}

pub fn start(link: String) -> Result<()> {
	activate()?;
	ensure!(!load()?, "VPN Retriever уже запущен");
	request(|tx| unsafe {
		let m = manager().unwrap_or_else(|_| NETunnelProviderManager::new());
		let protocol = NETunnelProviderProtocol::new();
		protocol.setProviderBundleIdentifier(Some(&NSString::from_str(IDENTIFIER)));
		protocol.setServerAddress(Some(ns_string!("Retriever")));
		protocol.setIncludeAllNetworks(true);
		protocol.setExcludeLocalNetworks(false);
		m.setProtocolConfiguration(Some(&protocol));
		m.setLocalizedDescription(Some(ns_string!("Retriever")));
		m.setOnDemandEnabled(false);
		m.setEnabled(true);
		MANAGER.set(Some(m.clone()));
		m.saveToPreferencesWithCompletionHandler(Some(&RcBlock::new(move |err| {
			let _ = tx.send(check(err));
		})));
	})?;
	ensure!(!load()?, "VPN Retriever уже запущен");
	request(move |tx| unsafe {
		let _ = tx.send((|| {
			let session = manager()?
				.connection()
				.downcast::<NETunnelProviderSession>()
				.map_err(|_| anyhow::anyhow!("macOS не создала сеанс VPN"))?;
			// В preferences сохраняется только идентификатор. Секреты живут в параметрах запуска.
			let value = NSData::with_bytes(link.as_bytes());
			let options = NSDictionary::<NSString, AnyObject>::from_slices(
				&[ns_string!("connection")],
				&[&value],
			);
			session
				.startTunnelWithOptions_andReturnError(Some(&options))
				.map_err(|e| anyhow::anyhow!("Не удалось запустить VPN ({})", e.code()))
		})());
	})?;
	// Запрос на запуск асинхронный. Первые чтения могут вернуть прежний статус.
	let started = Instant::now();
	let mut connecting = false;
	while started.elapsed() < Duration::from_secs(45) {
		std::thread::sleep(Duration::from_millis(250));
		match status() {
			Ok(NEVPNStatus::Connected) => return Ok(()),
			Ok(NEVPNStatus::Connecting | NEVPNStatus::Reasserting) => connecting = true,
			Ok(NEVPNStatus::Disconnected)
				if !connecting && started.elapsed() < Duration::from_secs(3) => {}
			_ => break,
		}
	}
	stop()?;
	bail!("macOS не запустила VPN. Проверьте выход и разрешения расширения")
}

pub fn stop() -> Result<()> {
	if EXITING.load(Ordering::Acquire) {
		return Ok(());
	}
	request(|tx| {
		let _ = tx.send(manager().map(|m| unsafe { m.connection().stopVPNTunnel() }));
	})?;
	let deadline = Instant::now() + Duration::from_secs(15);
	while connected()? {
		ensure!(
			Instant::now() < deadline,
			"Проверьте отключение VPN в настройках macOS"
		);
		std::thread::sleep(Duration::from_millis(200));
	}
	Ok(())
}

pub fn recover() -> Result<()> {
	request(|tx| unsafe {
		let _ = tx.send(manager().and_then(|m| {
			let session = m
				.connection()
				.downcast::<NETunnelProviderSession>()
				.map_err(|_| anyhow::anyhow!("Нет активного сеанса VPN"))?;
			ensure!(
				session.sendProviderMessage_returnError_responseHandler(
					&NSData::with_bytes(b"recover"),
					None,
					None
				),
				"Не удалось уведомить расширение о смене сети"
			);
			Ok(())
		}));
	})
}
