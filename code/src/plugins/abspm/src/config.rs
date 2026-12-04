//! How abspm is set up: where plugins and the lockfile live, how startup
//! behaves.

use std::path::PathBuf;

use crate::manager::LoadError;

#[derive(Clone, Debug)]
pub struct Config {
    /// Where plugins are installed, one directory each.
    pub root: PathBuf,
    /// The lockfile (keep it under version control).
    pub lockfile: PathBuf,
    /// Directories put first on 'runtimepath' (parsers, …).
    pub rtp_prepend: Vec<PathBuf>,
    /// Reset 'runtimepath' and 'packpath' to Neovim's own, the user's
    /// config and data `site`, and [`rtp_prepend`](Self::rtp_prepend).
    pub reset_rtp: bool,
    /// `$VIMRUNTIME/plugin` scripts never sourced, by name (`"tutor"`,
    /// `"netrwPlugin"`, `"gzip"`, …).
    pub disabled_builtins: Vec<String>,
    /// Clone missing plugins at startup (waiting for them).
    pub install_missing: bool,
    /// Git jobs at once.
    pub concurrency: usize,
    /// Byte-compile and cache Lua modules (`vim.loader`).
    pub bytecode_cache: bool,
    /// Shows errors in plugins' Lua and files; a notification without it.
    pub on_error: Option<fn(&LoadError)>,
}

impl Default for Config {
    fn default() -> Self {
        let data = std::env::var("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|_| std::env::var("HOME").map(|h| PathBuf::from(h).join(".local/share")))
            .unwrap_or_default()
            .join("nvim");
        Self {
            root: data.join("abspm"),
            lockfile: data.join("abspm-lock.json"),
            rtp_prepend: Vec::new(),
            reset_rtp: true,
            disabled_builtins: vec!["tutor".into()],
            install_missing: true,
            concurrency: std::thread::available_parallelism().map_or(8, |n| n.get().clamp(4, 16)),
            bytecode_cache: true,
            on_error: None,
        }
    }
}
