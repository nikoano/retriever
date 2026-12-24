use anyhow::{Result, anyhow};
use qrcode::{Color, EcLevel, QrCode};

pub fn png(link: &str) -> Result<Vec<u8>> {
	let code = QrCode::with_error_correction_level(link, EcLevel::M)
		.or_else(|_| QrCode::with_error_correction_level(link, EcLevel::L))
		.map_err(|_| anyhow!("Ссылка не помещается в QR-код"))?;
	let modules = code.width() + 8;
	let scale = (800 / modules).min(12);
	let side = modules * scale;
	let mut pixels = vec![255; side * side];
	for y in 0..code.width() {
		for x in 0..code.width() {
			if code[(x, y)] == Color::Dark {
				let start = ((y + 4) * side + x + 4) * scale;
				for row in 0..scale {
					let i = start + row * side;
					pixels[i..i + scale].fill(0);
				}
			}
		}
	}
	let mut buf = Vec::new();
	let mut encoder = png::Encoder::new(&mut buf, side as u32, side as u32);
	encoder.set_color(png::ColorType::Grayscale);
	encoder.write_header()?.write_image_data(&pixels)?;
	Ok(buf)
}

#[cfg(test)]
mod tests {
	#[test]
	fn qr_is_png_or_refuses_oversized_input() {
		let image = super::png("socks5://example.org:1080").unwrap();
		assert!(image.starts_with(b"\x89PNG\r\n\x1a\n"));
		assert!(super::png(&"a".repeat(4096)).is_err());
	}
}
