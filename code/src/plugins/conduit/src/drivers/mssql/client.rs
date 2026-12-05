//! Opening a `tiberius` client.

use tiberius::{Config, SqlBrowser};
use tokio::net::TcpStream;
use tokio_util::compat::{Compat, TokioAsyncWriteCompatExt};

use crate::drivers::mssql::{error, options::Options};

/// A client over tokio's TCP.
pub type Client = tiberius::Client<Compat<TcpStream>>;

/// Connect as `options` say: TCP (a named instance's port asked from the SQL
/// Browser), TLS as configured, login; following one redirect (Azure SQL's
/// gateway sends clients on to the database's node).
pub async fn open(options: &Options) -> crate::core::Result<Client> {
    if options.uses_tls() {
        ensure_provider();
    }
    let config = options.config();
    match connect(config.clone()).await {
        Err(tiberius::error::Error::Routing { host, port }) => {
            let mut config = config;
            config.host(host);
            config.port(port);
            connect(config).await.map_err(error::connect)
        },
        other => other.map_err(error::connect),
    }
}

async fn connect(config: Config) -> tiberius::Result<Client> {
    let tcp = TcpStream::connect_named(&config).await?;
    tcp.set_nodelay(true)?;
    tiberius::Client::connect(config, tcp.compat_write()).await
}

/// Install rustls' `ring` provider as the process default, unless one is
/// already installed.
///
/// `tiberius` takes the process default and otherwise falls back to
/// `aws-lc-rs`; it offers no way to pass a provider.
fn ensure_provider() {
    // Deprecated since rustls 0.23.48 for lacking post-quantum key exchange;
    // still the `ring` provider this project standardizes on.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
}
