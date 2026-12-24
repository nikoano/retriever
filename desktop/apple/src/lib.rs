use std::net::IpAddr;

pub const V4: &str = "10.218.0.1";
pub const V6: &str = "fd52:6574:7200::1";
pub const DNS4: &str = "10.218.0.2";
pub const DNS6: &str = "fd52:6574:7200::2";
pub const MTU: u16 = 1400;

pub trait Tunnel<D>: Send {
	fn remote(&self) -> IpAddr;
	fn start(&mut self, device: D, failed: Box<dyn FnOnce() + Send>);
	fn recover(&self);
	fn stop(self: Box<Self>);
}

#[cfg(target_os = "macos")]
mod manager;
#[cfg(target_os = "macos")]
pub use manager::{connected, finish, load, recover, start, stop};

#[cfg(target_os = "macos")]
const IDENTIFIER: &str = "io.github.nikoano.retriever.tunnel";
#[cfg(target_os = "macos")]
mod provider;
#[cfg(target_os = "macos")]
pub use provider::run;

#[cfg(any(target_os = "macos", target_os = "ios"))]
mod device;
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub use device::Device;
