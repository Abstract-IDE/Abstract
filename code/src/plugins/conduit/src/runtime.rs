//! Where drivers run, and how their results reach the main loop.
//!
//! Drivers run on a tokio runtime of Conduit's own, started on first use (a
//! session that never queries anything pays nothing). Results come back
//! over channels that one [`Timer`] on the main loop polls while anything
//! is pending, like Seek's and the explorer's background work.

use std::cell::RefCell;
use std::future::Future;
use std::mem::ManuallyDrop;
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

use tokio::runtime::Runtime;
use tokio::task::AbortHandle;
use wp_ui::nvim::Timer;

/// How often pending work is polled (ms).
const PUMP_MS: u64 = 16;

/// The runtime (started on first call): two workers, enough for a query, the
/// sidebar and a subscription at once.
pub fn runtime() -> &'static Runtime {
    static RT: OnceLock<Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        install_tls_provider();
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("conduit")
            .enable_all()
            .build()
            .expect("Conduit's tokio runtime")
    })
}

/// Make ring rustls' process-wide provider (unless something installed one
/// already): several drivers' clients (redis, mysql_async, tiberius) take
/// the process default instead of a provider of their own.
fn install_tls_provider() {
    // Deprecated only for lacking post-quantum key exchange; ring is what
    // every driver is built with.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// A check run on the main loop; `true` once it has nothing more to do.
type Poll = Box<dyn FnMut() -> bool>;

thread_local! {
    // `ManuallyDrop`: nothing here may run from a thread-exit destructor,
    // after Neovim has shut Lua down.
    static PENDING: ManuallyDrop<RefCell<Vec<Poll>>> = const { ManuallyDrop::new(RefCell::new(Vec::new())) };
    static PUMP: ManuallyDrop<RefCell<Option<Timer>>> = const { ManuallyDrop::new(RefCell::new(None)) };
}

/// Run `fut` on the runtime, then `done` with its output on the main loop.
/// Aborting the handle drops `fut` and `done` never runs.
pub fn task<T: Send + 'static>(
    fut: impl Future<Output = T> + Send + 'static,
    done: impl FnOnce(T) + 'static,
) -> AbortHandle {
    let (tx, rx) = channel();
    let handle = runtime().spawn(async move {
        let _ = tx.send(fut.await);
    });
    let mut done = Some(done);
    add(Box::new(move || match rx.try_recv() {
        Ok(v) => {
            if let Some(f) = done.take() {
                f(v);
            }
            true
        },
        Err(TryRecvError::Empty) => false,
        Err(TryRecvError::Disconnected) => true,
    }));
    handle.abort_handle()
}

/// Run the future `make` builds on the runtime, handing every event it
/// sends to `on_event` on the main loop (in order), and `on_end` once it has
/// finished or was aborted.
pub fn stream<E: Send + 'static, F>(
    make: impl FnOnce(Sender<E>) -> F,
    mut on_event: impl FnMut(E) + 'static,
    on_end: impl FnOnce() + 'static,
) -> AbortHandle
where
    F: Future<Output = ()> + Send + 'static,
{
    let (tx, rx): (Sender<E>, Receiver<E>) = channel();
    let handle = runtime().spawn(make(tx));
    let mut on_end = Some(on_end);
    add(Box::new(move || {
        loop {
            match rx.try_recv() {
                Ok(e) => on_event(e),
                Err(TryRecvError::Empty) => return false,
                Err(TryRecvError::Disconnected) => {
                    if let Some(f) = on_end.take() {
                        f();
                    }
                    return true;
                },
            }
        }
    }));
    handle.abort_handle()
}

fn add(poll: Poll) {
    PENDING.with(|p| p.borrow_mut().push(poll));
    let running = PUMP.with(|t| t.borrow().is_some());
    if !running && let Ok(timer) = Timer::interval(PUMP_MS, pump) {
        PUMP.with(|t| *t.borrow_mut() = Some(timer));
    }
}

/// Poll everything pending; stop the timer once nothing is.
fn pump() {
    // Taken out while they run: a callback may start more work.
    let mut polls = PENDING.with(|p| std::mem::take(&mut *p.borrow_mut()));
    polls.retain_mut(|poll| !poll());
    let idle = PENDING.with(|p| {
        let mut p = p.borrow_mut();
        polls.append(&mut p);
        *p = polls;
        p.is_empty()
    });
    if idle && let Some(timer) = PUMP.with(|t| t.borrow_mut().take()) {
        let _ = timer.close();
    }
}
