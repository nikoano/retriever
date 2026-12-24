use crate::IDENTIFIER;
use anyhow::Result;
use block2::{DynBlock, RcBlock};
use objc2::{
	AnyThread, ClassType, DefinedClass, Message, define_class, msg_send,
	rc::{Allocated, Retained, Weak, autoreleasepool},
};
use objc2_foundation::{
	NSArray, NSData, NSDictionary, NSError, NSNumber, NSObject, NSString, ns_string,
};
use objc2_network_extension::*;
use std::{
	net::IpAddr,
	ptr,
	sync::{Mutex, OnceLock},
};

use crate::{DNS4, DNS6, Device, MTU, Tunnel, V4, V6};

type Prepare = fn(&str) -> Result<Box<dyn Tunnel<Device>>>;
static PREPARE: OnceLock<Prepare> = OnceLock::new();

pub fn run(prepare: Prepare) -> ! {
	PREPARE.set(prepare).unwrap();
	autoreleasepool(|_| unsafe {
		let _ = RetrieverPacketProvider::class();
		NEProvider::startSystemExtensionMode();
	});
	dispatch2::dispatch_main()
}

fn settings(remote: IpAddr) -> Retained<NEPacketTunnelNetworkSettings> {
	unsafe {
		let config = NEPacketTunnelNetworkSettings::initWithTunnelRemoteAddress(
			NEPacketTunnelNetworkSettings::alloc(),
			&NSString::from_str(&remote.to_string()),
		);
		let v4 = NEIPv4Settings::initWithAddresses_subnetMasks(
			NEIPv4Settings::alloc(),
			&NSArray::from_retained_slice(&[NSString::from_str(V4)]),
			&NSArray::from_slice(&[ns_string!("255.255.255.255")]),
		);
		v4.setIncludedRoutes(Some(&NSArray::from_retained_slice(&[
			NEIPv4Route::defaultRoute(),
		])));
		let v6 = NEIPv6Settings::initWithAddresses_networkPrefixLengths(
			NEIPv6Settings::alloc(),
			&NSArray::from_retained_slice(&[NSString::from_str(V6)]),
			&NSArray::from_retained_slice(&[NSNumber::numberWithInt(128)]),
		);
		v6.setIncludedRoutes(Some(&NSArray::from_retained_slice(&[
			NEIPv6Route::defaultRoute(),
		])));
		let dns = NEDNSSettings::initWithServers(
			NEDNSSettings::alloc(),
			&NSArray::from_retained_slice(&[NSString::from_str(DNS4), NSString::from_str(DNS6)]),
		);
		dns.setMatchDomains(Some(&NSArray::from_slice(&[ns_string!("")])));
		config.setIPv4Settings(Some(&v4));
		config.setIPv6Settings(Some(&v6));
		config.setDNSSettings(Some(&dns));
		config.setMTU(Some(&NSNumber::numberWithInt(i32::from(MTU))));
		config
	}
}

fn error() -> Retained<NSError> {
	unsafe { NSError::errorWithDomain_code_userInfo(&NSString::from_str(IDENTIFIER), 1, None) }
}

#[derive(Default)]
struct State {
	generation: u64,
	tunnel: Option<Box<dyn Tunnel<Device>>>,
}

define_class!(
	#[unsafe(super(NEPacketTunnelProvider, NETunnelProvider, NEProvider, NSObject))]
	#[name = "RetrieverPacketProvider"]
	#[ivars = Mutex<State>]
	struct RetrieverPacketProvider;

	impl RetrieverPacketProvider {
		#[unsafe(method_id(init))]
		fn init(this: Allocated<Self>) -> Option<Retained<Self>> {
			let this = this.set_ivars(Mutex::default());
			unsafe { msg_send![super(this), init] }
		}

		#[unsafe(method(startTunnelWithOptions:completionHandler:))]
		fn start(&self, options: Option<&NSDictionary<NSString, NSObject>>, done: &DynBlock<dyn Fn(*mut NSError)>) {
			let generation = {
				let mut state = self.ivars().lock().unwrap();
				if state.tunnel.is_some() {
					drop(state);
					return done.call((Retained::as_ptr(&error()).cast_mut(),));
				}
				state.generation += 1;
				state.generation
			};
			let prepared = options.and_then(|opts| opts.objectForKey(ns_string!("connection")))
				.and_then(|obj| obj.downcast::<NSData>().ok())
				.filter(|data| data.len() <= 65536)
				.and_then(|data| String::from_utf8(data.to_vec()).ok())
				.and_then(|link| PREPARE.get()?(&link).ok());
			let Some(tunnel) = prepared else {
				return done.call((Retained::as_ptr(&error()).cast_mut(),));
			};
			if self.ivars().lock().unwrap().generation != generation {
				return done.call((Retained::as_ptr(&error()).cast_mut(),));
			}
			let config = settings(tunnel.remote());
			let pending = Mutex::new(Some(tunnel));
			let provider = self.retain();
			let done = done.copy();
			let handler = RcBlock::new(move |err: *mut NSError| {
				if !err.is_null() {
					return done.call((err,));
				}
				let mut state = provider.ivars().lock().unwrap();
				if generation != state.generation {
					drop(state);
					return done.call((Retained::as_ptr(&error()).cast_mut(),));
				}
				let Some(mut tunnel) = pending.lock().unwrap().take() else { return };
				let device = Device::new(unsafe { provider.packetFlow() });
				let weak = Weak::new(&*provider);
				// Отмена может синхронно освободить провайдер и его Tokio runtime.
				tunnel.start(device, Box::new(move || dispatch2::DispatchQueue::main().exec_async(move || autoreleasepool(|_| {
					if let Some(provider) = weak.load()
						&& provider.ivars().lock().unwrap().generation == generation {
						unsafe { provider.cancelTunnelWithError(Some(&error())) };
					}
				}))));
				state.tunnel = Some(tunnel);
				drop(state);
				done.call((ptr::null_mut(),));
			});
			unsafe { self.setTunnelNetworkSettings_completionHandler(Some(&config), Some(&handler)) };
		}

		#[unsafe(method(stopTunnelWithReason:completionHandler:))]
		fn stop(&self, _: NEProviderStopReason, done: &DynBlock<dyn Fn()>) {
			let tunnel = {
				let mut state = self.ivars().lock().unwrap();
				state.generation += 1;
				state.tunnel.take()
			};
			if let Some(tunnel) = tunnel { tunnel.stop(); }
			done.call(());
		}

		#[unsafe(method(wake))]
		fn on_wake(&self) {
			if let Some(tunnel) = self.ivars().lock().unwrap().tunnel.as_ref() {
				tunnel.recover();
			}
		}

		#[unsafe(method(handleAppMessage:completionHandler:))]
		fn message(&self, data: &NSData, done: Option<&DynBlock<dyn Fn(*mut NSData)>>) {
			if data.to_vec() == b"recover" { unsafe { self.wake(); } }
			if let Some(done) = done { done.call((ptr::null_mut(),)); }
		}
	}
);

// Network Extension вызывает методы провайдера с разных очередей.
// Состояние сессии защищено Mutex, уведомление об ошибке держит слабую ссылку.
unsafe impl Send for RetrieverPacketProvider {}
unsafe impl Sync for RetrieverPacketProvider {}
