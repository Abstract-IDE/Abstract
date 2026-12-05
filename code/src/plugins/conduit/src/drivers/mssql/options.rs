//! A connection URL turned into a `tiberius` configuration.
//!
//! `sqlserver://user:pass@host:1433/db?encrypt=true&trustServerCertificate=true`;
//! a named instance as `host\INSTANCE` or `?instance=INSTANCE` (its port is
//! asked from the SQL Browser service).

use tiberius::{AuthMethod, Config, EncryptionLevel};

use crate::core::{ConnUrl, Error, Result};

/// The default port.
pub const PORT: u16 = 1433;

/// Everything the URL says about connecting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    pub host: String,
    pub port: Option<u16>,
    pub instance: Option<String>,
    pub database: Option<String>,
    pub user: String,
    pub password: String,
    pub encryption: Encryption,
    /// Accept any server certificate (`trustServerCertificate`).
    pub trust_cert: bool,
    /// Trust this CA certificate file (`trustServerCertificateCA`).
    pub ca: Option<String>,
    /// The name the certificate must carry, when not the host's.
    pub cert_host: Option<String>,
    pub application: String,
}

/// How much of the connection is encrypted (`encrypt=`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encryption {
    /// Nothing (`encrypt=disable`); the server may refuse.
    None,
    /// Only the login (`encrypt=false`).
    Login,
    /// Everything when the server supports it (the default).
    Preferred,
    /// Everything, or fail (`encrypt=true`).
    Required,
    /// TDS 8.0: TLS before anything else (`encrypt=strict`).
    Strict,
}

impl Options {
    /// Read `url`.
    pub fn parse(url: &ConnUrl) -> Result<Self> {
        let host = url.host();
        let raw_host = host.map_or("localhost", |h| h.name.as_str());
        let (host_name, instance) = match raw_host.split_once('\\') {
            Some((h, i)) => (h, Some(i.to_owned())),
            None => (raw_host, None),
        };
        let instance = url.param("instance").or(url.param("instanceName")).map(str::to_owned).or(instance);
        let database = url
            .database()
            .or_else(|| url.param("database"))
            .or_else(|| url.param("databaseName"))
            .map(str::to_owned);
        let user = url
            .user
            .clone()
            .or_else(|| url.param("user").map(str::to_owned))
            .ok_or_else(|| Error::url("SQL Server needs a user (SQL Server authentication: user:password@host)"))?;
        let password = url.password.clone().or_else(|| url.param("password").map(str::to_owned)).unwrap_or_default();
        let encryption = match url.param("encrypt") {
            None => Encryption::Preferred,
            Some(v) => match v.to_ascii_lowercase().as_str() {
                "disable" | "disabled" | "danger_plaintext" | "not_supported" => Encryption::None,
                "false" | "no" | "0" | "off" | "optional" => Encryption::Login,
                "prefer" | "preferred" | "on" => Encryption::Preferred,
                "true" | "yes" | "1" | "mandatory" | "required" | "require" => Encryption::Required,
                "strict" => Encryption::Strict,
                _ => return Err(Error::url(format!("encrypt={v}: expected true, false, strict or disable"))),
            },
        };
        let mut trust_cert = false;
        for key in ["trustServerCertificate", "trust_server_certificate", "trustCert"] {
            if let Some(b) = url.param_bool(key)? {
                trust_cert = b;
            }
        }
        let ca = ["trustServerCertificateCA", "trust_server_certificate_ca"]
            .iter()
            .find_map(|k| url.param(k))
            .map(str::to_owned);
        let cert_host = ["hostNameInCertificate", "host_name_in_certificate"]
            .iter()
            .find_map(|k| url.param(k))
            .map(str::to_owned);
        Ok(Self {
            host: host_name.to_owned(),
            port: host.and_then(|h| h.port),
            instance,
            database,
            user,
            password,
            encryption,
            trust_cert,
            ca,
            cert_host,
            application: url.param("applicationName").or(url.param("app")).unwrap_or("Conduit").to_owned(),
        })
    }

    /// The `tiberius` configuration.
    pub fn config(&self) -> Config {
        let mut config = Config::new();
        config.host(&self.host);
        config.port(self.port.unwrap_or(PORT));
        if let Some(instance) = &self.instance {
            config.instance_name(instance);
        }
        if let Some(db) = &self.database {
            config.database(db);
        }
        config.authentication(AuthMethod::sql_server(&self.user, &self.password));
        config.encryption(match self.encryption {
            Encryption::None => EncryptionLevel::NotSupported,
            Encryption::Login => EncryptionLevel::Off,
            Encryption::Preferred => EncryptionLevel::On,
            Encryption::Required => EncryptionLevel::Required,
            Encryption::Strict => EncryptionLevel::Strict,
        });
        if self.trust_cert {
            config.trust_cert();
        } else if let Some(ca) = &self.ca {
            config.trust_cert_ca(ca);
        }
        if let Some(name) = &self.cert_host {
            config.hostname_in_certificate(name);
        }
        config.application_name(&self.application);
        config
    }

    /// Whether connecting may use TLS.
    pub fn uses_tls(&self) -> bool {
        self.encryption != Encryption::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(url: &str) -> Result<Options> {
        Options::parse(&ConnUrl::parse(url).unwrap())
    }

    #[test]
    fn full_url() {
        let o = parse("sqlserver://sa:p%40ss@db.local:1500/app?encrypt=true&trustServerCertificate=true").unwrap();
        assert_eq!(o.host, "db.local");
        assert_eq!(o.port, Some(1500));
        assert_eq!(o.database.as_deref(), Some("app"));
        assert_eq!((o.user.as_str(), o.password.as_str()), ("sa", "p@ss"));
        assert_eq!(o.encryption, Encryption::Required);
        assert!(o.trust_cert);
        assert_eq!(o.config().get_addr(), "db.local:1500");
    }

    #[test]
    fn defaults_and_params() {
        let o = parse("mssql://sa:x@localhost?databaseName=master&trust_server_certificate=yes").unwrap();
        assert_eq!(o.port, None);
        assert_eq!(o.config().get_addr(), "localhost:1433");
        assert_eq!(o.database.as_deref(), Some("master"));
        assert_eq!(o.encryption, Encryption::Preferred);
        assert!(o.trust_cert);
        assert_eq!(o.application, "Conduit");
    }

    #[test]
    fn instances() {
        let o = parse(r"sqlserver://sa:x@host\SQLEXPRESS/db").unwrap();
        assert_eq!((o.host.as_str(), o.instance.as_deref()), ("host", Some("SQLEXPRESS")));
        let o = parse("sqlserver://sa:x@host?instance=DEV").unwrap();
        assert_eq!(o.instance.as_deref(), Some("DEV"));
    }

    #[test]
    fn encryption_levels() {
        let level = |v: &str| parse(&format!("sqlserver://sa:x@h?encrypt={v}")).unwrap().encryption;
        assert_eq!(level("false"), Encryption::Login);
        assert_eq!(level("strict"), Encryption::Strict);
        assert_eq!(level("disable"), Encryption::None);
        assert!(parse("sqlserver://sa:x@h?encrypt=perhaps").is_err());
        assert!(!parse("sqlserver://sa:x@h?encrypt=disable").unwrap().uses_tls());
    }

    #[test]
    fn needs_a_user() {
        assert!(parse("sqlserver://localhost").is_err());
    }
}
