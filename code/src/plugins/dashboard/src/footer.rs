//! Ready-made footer lines.

use std::time::Duration;

use wp_ui::text::{Line, Span};

use crate::hl;

/// `⚡ Neovim loaded 35/70 plugins in 29.54ms`.
pub fn startup(loaded: usize, count: usize, time: Duration) -> Line {
    let ms = time.as_secs_f64() * 1000.0;
    Line::from_spans([
        Span::hl("⚡ ", hl::SPECIAL),
        Span::hl("Neovim loaded ", hl::FOOTER),
        Span::hl(format!("{loaded}/{count}"), hl::SPECIAL),
        Span::hl(" plugins in ", hl::FOOTER),
        Span::hl(format!("{ms:.2}ms"), hl::SPECIAL),
    ])
}

/// `v0.12.6 |  11:16:AM (05-12-2026)`.
pub fn info() -> Line {
    // `:version` starts with "NVIM v0.12.6".
    let version = wl_nvim::vimscript::exec_output("version")
        .ok()
        .and_then(|out| out.split_whitespace().find(|w| w.starts_with('v')).map(str::to_string))
        .unwrap_or_default();
    let clock: String =
        wl_nvim::vimscript::call("strftime", ("\u{f43a} %I:%M:%p (%d-%m-%Y)",)).unwrap_or_default();
    let text = if clock.is_empty() { version } else { format!("{version} | {clock}") };
    Line::from_spans([Span::hl(text, hl::DESC)])
}
