//! TLS settings for the session: rustls with the ring provider given
//! explicitly (no process-wide default needed).

use std::sync::Arc;

use crate::core::{Error, Result};
use rustls::{
    ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{CryptoProvider, ring},
    pki_types::{CertificateDer, ServerName, UnixTime, pem::PemObject},
};

use crate::drivers::cassandra::config::Config;

/// The rustls configuration for `config`: the web roots, or the CAs of its
/// `ca` file; no verification with `tls_insecure`.
pub(crate) fn client_config(config: &Config) -> Result<ClientConfig> {
    // Deprecated since rustls 0.23.48 for lacking post-quantum key exchange;
    // still the `ring` provider this project standardizes on.
    #[allow(deprecated)]
    let provider = Arc::new(ring::default_provider());
    let builder = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|e| Error::connection(format!("TLS: {e}")))?;
    if config.tls_insecure {
        return Ok(builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(NoVerification(provider)))
            .with_no_client_auth());
    }
    let mut roots = RootCertStore::empty();
    match &config.ca {
        Some(path) => {
            let certs = CertificateDer::pem_file_iter(path)
                .map_err(|e| Error::url(format!("ca={path}: {e}")))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| Error::url(format!("ca={path}: {e}")))?;
            let (added, _) = roots.add_parsable_certificates(certs);
            if added == 0 {
                return Err(Error::url(format!("ca={path}: no certificates in it")));
            }
        },
        None => roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned()),
    }
    Ok(builder.with_root_certificates(roots).with_no_client_auth())
}

/// Accepts any certificate (signatures are still checked).
#[derive(Debug)]
struct NoVerification(Arc<CryptoProvider>);

impl ServerCertVerifier for NoVerification {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use crate::core::ConnUrl;

    use super::*;

    #[test]
    fn builds_without_a_process_default_provider() {
        for url in ["cassandra://h?tls=true", "cassandra://h?tls_insecure=true"] {
            let config = Config::from_url(&ConnUrl::parse(url).unwrap()).unwrap();
            assert!(client_config(&config).is_ok(), "{url}");
        }
        let config = Config::from_url(&ConnUrl::parse("cassandra://h?ca=/nonexistent.pem").unwrap()).unwrap();
        assert!(client_config(&config).is_err());
    }
}
