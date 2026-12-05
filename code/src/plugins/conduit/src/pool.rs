//! Open connections, one per URL, shared by queries, the sidebar and
//! completion. Thread-safe: used from the runtime's workers.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use crate::core::{Driver, Error, Result};
use tokio::sync::OnceCell;

use crate::drivers;

type Shared = Arc<dyn Driver>;

/// URL → its connection (once connected; a failed connect leaves the cell
/// empty, so the next use tries again).
static POOL: LazyLock<Mutex<HashMap<String, Arc<OnceCell<Shared>>>>> = LazyLock::new(Default::default);

/// The connection to `url`, connecting on first use (concurrent callers
/// share one attempt).
pub async fn get(url: &str) -> Result<Shared> {
    let (parsed, info) = drivers::for_url(url).ok_or_else(|| unknown(url))?;
    let cell = POOL
        .lock()
        .map_err(|_| Error::other("connection pool poisoned"))?
        .entry(url.to_owned())
        .or_default()
        .clone();
    let driver = cell.get_or_try_init(|| async move { (info.connect)(parsed).await.map(Arc::from) }).await?;
    Ok(driver.clone())
}

/// Whether `url` has an open connection.
pub fn is_open(url: &str) -> bool {
    POOL.lock().ok().and_then(|p| p.get(url).map(|c| c.initialized())).unwrap_or(false)
}

/// Forget `url`'s connection (after it broke): the next use reconnects.
pub fn evict(url: &str) {
    if let Ok(mut p) = POOL.lock() {
        p.remove(url);
    }
}

/// Close `url`'s connection.
pub async fn close(url: &str) {
    let cell = POOL.lock().ok().and_then(|mut p| p.remove(url));
    if let Some(driver) = cell.and_then(|c| c.get().cloned()) {
        let _ = driver.close().await;
    }
}

fn unknown(url: &str) -> Error {
    match crate::core::ConnUrl::parse(url) {
        Ok(u) => Error::url(format!("no driver for \"{}:\" URLs (see :Conduit drivers)", u.scheme)),
        Err(e) => e,
    }
}
