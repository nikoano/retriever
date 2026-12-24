#![cfg(target_os = "linux")]

use zbus::{
	message::Header,
	zvariant::{LE, Value, serialized::Context, to_bytes},
};

#[test]
fn desktop_accepts_extended_dbus_headers_and_keeps_known_fields() -> anyhow::Result<()> {
	for (flags, code) in [(1u8, 42u8), (9, 2), (9, 42)] {
		let fields = vec![
			(code, Value::from("org.example.Test")),
			(3u8, Value::from("Ready")),
		];
		let data = to_bytes(
			Context::new_dbus(LE, 0),
			&((b'l', 1u8, flags, 1u8, 0u32, 1u32), fields),
		)?;
		let (header, size): (Header<'_>, _) = data.deserialize()?;
		assert_eq!(size, data.len());
		assert_eq!(header.primary().flags().bits(), 1);
		assert_eq!(header.member().unwrap().as_str(), "Ready");
		assert_eq!(header.interface().is_some(), code == 2);
	}
	Ok(())
}

#[test]
fn desktop_rejects_reserved_dbus_field_code() -> anyhow::Result<()> {
	let fields = vec![(0u8, Value::from("invalid"))];
	let data = to_bytes(
		Context::new_dbus(LE, 0),
		&((b'l', 1u8, 0u8, 1u8, 0u32, 1u32), fields),
	)?;
	assert!(data.deserialize::<Header<'_>>().is_err());
	Ok(())
}
