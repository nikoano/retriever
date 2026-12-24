// REALITY привязывает идентификатор сеанса к сериализованному ClientHello.
// Только второй экземпляр передаётся по сети. Гибридный обмен выполняет rustls.
use super::{ClientHello, RealityClientConfig, agreement, hmac, rustls};
use anyhow::{Context, Result, ensure};
use ring::{aead, hkdf};
use rustls::{
	CertificateError, ClientConfig, ClientConnection, DigitallySignedStruct, Error, NamedGroup,
	SignatureScheme,
	client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
	crypto::{
		ActiveKeyExchange, GetRandomFailed, SecureRandom, SharedSecret, SupportedKxGroup,
		aws_lc_rs::kx_group, verify_tls13_signature,
	},
	pki_types::{CertificateDer, ServerName, UnixTime},
};
use std::{
	cell::RefCell,
	sync::Arc,
	time::{SystemTime, UNIX_EPOCH},
};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

fn exchange(private: &agreement::PrivateKey, peer: &[u8]) -> Result<Zeroizing<[u8; 32]>, Error> {
	let fail = || Error::General("invalid REALITY peer key".into());
	agreement::agree(
		private,
		agreement::UnparsedPublicKey::new(&agreement::X25519, peer),
		fail(),
		|data| {
			if data.len() != 32 || bool::from(data.ct_eq(&[0; 32])) {
				return Err(fail());
			}
			let mut secret = Zeroizing::new([0; 32]);
			secret.copy_from_slice(data);
			Ok(secret)
		},
	)
}

struct Offer {
	group: Option<Box<dyn ActiveKeyExchange>>,
	key: Vec<u8>,
	classical: Arc<agreement::PrivateKey>,
	public: [u8; 32],
}
impl ActiveKeyExchange for Offer {
	fn group(&self) -> NamedGroup {
		NamedGroup::X25519MLKEM768
	}
	fn pub_key(&self) -> &[u8] {
		&self.key
	}
	fn complete(self: Box<Self>, public: &[u8]) -> Result<SharedSecret, Error> {
		self.group
			.ok_or_else(|| Error::General("unexpected preview exchange".into()))?
			.complete(public)
	}
	fn hybrid_component(&self) -> Option<(NamedGroup, &[u8])> {
		Some((NamedGroup::X25519, &self.public))
	}
	fn complete_hybrid_component(self: Box<Self>, peer: &[u8]) -> Result<SharedSecret, Error> {
		Ok(SharedSecret::from(&exchange(&self.classical, peer)?[..]))
	}
}

// rustls принимает статические ссылки на генератор и группу. Контекст ограничен
// синхронным вызовом ClientConnection::new и никогда не пересекает await.
struct Init {
	offer: Option<Offer>,
	id: Option<[u8; 32]>,
	random: Option<[u8; 32]>,
	order: Option<[u8; 2]>,
}
thread_local! {static INIT:RefCell<Option<Init>>= const {RefCell::new(None)};}
struct Guard;
impl Drop for Guard {
	fn drop(&mut self) {
		INIT.with(|v| v.take());
	}
}
#[derive(Debug)]
struct Hello;
impl SupportedKxGroup for Hello {
	fn name(&self) -> NamedGroup {
		NamedGroup::X25519MLKEM768
	}
	fn start(&self) -> Result<Box<dyn ActiveKeyExchange>, Error> {
		let offer = INIT.with(|v| v.borrow_mut().as_mut()?.offer.take());
		Ok(Box::new(offer.ok_or_else(|| {
			Error::General("missing REALITY key share".into())
		})?))
	}
}
impl SecureRandom for Hello {
	fn fill(&self, out: &mut [u8]) -> Result<(), GetRandomFailed> {
		let filled = INIT.with(|v| {
			let mut state = v.borrow_mut();
			let state = state.as_mut()?;
			match out.len() {
				32 => out.copy_from_slice(&state.id.take().or_else(|| state.random.take())?),
				2 => out.copy_from_slice(&state.order.take()?),
				_ => return None,
			}
			Some(())
		});
		if filled.is_none() {
			aws_lc_rs::rand::fill(out).map_err(|_| GetRandomFailed)?;
		}
		Ok(())
	}
}

struct Verify(hmac::Key);
impl std::fmt::Debug for Verify {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str("REALITY")
	}
}
impl ServerCertVerifier for Verify {
	fn verify_server_cert(
		&self,
		cert: &CertificateDer<'_>,
		chain: &[CertificateDer<'_>],
		_: &ServerName<'_>,
		_: &[u8],
		_: UnixTime,
	) -> Result<ServerCertVerified, Error> {
		let malformed = Error::InvalidCertificate(CertificateError::BadEncoding);
		let (extra, x509) =
			x509_parser::parse_x509_certificate(cert.as_ref()).map_err(|_| malformed.clone())?;
		let key = x509.public_key();
		let ed = &x509_parser::oid_registry::OID_SIG_ED25519;
		if !chain.is_empty()
			|| !extra.is_empty()
			|| &key.algorithm.algorithm != ed
			|| &x509.signature_algorithm.algorithm != ed
			|| &x509.signature.algorithm != ed
			|| key.subject_public_key.unused_bits != 0
			|| key.subject_public_key.data.len() != 32
			|| x509.signature_value.unused_bits != 0
			|| x509.signature_value.data.len() != 64
		{
			return Err(malformed);
		}
		hmac::verify(
			&self.0,
			&key.subject_public_key.data,
			&x509.signature_value.data,
		)
		.map_err(|_| Error::InvalidCertificate(CertificateError::BadSignature))?;
		Ok(ServerCertVerified::assertion())
	}
	fn verify_tls12_signature(
		&self,
		_: &[u8],
		_: &CertificateDer<'_>,
		_: &DigitallySignedStruct,
	) -> Result<HandshakeSignatureValid, Error> {
		Err(Error::General("REALITY requires TLS 1.3".into()))
	}
	fn verify_tls13_signature(
		&self,
		message: &[u8],
		cert: &CertificateDer<'_>,
		dss: &DigitallySignedStruct,
	) -> Result<HandshakeSignatureValid, Error> {
		if dss.scheme != SignatureScheme::ED25519 {
			return Err(Error::InvalidCertificate(CertificateError::BadSignature));
		}
		verify_tls13_signature(
			message,
			cert,
			dss,
			&crate::provider().signature_verification_algorithms,
		)
	}
	fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
		crate::provider()
			.signature_verification_algorithms
			.supported_schemes()
	}
}

fn unavailable() -> anyhow::Error {
	anyhow::anyhow!("REALITY session setup failed")
}

pub(super) fn connect(config: &RealityClientConfig) -> Result<ClientConnection> {
	let hybrid = kx_group::X25519MLKEM768.start()?;
	let key = hybrid.pub_key().to_vec();
	let classical =
		Arc::new(agreement::PrivateKey::generate(&agreement::X25519).map_err(|_| unavailable())?);
	let public = classical
		.compute_public_key()
		.map_err(|_| unavailable())?
		.as_ref()
		.try_into()?;
	let mut random = [0; 32];
	let mut order = [0; 2];
	aws_lc_rs::rand::fill(&mut random).map_err(|_| unavailable())?;
	aws_lc_rs::rand::fill(&mut order).map_err(|_| unavailable())?;
	let shared = exchange(&classical, &config.server_public_key)?;
	let mut secret = Zeroizing::new([0u8; 32]);
	hkdf::Salt::new(hkdf::HKDF_SHA256, &random[..20])
		.extract(&*shared)
		.expand(&[b"REALITY"], &aead::AES_256_GCM)
		.map_err(|_| unavailable())?
		.fill(&mut *secret)
		.map_err(|_| unavailable())?;
	let mut provider = rustls::crypto::aws_lc_rs::default_provider();
	provider.secure_random = &Hello;
	provider.kx_groups = vec![&Hello, kx_group::X25519];
	let mut tls = ClientConfig::builder_with_provider(Arc::new(provider))
		.with_protocol_versions(&[&rustls::version::TLS13])?
		.dangerous()
		.with_custom_certificate_verifier(Arc::new(Verify(hmac::Key::new(
			hmac::HMAC_SHA512,
			&*secret,
		))))
		.with_no_client_auth();
	tls.resumption = rustls::client::Resumption::disabled();
	tls.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
	let tls = Arc::new(tls);
	let name = ServerName::try_from(config.server_name.clone())?;
	let build = |id, group| -> Result<ClientConnection> {
		let init = Init {
			offer: Some(Offer {
				key: key.clone(),
				classical: classical.clone(),
				public,
				group,
			}),
			id: Some(id),
			random: Some(random),
			order: Some(order),
		};
		ensure!(
			INIT.with(|v| v.borrow().is_none()),
			"nested REALITY handshake"
		);
		let _guard = Guard;
		INIT.with(|v| v.replace(Some(init)));
		let conn = ClientConnection::new(tls.clone(), name.clone())?;
		ensure!(
			INIT.with(|v| v.borrow().as_ref().is_some_and(|s| s.offer.is_none()
				&& s.id.is_none()
				&& s.random.is_none()
				&& s.order.is_none())),
			"unsupported rustls ClientHello"
		);
		Ok(conn)
	};
	let mut draft = build([0; 32], None)?;
	let mut wire = Vec::new();
	while draft.wants_write() {
		ensure!(draft.write_tls(&mut wire)? > 0, "empty ClientHello");
	}
	let hello = ClientHello::parse(&wire)?;
	ensure!(
		hello.session_id == [0; 32]
			&& hello.random == random
			&& hello.raw_record.len() == wire.len(),
		"unexpected REALITY header"
	);
	let now = u32::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())?;
	let mut id = [0; 32];
	id[..3].copy_from_slice(&config.client_version);
	id[4..8].copy_from_slice(&now.to_be_bytes());
	id[8..16].copy_from_slice(&config.short_id);
	let cipher = aead::LessSafeKey::new(
		aead::UnboundKey::new(&aead::AES_256_GCM, &*secret).map_err(|_| unavailable())?,
	);
	let nonce = aead::Nonce::try_assume_unique_for_key(&random[20..]).map_err(|_| unavailable())?;
	let tag = cipher
		.seal_in_place_separate_tag(
			nonce,
			aead::Aad::from(hello.raw_client_hello),
			&mut id[..16],
		)
		.map_err(|_| unavailable())?;
	id[16..].copy_from_slice(tag.as_ref());
	build(id, Some(hybrid)).context("building REALITY client")
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn ordinary_web_certificate_is_not_a_reality_identity() -> Result<()> {
		let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519)?;
		let cert = rcgen::CertificateParams::new(vec!["service.test".into()])?.self_signed(&key)?;
		let verifier = Verify(hmac::Key::new(hmac::HMAC_SHA512, &[19; 32]));
		let result = verifier.verify_server_cert(
			cert.der(),
			&[],
			&ServerName::try_from("service.test")?,
			&[],
			UnixTime::now(),
		);
		assert!(matches!(
			result,
			Err(Error::InvalidCertificate(CertificateError::BadSignature))
		));
		Ok(())
	}
}
