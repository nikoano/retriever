use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use serde::Deserialize;
use std::sync::Arc;
use tokio_rustls::rustls::{
	self, CertificateError, DigitallySignedStruct, DistinguishedName, Error, SignatureAlgorithm,
	SignatureScheme,
	client::{
		AlwaysResolvesClientRawPublicKeys,
		danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
	},
	crypto::verify_tls13_signature_with_raw_key,
	pki_types::{
		CertificateDer, PrivatePkcs8KeyDer, ServerName, SubjectPublicKeyInfoDer, UnixTime,
	},
	server::{
		AlwaysResolvesServerRawPublicKeys,
		danger::{ClientCertVerified, ClientCertVerifier},
	},
	sign::CertifiedKey,
};
use zeroize::Zeroizing;

const ALPN: &[u8] = b"retriever-turn/1";

#[derive(Clone, Deserialize)]
#[serde(from = "String")]
pub(super) struct PrivateKey(Zeroizing<String>);

impl From<String> for PrivateKey {
	fn from(key: String) -> Self {
		Self(Zeroizing::new(key))
	}
}

impl std::hash::Hash for PrivateKey {
	fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
		self.0.as_str().hash(state)
	}
}

// Ключи RFC 7250 закреплены с обеих сторон. Сертификат внешнего TURN/TLS
// проверяется независимо, по имени и цепочке его центра сертификации.
#[derive(Debug)]
struct Peer(Vec<u8>);

impl Peer {
	fn check(&self, key: &CertificateDer<'_>, chain: &[CertificateDer<'_>]) -> Result<(), Error> {
		if !chain.is_empty() || key.as_ref() != self.0 {
			return Err(Error::InvalidCertificate(
				CertificateError::ApplicationVerificationFailure,
			));
		}
		Ok(())
	}
}

impl ServerCertVerifier for Peer {
	fn verify_server_cert(
		&self,
		key: &CertificateDer<'_>,
		chain: &[CertificateDer<'_>],
		_: &ServerName<'_>,
		_: &[u8],
		_: UnixTime,
	) -> Result<ServerCertVerified, Error> {
		self.check(key, chain)?;
		Ok(ServerCertVerified::assertion())
	}
	fn requires_raw_public_keys(&self) -> bool {
		true
	}
	fn verify_tls12_signature(
		&self,
		_: &[u8],
		_: &CertificateDer<'_>,
		_: &DigitallySignedStruct,
	) -> Result<HandshakeSignatureValid, Error> {
		Err(Error::General("QUIC requires TLS 1.3".into()))
	}
	fn verify_tls13_signature(
		&self,
		message: &[u8],
		key: &CertificateDer<'_>,
		dss: &DigitallySignedStruct,
	) -> Result<HandshakeSignatureValid, Error> {
		if dss.scheme != SignatureScheme::ED25519 {
			return Err(Error::InvalidCertificate(CertificateError::BadSignature));
		}
		verify_tls13_signature_with_raw_key(
			message,
			&SubjectPublicKeyInfoDer::from(key.as_ref()),
			dss,
			&crate::provider().signature_verification_algorithms,
		)
	}
	fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
		vec![SignatureScheme::ED25519]
	}
}

impl ClientCertVerifier for Peer {
	fn root_hint_subjects(&self) -> &[DistinguishedName] {
		&[]
	}
	fn verify_client_cert(
		&self,
		key: &CertificateDer<'_>,
		chain: &[CertificateDer<'_>],
		_: UnixTime,
	) -> Result<ClientCertVerified, Error> {
		self.check(key, chain)?;
		Ok(ClientCertVerified::assertion())
	}
	fn requires_raw_public_keys(&self) -> bool {
		true
	}
	fn verify_tls12_signature(
		&self,
		msg: &[u8],
		key: &CertificateDer<'_>,
		dss: &DigitallySignedStruct,
	) -> Result<HandshakeSignatureValid, Error> {
		ServerCertVerifier::verify_tls12_signature(self, msg, key, dss)
	}
	fn verify_tls13_signature(
		&self,
		msg: &[u8],
		key: &CertificateDer<'_>,
		dss: &DigitallySignedStruct,
	) -> Result<HandshakeSignatureValid, Error> {
		ServerCertVerifier::verify_tls13_signature(self, msg, key, dss)
	}
	fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
		ServerCertVerifier::supported_verify_schemes(self)
	}
}

impl PrivateKey {
	fn keys(&self, peer: &str) -> Result<(Arc<CertifiedKey>, Arc<Peer>)> {
		ensure!(self.0.len() <= 256, "invalid TURN private key");
		let bytes = URL_SAFE_NO_PAD
			.decode(self.0.as_bytes())
			.context("invalid TURN private key")?;
		let der = PrivatePkcs8KeyDer::from(bytes);
		let key = crate::provider()
			.key_provider
			.load_private_key(der.into())
			.context("invalid TURN private key")?;
		ensure!(
			key.algorithm() == SignatureAlgorithm::ED25519,
			"TURN requires Ed25519 keys"
		);
		let public = key.public_key().context("missing TURN public key")?;
		let public = public.as_ref();
		ensure!(
			peer.len() == URL_SAFE_NO_PAD.encode(public).len(),
			"invalid TURN public key"
		);
		let peer = URL_SAFE_NO_PAD
			.decode(peer)
			.context("invalid TURN public key")?;
		ensure!(
			peer.len() == public.len()
				&& peer[..peer.len() - 32] == public[..public.len() - 32]
				&& peer != public,
			"expected a distinct Ed25519 peer public key"
		);
		let cert = CertificateDer::from(public.to_vec());
		Ok((
			Arc::new(CertifiedKey::new(vec![cert], key)),
			Arc::new(Peer(peer)),
		))
	}

	pub(super) fn client(&self, peer: &str) -> Result<quinn::ClientConfig> {
		let (key, verifier) = self.keys(peer)?;
		let mut tls = rustls::ClientConfig::builder_with_provider(crate::provider())
			.with_protocol_versions(&[&rustls::version::TLS13])?
			.dangerous()
			.with_custom_certificate_verifier(verifier)
			.with_client_cert_resolver(Arc::new(AlwaysResolvesClientRawPublicKeys::new(key)));
		tls.alpn_protocols = vec![ALPN.to_vec()];
		tls.enable_sni = false;
		let mut config = quinn::ClientConfig::new(Arc::new(QuicClientConfig::try_from(tls)?));
		config.transport_config(super::transport(true));
		Ok(config)
	}

	pub(super) fn server(&self, peer: &str) -> Result<quinn::ServerConfig> {
		let (key, verifier) = self.keys(peer)?;
		let mut tls = rustls::ServerConfig::builder_with_provider(crate::provider())
			.with_protocol_versions(&[&rustls::version::TLS13])?
			.with_client_cert_verifier(verifier)
			.with_cert_resolver(Arc::new(AlwaysResolvesServerRawPublicKeys::new(key)));
		tls.alpn_protocols = vec![ALPN.to_vec()];
		let mut config =
			quinn::ServerConfig::with_crypto(Arc::new(QuicServerConfig::try_from(tls)?));
		config
			.transport_config(super::transport(false))
			.migration(false);
		Ok(config)
	}
}
