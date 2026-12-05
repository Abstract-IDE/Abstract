//! Where a running statement sends what it produces.

use std::sync::{Arc, Mutex};

use crate::core::Output;

type Send_ = dyn Fn(Output) -> bool + Send + Sync;

/// Receives a statement's [`Output`]s as the driver produces them. Cheap to
/// clone (a driver can hand it to a task that reads a subscription).
#[derive(Clone)]
pub struct Sink {
    send: Arc<Send_>,
}

impl Sink {
    /// A sink calling `send` with each output; `send` returns `false` once
    /// nobody is listening any more (the run was cancelled).
    pub fn new(send: impl Fn(Output) -> bool + Send + Sync + 'static) -> Self {
        Self { send: Arc::new(send) }
    }

    /// Send `output`. `false` means the run was cancelled: a driver reading a
    /// live subscription stops when it sees it.
    pub fn emit(&self, output: impl Into<Output>) -> bool {
        (self.send)(output.into())
    }

    /// A sink keeping every output, and what it kept (for tests).
    pub fn collect() -> (Self, Arc<Mutex<Vec<Output>>>) {
        let kept = Arc::new(Mutex::new(Vec::new()));
        let into = kept.clone();
        let sink = Self::new(move |o| into.lock().map(|mut v| v.push(o)).is_ok());
        (sink, kept)
    }
}

impl std::fmt::Debug for Sink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Sink")
    }
}
