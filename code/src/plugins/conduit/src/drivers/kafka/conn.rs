//! One connection to one broker: TCP (or TLS), the API versions handshake,
//! SASL, then length-prefixed requests and responses, one at a time.

use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicI32, Ordering},
    },
    time::Duration,
};

use crate::core::{Error, Result};
use bytes::{BufMut, Bytes, BytesMut};
use kafka_protocol::{
    messages::{
        ApiVersionsRequest, ApiVersionsResponse, RequestHeader, ResponseHeader, SaslAuthenticateRequest,
        SaslHandshakeRequest,
    },
    protocol::{Decodable, Encodable, HeaderVersion, StrBytes},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
    sync::Mutex,
    time::timeout,
};

use crate::drivers::kafka::{
    api::{self, Api},
    codes,
    config::{Config, Mechanism, Sasl},
    sasl, tls,
};

/// The largest response accepted (fetches ask for far less).
const MAX_FRAME: usize = 256 << 20;

/// A byte stream to a broker: plain TCP or TLS.
trait Io: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Io for T {}

/// What every connection of a client shares.
pub(crate) struct Settings {
    pub(crate) client_id: StrBytes,
    pub(crate) timeout: Duration,
    tls: Option<Arc<rustls::ClientConfig>>,
    sasl: Option<Sasl>,
}

impl Settings {
    /// From a parsed URL (builds the TLS configuration).
    pub(crate) fn new(cfg: &Config) -> Result<Self> {
        Ok(Self {
            client_id: StrBytes::from_string(cfg.client_id.clone()),
            timeout: cfg.timeout,
            tls: cfg.tls.as_ref().map(tls::client_config).transpose()?,
            sasl: cfg.sasl.clone(),
        })
    }
}

/// An open connection to a broker.
///
/// Requests on it run one at a time. A request whose future is dropped
/// half-way (the run was cancelled) drops the stream with it, so the
/// protocol never desynchronizes: the next request reconnects.
pub(crate) struct Conn {
    addr: String,
    settings: Arc<Settings>,
    io: Mutex<Option<Box<dyn Io>>>,
    /// The broker's version range per API key (from the handshake).
    versions: HashMap<i16, (i16, i16)>,
    next_id: AtomicI32,
}

impl Conn {
    /// Connect to `addr` (`host:port`) and handshake.
    pub(crate) async fn open(addr: &str, settings: Arc<Settings>) -> Result<Self> {
        let (io, versions) = handshake(addr, &settings).await?;
        Ok(Self { addr: addr.to_owned(), settings, io: Mutex::new(Some(io)), versions, next_id: AtomicI32::new(100) })
    }

    /// The version of `R` to send: the highest both sides support.
    pub(crate) fn version<R: Api>(&self) -> Result<i16> {
        let theirs = self.versions.get(&(R::KEY as i16)).copied();
        theirs.and_then(|t| api::negotiate((R::MIN, R::MAX), t)).ok_or_else(|| {
            Error::unsupported(format!(
                "broker {} doesn't support {:?} v{}-{} (it has {})",
                self.addr,
                R::KEY,
                R::MIN,
                R::MAX,
                theirs.map_or_else(|| "none".to_owned(), |(lo, hi)| format!("v{lo}-{hi}"))
            ))
        })
    }

    /// Send `req` and wait for its response.
    pub(crate) async fn send<R: Api>(&self, req: &R) -> Result<R::Response> {
        self.send_waiting(req, Duration::ZERO).await
    }

    /// [`Conn::send`] for a request the broker may hold up to `wait` (a
    /// long-polling fetch).
    pub(crate) async fn send_waiting<R: Api>(&self, req: &R, wait: Duration) -> Result<R::Response> {
        let version = self.version::<R>()?;
        let mut slot = self.io.lock().await;
        let mut io = match slot.take() {
            Some(io) => io,
            None => handshake(&self.addr, &self.settings).await?.0,
        };
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let limit = self.settings.timeout + wait;
        match timeout(limit, call(&mut *io, &self.settings.client_id, id, req, version)).await {
            Ok(Ok(resp)) => {
                *slot = Some(io);
                Ok(resp)
            },
            Ok(Err(e)) => Err(e),
            Err(_) => Err(Error::connection(format!("{}: no response in {limit:?}", self.addr))),
        }
    }
}

/// Connect, TLS, API versions, SASL — within the timeout.
async fn handshake(addr: &str, s: &Settings) -> Result<(Box<dyn Io>, HashMap<i16, (i16, i16)>)> {
    match timeout(s.timeout, handshake_inner(addr, s)).await {
        Ok(r) => r,
        Err(_) => Err(Error::connection(format!("{addr}: connecting timed out after {:?}", s.timeout))),
    }
}

async fn handshake_inner(addr: &str, s: &Settings) -> Result<(Box<dyn Io>, HashMap<i16, (i16, i16)>)> {
    let tcp = TcpStream::connect(addr).await.map_err(|e| Error::connection(format!("{addr}: {e}")))?;
    let _ = tcp.set_nodelay(true);
    let mut io: Box<dyn Io> = match &s.tls {
        Some(cfg) => {
            let host = addr.rsplit_once(':').map_or(addr, |(h, _)| h);
            let tls = tokio_rustls::TlsConnector::from(cfg.clone())
                .connect(tls::server_name(host)?, tcp)
                .await
                .map_err(|e| Error::connection(format!("{addr}: TLS: {e}")))?;
            Box::new(tls)
        },
        None => Box::new(tcp),
    };

    let req = ApiVersionsRequest::default()
        .with_client_software_name(StrBytes::from_static_str("conduit"))
        .with_client_software_version(StrBytes::from_static_str(env!("CARGO_PKG_VERSION")));
    // A broker that doesn't know v3 answers in v0 (KIP-511), with its list.
    let body = exchange(&mut *io, &s.client_id, 1, &req, ApiVersionsRequest::MAX).await?;
    let resp = match decode::<ApiVersionsResponse>(body.clone(), ApiVersionsRequest::MAX) {
        Ok(r) if r.error_code != codes::UNSUPPORTED_VERSION => r,
        _ => decode::<ApiVersionsResponse>(body, 0)?,
    };
    if resp.error_code != 0 && resp.error_code != codes::UNSUPPORTED_VERSION {
        return Err(Error::connection(format!("{addr}: API versions: {}", codes::name(resp.error_code))));
    }
    let versions = resp.api_keys.iter().map(|k| (k.api_key, (k.min_version, k.max_version))).collect();

    if let Some(sasl) = &s.sasl {
        authenticate(&mut *io, addr, s, &versions, sasl).await?;
    }
    Ok((io, versions))
}

/// SaslHandshake, then SaslAuthenticate rounds for the mechanism.
async fn authenticate(
    io: &mut dyn Io,
    addr: &str,
    s: &Settings,
    versions: &HashMap<i16, (i16, i16)>,
    sasl: &Sasl,
) -> Result<()> {
    let version = |key: i16, ours: (i16, i16)| {
        versions
            .get(&key)
            .and_then(|t| api::negotiate(ours, *t))
            .ok_or_else(|| Error::connection(format!("{addr}: the broker doesn't support SASL authentication")))
    };
    let hv = version(SaslHandshakeRequest::KEY as i16, (SaslHandshakeRequest::MIN, SaslHandshakeRequest::MAX))?;
    let av =
        version(SaslAuthenticateRequest::KEY as i16, (SaslAuthenticateRequest::MIN, SaslAuthenticateRequest::MAX))?;
    let name = sasl.mechanism.name();
    let req = SaslHandshakeRequest::default().with_mechanism(StrBytes::from_static_str(name));
    let resp = call(io, &s.client_id, 2, &req, hv).await?;
    if resp.error_code != 0 {
        let offered: Vec<&str> = resp.mechanisms.iter().map(|m| m.as_str()).collect();
        return Err(Error::connection(format!(
            "{addr}: SASL {name} is not enabled on the broker (it offers: {})",
            offered.join(", ")
        )));
    }
    let mut id = 3;
    let mut round = async |bytes: Vec<u8>| -> Result<Bytes> {
        let req = SaslAuthenticateRequest::default().with_auth_bytes(Bytes::from(bytes));
        id += 1;
        let resp = call(&mut *io, &s.client_id, id, &req, av).await?;
        if resp.error_code != 0 {
            let msg = resp.error_message.as_ref().map(|m| m.as_str()).unwrap_or_default();
            return Err(Error::connection(format!(
                "{addr}: SASL {name} authentication failed: {} {msg}",
                codes::name(resp.error_code)
            )));
        }
        Ok(resp.auth_bytes)
    };
    match sasl.mechanism {
        Mechanism::Plain => {
            round(sasl::plain(&sasl.user, &sasl.password)).await?;
        },
        Mechanism::ScramSha256 | Mechanism::ScramSha512 => {
            let mut scram = sasl::Scram::new(sasl.mechanism, &sasl.user, &sasl.password)?;
            let server_first = round(scram.first().into_bytes()).await?;
            let fin = scram.respond(&String::from_utf8_lossy(&server_first))?;
            let server_final = round(fin.into_bytes()).await?;
            scram.verify(&String::from_utf8_lossy(&server_final))?;
        },
    }
    Ok(())
}

/// Send `req` as version `version`, read and decode the response.
async fn call<R: Api>(io: &mut dyn Io, client_id: &StrBytes, id: i32, req: &R, version: i16) -> Result<R::Response> {
    let body = exchange(io, client_id, id, req, version).await?;
    decode::<R::Response>(body, version)
}

/// Send one request frame, read one response frame; the response's body
/// after its header.
async fn exchange<R: Api>(io: &mut dyn Io, client_id: &StrBytes, id: i32, req: &R, version: i16) -> Result<Bytes> {
    let bug = |e: String| Error::other(format!("encoding {:?} v{version}: {e}", R::KEY));
    let mut buf = BytesMut::with_capacity(128);
    buf.put_i32(0);
    RequestHeader::default()
        .with_request_api_key(R::KEY as i16)
        .with_request_api_version(version)
        .with_correlation_id(id)
        .with_client_id(Some(client_id.clone()))
        .encode(&mut buf, R::header_version(version))
        .map_err(|e| bug(e.to_string()))?;
    req.encode(&mut buf, version).map_err(|e| bug(e.to_string()))?;
    let len = i32::try_from(buf.len() - 4).map_err(|_| Error::other("request too large"))?;
    buf[..4].copy_from_slice(&len.to_be_bytes());

    let broken = |e: std::io::Error| Error::connection(format!("connection lost: {e}"));
    io.write_all(&buf).await.map_err(broken)?;
    io.flush().await.map_err(broken)?;
    let len = io.read_i32().await.map_err(broken)?;
    let len = usize::try_from(len)
        .ok()
        .filter(|l| *l >= 4 && *l <= MAX_FRAME)
        .ok_or_else(|| Error::connection(format!("bad response length {len}")))?;
    let mut body = vec![0u8; len];
    io.read_exact(&mut body).await.map_err(broken)?;
    let mut body = Bytes::from(body);
    let header = ResponseHeader::decode(&mut body, R::Response::header_version(version))
        .map_err(|e| Error::connection(format!("bad response header: {e}")))?;
    if header.correlation_id != id {
        return Err(Error::connection(format!(
            "response {} doesn't match request {id} (connection out of step)",
            header.correlation_id
        )));
    }
    Ok(body)
}

fn decode<T: Decodable>(mut body: Bytes, version: i16) -> Result<T> {
    T::decode(&mut body, version).map_err(|e| Error::connection(format!("bad response: {e}")))
}
