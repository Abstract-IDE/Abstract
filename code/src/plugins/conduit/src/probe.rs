//! Testing a connection: connect afresh (not through the shared pool, so it
//! measures a real connect), make one round trip (list the tree's roots),
//! close. What the manager's `t` and the form's Test button run.

use std::time::{Duration, Instant};

use crate::core::Error;
use crate::{drivers, runtime};

/// Give up on a test after this long.
const TIMEOUT: Duration = Duration::from_secs(15);

/// What a test found.
#[derive(Clone, Debug)]
pub enum Outcome {
    /// Connected and answered, in this long; how many roots the tree has.
    Ok {
        elapsed: Duration,
        roots: usize,
    },
    Failed(String),
}

/// Test `url` (`$VAR`s already expanded), then `done` with the outcome on
/// the main loop.
pub fn test(url: String, done: impl FnOnce(Outcome) + 'static) {
    runtime::task(
        async move {
            let Some((parsed, info)) = drivers::for_url(&url) else {
                return Outcome::Failed(format!("no driver for {url:?}"));
            };
            let started = Instant::now();
            let attempt = async {
                let driver = (info.connect)(parsed).await?;
                let roots = driver.children(&[]).await?;
                let _ = driver.close().await;
                Ok::<_, Error>(roots.len())
            };
            match tokio::time::timeout(TIMEOUT, attempt).await {
                Ok(Ok(roots)) => Outcome::Ok { elapsed: started.elapsed(), roots },
                Ok(Err(e)) => Outcome::Failed(e.to_string()),
                Err(_) => Outcome::Failed(format!("no answer in {}s", TIMEOUT.as_secs())),
            }
        },
        done,
    );
}
