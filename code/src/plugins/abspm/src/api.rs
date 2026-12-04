//! What other Rust code asks of abspm at runtime.

use std::path::PathBuf;
use std::time::Duration;

use crate::manager::{self, Reason, Status};

/// Whether `program` is on `$PATH` (for [`Spec::when`]).
pub fn executable(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(program).is_file()))
}

/// Load a plugin now (with its dependencies).
pub fn load(name: &str) -> Result<(), String> {
    manager::load_named(name, Reason::Manual)
}

pub fn is_loaded(name: &str) -> bool {
    manager::with(|s| s.index.get(name).is_some_and(|&i| s.plugins[i].status == Status::Loaded)).unwrap_or(false)
}

/// How a session's plugins stand.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    pub count: usize,
    pub loaded: usize,
    /// From [`setup`] being called to the eager plugins being loaded.
    pub startup: Duration,
}

pub fn stats() -> Stats {
    manager::with(|s| Stats {
        count: s.plugins.len(),
        loaded: s.plugins.iter().filter(|p| p.status == Status::Loaded).count(),
        startup: s.startup_time,
    })
    .unwrap_or_default()
}

/// One plugin, as listed.
#[derive(Clone, Debug)]
pub struct PluginInfo {
    pub name: String,
    pub dir: PathBuf,
    pub lazy: bool,
    pub installed: bool,
    pub loaded: bool,
    /// What loaded it, when it is.
    pub reason: Option<Reason>,
    pub time: Duration,
}

pub fn plugins() -> Vec<PluginInfo> {
    manager::with(|s| {
        s.plugins
            .iter()
            .map(|p| PluginInfo {
                name: p.spec.name.clone(),
                dir: p.dir.clone(),
                lazy: p.lazy,
                // A loaded plugin whose files were deleted is loaded, not installed.
                installed: p.status != Status::Missing && p.dir.is_dir(),
                loaded: p.status == Status::Loaded,
                reason: p.reason.clone(),
                time: p.time,
            })
            .collect()
    })
    .unwrap_or_default()
}
