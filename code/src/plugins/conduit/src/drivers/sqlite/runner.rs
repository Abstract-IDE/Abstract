//! Running blocking work on the connection from async code, one call at a
//! time, interrupting it when the caller goes away.

use std::sync::{
    Arc, Mutex, MutexGuard, PoisonError,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

use crate::core::{Error, Result};
use rusqlite::{Connection, InterruptHandle};

/// The connection, shared by every call.
pub struct Runner {
    shared: Arc<Shared>,
}

struct Shared {
    conn: Mutex<Connection>,
    /// Interrupts whatever runs on `conn`, from any thread.
    interrupt: InterruptHandle,
    /// The call holding `conn` right now: a dropped call interrupts only its
    /// own statement, never the next caller's.
    running: Mutex<Option<u64>>,
    next_id: AtomicU64,
}

/// Set once the caller is gone: work not started yet is skipped, and long
/// loops (row fetching) check it between steps.
pub type Cancelled = AtomicBool;

impl Runner {
    pub fn new(conn: Connection) -> Self {
        let interrupt = conn.get_interrupt_handle();
        Self {
            shared: Arc::new(Shared {
                conn: Mutex::new(conn),
                interrupt,
                running: Mutex::new(None),
                next_id: AtomicU64::new(0),
            }),
        }
    }

    /// Run `f` on the connection in a blocking thread, after any call before
    /// it. If the returned future is dropped first, `f` is skipped (not
    /// started yet) or interrupted (running).
    pub async fn run<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Connection, &Cancelled) -> Result<T> + Send + 'static,
    {
        let id = self.shared.next_id.fetch_add(1, Ordering::Relaxed);
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut guard = InterruptOnDrop { shared: self.shared.clone(), id, cancelled: cancelled.clone(), done: false };
        let shared = self.shared.clone();
        let task = tokio::task::spawn_blocking(move || {
            if cancelled.load(Ordering::SeqCst) {
                return Err(Error::other("cancelled"));
            }
            let conn = lock(&shared.conn);
            let _running = Running::start(&shared, id);
            if cancelled.load(Ordering::SeqCst) {
                return Err(Error::other("cancelled"));
            }
            f(&conn, &cancelled)
        });
        let out = task.await.map_err(|e| Error::other(format!("SQLite call failed: {e}")))?;
        guard.done = true;
        out
    }
}

/// Marks the connection as held by call `id` until dropped (even when the
/// work panics).
struct Running<'a>(&'a Shared);

impl<'a> Running<'a> {
    fn start(shared: &'a Shared, id: u64) -> Self {
        *lock(&shared.running) = Some(id);
        Self(shared)
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        *lock(&self.0.running) = None;
    }
}

/// Interrupts call `id`'s statement when its future is dropped before it
/// finished.
struct InterruptOnDrop {
    shared: Arc<Shared>,
    id: u64,
    cancelled: Arc<AtomicBool>,
    done: bool,
}

impl Drop for InterruptOnDrop {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        self.cancelled.store(true, Ordering::SeqCst);
        // Holding `running` keeps the call from finishing (and the next one
        // from starting) between the check and the interrupt.
        let running = lock(&self.shared.running);
        if *running == Some(self.id) {
            self.shared.interrupt.interrupt();
        }
    }
}

/// A mutex's guard, even if a panic poisoned it: the data (a connection, an
/// id) stays usable.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}
