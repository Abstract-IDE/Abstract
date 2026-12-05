//! The rustls client configuration for TLS listeners (ring provider, chosen
//! explicitly: several drivers share the process, so none relies on a
//! process-wide default).

use std::sync::Arc;

use crate::core::{Error, Result};
use rustls::{
    ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::WebPkiSupportedAlgorithms,
    pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime, pem::PemObject},
};

use crate::drivers::kafka::config::TlsOptions;

/// The client configuration for `opts`: the public web roots plus
/// `tls_ca`, or no verification at all with `tls_insecure`; a client
/// certificate with `tls_cert` / `tls_key`.
pub(crate) fn client_config(opts: &TlsOptions) -> Result<Arc<ClientConfig>> {
    // ring, as across the project (deprecated in rustls 0.23.48 only for
    // lacking post-quantum key exchange).
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|e| Error::url(format!("TLS: {e}")))?;
    let builder = if opts.insecure {
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAny(provider.signature_verification_algorithms)))
    } else {
        let mut roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        if let Some(path) = &opts.ca_file {
            for cert in read_certs(path, "tls_ca")? {
                roots.add(cert).map_err(|e| Error::url(format!("tls_ca {path}: {e}")))?;
            }
        }
        builder.with_root_certificates(roots)
    };
    let config = match &opts.client_cert {
        Some((cert, key)) => {
            let chain = read_certs(cert, "tls_cert")?;
            let key = PrivateKeyDer::from_pem_file(key).map_err(|e| Error::url(format!("tls_key {key}: {e}")))?;
            builder.with_client_auth_cert(chain, key).map_err(|e| Error::url(format!("tls_cert: {e}")))?
        },
        None => builder.with_no_client_auth(),
    };
    Ok(Arc::new(config))
}

/// The server name to check the certificate against (a DNS name or an IP).
pub(crate) fn server_name(host: &str) -> Result<ServerName<'static>> {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    ServerName::try_from(host.to_owned()).map_err(|e| Error::connection(format!("TLS server name {host:?}: {e}")))
}

fn read_certs(path: &str, param: &str) -> Result<Vec<CertificateDer<'static>>> {
    let certs = CertificateDer::pem_file_iter(path)
        .and_then(Iterator::collect::<Result<Vec<_>, _>>)
        .map_err(|e| Error::url(format!("{param} {path}: {e}")))?;
    if certs.is_empty() {
        return Err(Error::url(format!("{param} {path}: no PEM certificate in it")));
    }
    Ok(certs)
}

/// `tls_insecure`: any certificate, any name (signatures are still checked,
/// so the handshake itself stays sound).
#[derive(Debug)]
struct AcceptAny(WebPkiSupportedAlgorithms);

impl ServerCertVerifier for AcceptAny {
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
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_without_a_process_default_provider() {
        assert!(client_config(&TlsOptions::default()).is_ok());
        assert!(client_config(&TlsOptions { insecure: true, ..TlsOptions::default() }).is_ok());
        let missing = TlsOptions { ca_file: Some("/nonexistent/ca.pem".into()), ..TlsOptions::default() };
        assert!(matches!(client_config(&missing), Err(Error::Url(_))));
    }

    #[test]
    fn server_names() {
        assert!(server_name("broker.example.com").is_ok());
        assert!(server_name("127.0.0.1").is_ok());
        assert!(server_name("[::1]").is_ok());
    }
}
