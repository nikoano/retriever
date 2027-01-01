use anyhow::{Result, anyhow};
use aws_lc_rs::{agreement, rand};
use base16ct::lower::encode_string;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use zeroize::Zeroizing;

pub(crate) fn random<const N: usize>() -> Result<Zeroizing<[u8; N]>> {
	let mut bytes = Zeroizing::new([0; N]);
	rand::fill(bytes.as_mut()).map_err(|_| anyhow!("system randomness unavailable"))?;
	Ok(bytes)
}

pub fn telegram_web_secret() -> Result<Zeroizing<String>> {
	Ok(crate::telegram_web::format_secret(&*random::<16>()?))
}

pub fn uuid() -> Result<Zeroizing<String>> {
	let id = uuid::Builder::from_random_bytes(*random::<16>()?).into_uuid();
	Ok(Zeroizing::new(id.hyphenated().to_string()))
}

pub fn turn_keypair() -> Result<Zeroizing<String>> {
	use rcgen::PublicKeyData;
	let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519)?;
	let mut env = Zeroizing::new(String::with_capacity(240));
	env.push_str("TURN_PRIVATE_KEY=");
	URL_SAFE_NO_PAD.encode_string(key.serialized_der(), &mut env);
	env.push_str("\nTURN_PUBLIC_KEY=");
	URL_SAFE_NO_PAD.encode_string(key.subject_public_key_info(), &mut env);
	Ok(env)
}

pub fn reality() -> Result<Zeroizing<String>> {
	let raw = random::<32>()?;
	let key = agreement::PrivateKey::from_private_key(&agreement::X25519, &*raw)
		.map_err(|_| anyhow!("could not generate X25519 key"))?;
	let public = key
		.compute_public_key()
		.map_err(|_| anyhow!("could not generate X25519 public key"))?;
	let mut env = Zeroizing::new(String::with_capacity(180));
	env.push_str("REALITY_PRIVATE_KEY=");
	URL_SAFE_NO_PAD.encode_string(&raw[..], &mut env);
	env.push_str("\nREALITY_PUBLIC_KEY=");
	URL_SAFE_NO_PAD.encode_string(public.as_ref(), &mut env);
	env.push_str("\nREALITY_SHORT_ID=");
	env.push_str(&encode_string(&*random::<8>()?));
	Ok(env)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn credentials_roundtrip() -> Result<()> {
		let id = uuid()?;
		assert!(
			id.len() == 36 && id.as_bytes()[14] == b'4' && b"89ab".contains(&id.as_bytes()[19])
		);
		assert!(id.as_str() != uuid()?.as_str());
		let pair = reality()?;
		let vars = pair
			.lines()
			.map(|line| line.split_once('=').unwrap())
			.collect::<std::collections::HashMap<_, _>>();
		let secret = URL_SAFE_NO_PAD.decode(vars["REALITY_PRIVATE_KEY"])?;
		let sk = agreement::PrivateKey::from_private_key(&agreement::X25519, &secret).unwrap();
		assert_eq!(
			sk.compute_public_key().unwrap().as_ref(),
			URL_SAFE_NO_PAD.decode(vars["REALITY_PUBLIC_KEY"])?
		);
		assert_eq!(vars["REALITY_SHORT_ID"].len(), 16);
		assert!(
			vars["REALITY_SHORT_ID"]
				.bytes()
				.all(|c| c.is_ascii_hexdigit())
		);
		assert!(pair.as_str() != reality()?.as_str());
		Ok(())
	}
}
