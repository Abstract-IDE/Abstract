//! A new scope's guide drawn a few lines at a time: out from the cursor (or
//! up, or down), at a steady pace, in at most the configured time.

use std::cell::Cell;
use std::time::Instant;

use wl_nvim::Window;
use wl_nvim::lua::Timer;

use super::config::AnimateStyle;
use super::scope::Scope;
use super::state::with_state;

/// How often a frame is drawn at most (ms).
const FRAME_MS: u64 = 16;

/// Grow `scope`'s guide in `win`, replacing any growth going on there.
pub fn start(win: Window, scope: Scope) {
    let Some(cfg) = with_state(|s| s.config.animate) else { return };
    let distance = scope.to - scope.from;
    step(win, scope, 0, cfg.style);
    if distance == 0 {
        finish(win, scope);
        return;
    }
    let duration = (cfg.step_ms.saturating_mul(distance as u64)).min(cfg.total_ms).max(1);
    let started = Instant::now();
    let drawn = Cell::new(0);
    let timer = Timer::interval(FRAME_MS.min(cfg.step_ms.max(1)), move || {
        // Another scope since: that one is drawn now.
        if !with_state(|s| s.scopes.get(&win).is_some_and(|a| a.scope == scope)).unwrap_or(false) {
            stop(win);
            return;
        }
        // Linear: the same number of lines each moment.
        let elapsed = started.elapsed().as_millis() as u64;
        let lines = ((distance as u64 * elapsed + duration / 2) / duration).min(distance as u64) as usize;
        if lines != drawn.replace(lines) {
            step(win, scope, lines, cfg.style);
        }
        if lines >= distance {
            finish(win, scope);
        }
    });
    let old = with_state(|s| match timer {
        Ok(t) => s.animations.insert(win, t),
        Err(_) => s.animations.remove(&win),
    });
    drop(old);
}

/// Stop the growth in `win` (its timer is dropped outside the state).
pub fn stop(win: Window) {
    let timer = with_state(|s| s.animations.remove(&win));
    drop(timer);
}

/// Draw `lines` lines of `scope`'s guide (beyond the first).
fn step(win: Window, scope: Scope, lines: usize, style: AnimateStyle) {
    let cursor = win.cursor().map(|(row, _)| row).unwrap_or(scope.from);
    let style = match style {
        AnimateStyle::UpDown if cursor.abs_diff(scope.from) < cursor.abs_diff(scope.to) => AnimateStyle::Down,
        AnimateStyle::UpDown => AnimateStyle::Up,
        s => s,
    };
    let shown = match style {
        AnimateStyle::Down => (scope.from, (scope.from + lines).min(scope.to)),
        AnimateStyle::Up => (scope.to.saturating_sub(lines).max(scope.from), scope.to),
        _ => {
            let line = cursor.clamp(scope.from, scope.to);
            (line.saturating_sub(lines).max(scope.from), (line + lines).min(scope.to))
        },
    };
    let _ = with_state(|s| {
        if let Some(a) = s.scopes.get_mut(&win).filter(|a| a.scope == scope) {
            a.shown = Some(shown);
        }
    });
    let _ = win.redraw_lines(shown.0 - 1, shown.1 - 1);
}

/// All of it drawn: the scope is shown whole.
fn finish(win: Window, scope: Scope) {
    let _ = with_state(|s| {
        if let Some(a) = s.scopes.get_mut(&win).filter(|a| a.scope == scope) {
            a.shown = None;
        }
    });
    stop(win);
    let _ = win.redraw_lines(scope.from - 1, scope.to - 1);
}
