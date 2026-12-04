//! Abstract's plugins, through abspm: where they live, and how a failing
//! config is reported (pointing at the `.lua` file and line, through the
//! `--@src` markers the templating leaves).

use std::path::PathBuf;

use wp_abspm::{Config, LoadError};

use super::{registry, spec};
use crate::utils::{
    constants,
    trace::{self, NotifyLevel},
};

pub fn setup() -> wl_nvim::Result<()> {
    let cfg = Config {
        root: PathBuf::from(&*constants::NVIM_PM_INSTALL_HOME),
        lockfile: PathBuf::from(&*constants::NVIM_PM_LOCK).join("abspm.lock"),
        rtp_prepend: vec![PathBuf::from(&*constants::NVIM_TREESITTER_HOME)],
        on_error: Some(report),
        ..Default::default()
    };
    wp_abspm::setup(cfg, registry::plugins()).map_err(wl_nvim::Error::invalid)
}

/// Report a plugin's error; for its config chunk, with the code around the
/// failing line of the `.lua` file.
fn report(err: &LoadError) {
    let report = match (&err.chunk, &err.code) {
        (Some(chunk), Some(code)) => format_chunk_error(err, chunk.file, chunk.line, code),
        _ => err.to_string(),
    };
    tracing::error!("{report}");
    if report.contains("-->") {
        trace::vim_notify_error_report(&report);
    } else {
        trace::vim_notify(&report, NotifyLevel::Error);
    }
}

/// ```text
/// [Abstract] blink.cmp: error in its config
///   1 --> src/neovim/editor/src/plugins/registry.rs:57 (declared)
///   2 --> src/neovim/editor/src/plugins/configs/blink.lua:42
///    41 |     sources = {
/// >  42 |         default = oops(
///    43 |         providers = {
///   = ')' expected near 'providers'
/// ```
fn format_chunk_error(err: &LoadError, rust_file: &str, rust_line: u32, code: &str) -> String {
    // Errors from the chunk itself carry its name: `[string "plugin:<name>"]:<line>:`.
    let tag = format!("[string \"plugin:{}\"]:", err.plugin);
    let mut report = format!("[Abstract] {}: error in its {}\n", err.plugin, err.phase);
    report.push_str(&format!("  1 --> {rust_file}:{rust_line} (declared)\n"));
    // The error itself is the first line (the rest is a traceback); the
    // chunk's line is the first place the chunk is named, in either.
    let msg = err.message.trim().lines().next().unwrap_or("").trim_start_matches("runtime error: ");
    // Its own position is shown above: `[string "plugin:x"]:12: message` → `message`.
    let msg = msg.strip_prefix(&tag).and_then(|rest| rest.split_once(": ")).map_or(msg, |(_, m)| m);
    let line = err.message.match_indices(&tag).find_map(|(pos, _)| {
        let rest = &err.message[pos + tag.len()..];
        rest[..rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len())].parse::<usize>().ok()
    });
    let Some(lua_line) = line else {
        report.push_str(&format!("  = {}", err.message.trim()));
        return report;
    };
    if let Some(src) = spec::resolve_source(code, lua_line) {
        let path = spec::resolve_full_path(rust_file, &src.relative_path);
        report.push_str(&format!("  2 --> {path}:{}\n", src.source_line));
        let lines: Vec<&str> = code.lines().collect();
        let first = lua_line.saturating_sub(2);
        let last = (lua_line + 1).min(lines.len());
        for (i, text) in lines.iter().enumerate().take(last).skip(first) {
            if text.trim_start().starts_with("--@src:") {
                continue;
            }
            let shown = src.source_line as isize - (lua_line as isize - 1 - i as isize);
            if shown > 0 {
                let marker = if i + 1 == lua_line { ">" } else { " " };
                report.push_str(&format!("{marker} {shown:4} | {text}\n"));
            }
        }
    }
    report.push_str(&format!("  = {msg}"));
    report
}
