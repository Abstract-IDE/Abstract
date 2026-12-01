//! Scheduling and timers: neovim-rs's, with every callback run inside a
//! [`batch`] (one repaint however many signals it writes).

use crate::error::Result;
use crate::reactive::batch;

/// Run `f` soon, on the main loop.
pub fn schedule(f: impl FnOnce() + 'static) -> Result<()> {
    Ok(wl_nvim::lua::schedule(move || batch(f))?)
}

/// Run `f` on the main loop after `ms` milliseconds.
pub fn defer(ms: u64, f: impl FnOnce() + 'static) -> Result<()> {
    Ok(wl_nvim::lua::defer(ms, move || batch(f))?)
}

/// A libuv timer whose callback runs on the main loop, in a [`batch`].
/// Stopped and closed when dropped.
pub struct Timer(wl_nvim::lua::Timer);

impl Timer {
    /// Run `f` after `delay_ms`, then every `repeat_ms` (`0`: once).
    pub fn start(delay_ms: u64, repeat_ms: u64, f: impl Fn() + 'static) -> Result<Timer> {
        Ok(Timer(wl_nvim::lua::Timer::start(delay_ms, repeat_ms, move || batch(&f))?))
    }

    /// Run `f` once after `ms` (cancelled by dropping the timer).
    pub fn once(ms: u64, f: impl Fn() + 'static) -> Result<Timer> {
        Self::start(ms, 0, f)
    }

    /// Run `f` every `ms`.
    pub fn interval(ms: u64, f: impl Fn() + 'static) -> Result<Timer> {
        Self::start(ms, ms.max(1), f)
    }

    /// Stop it: it never fires again (even a tick already queued).
    pub fn stop(&self) -> Result<()> {
        Ok(self.0.stop()?)
    }

    /// Stop and release it. Idempotent.
    pub fn close(&self) -> Result<()> {
        Ok(self.0.close()?)
    }
}
