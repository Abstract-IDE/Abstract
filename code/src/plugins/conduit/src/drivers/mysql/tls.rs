//! The rustls crypto provider.

/// Install rustls' `ring` provider as the process default, unless one is
/// already installed.
///
/// `mysql_async` builds its TLS config with `ClientConfig::builder()`, which
/// takes the process default (and panics when several providers are compiled
/// in and none was chosen); it offers no way to pass a provider.
pub fn ensure_provider() {
    // Deprecated since rustls 0.23.48 for lacking post-quantum key exchange;
    // still the `ring` provider this project standardizes on.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
}
