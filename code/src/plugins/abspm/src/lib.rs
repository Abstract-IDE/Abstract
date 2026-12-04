//! # abspm — Abstract's plugin manager
//!
//! Plugins are declared in Lua spec files (lazy.nvim's format: `"owner/repo"`,
//! `lazy`, `event`, `ft`, `keys`, `dependencies`, …, then `opts`/`config`),
//! in Rust ([`plugin`]`("owner/repo").lazy(true).on_ft(..)`), or both
//! ([`Registry`]). Sources: `owner/repo` (GitHub), `gitlab:`, `codeberg:`,
//! `sourcehut:`, `bitbucket:` prefixes, or any git URL.
//!
//! ## How it differs from lazy.nvim
//!
//! lazy.nvim runs every spec file at startup (all `opts` tables, all
//! closures), then decides what to load. abspm reads each file's declaration
//! straight from its source ([`luaspec`]), without running any Lua, so a
//! startup is:
//!
//! 1. read the declarations and resolve the graph: names, dependencies,
//!    laziness (eager unless marked lazy), order;
//! 2. reset 'runtimepath' to the minimum and turn off Neovim's own plugin
//!    loading (abspm sources scripts itself, in order);
//! 3. `stat` each plugin directory: missing ones are cloned, in parallel,
//!    before anything loads (no git process runs when all are there);
//! 4. arm the triggers of lazy plugins: one autocommand per event, one stub
//!    per command and key, and a `require` hook for their Lua modules;
//! 5. load the eager plugins, highest priority first.
//!
//! A spec file runs when, and only when, its plugin loads.
//!
//! From Neovim 0.12's `vim.pack` it takes the git model: partial clones,
//! detached checkouts of resolved revisions, a lockfile installs follow
//! (`abspm.lock`, TOML), and updates fetched first and applied only after
//! review (`:Abspm`).
//!
//! `:Abspm` opens the manager; from Lua, `require("abspm")` has `load`,
//! `loaded`, `plugins` and `stats`. Events: `User AbspmLoad` (data
//! `{ name }`) after each plugin loads, `User VeryLazy` once startup is over.

mod api;
mod config;
mod git;
mod graph;
mod jobs;
mod lazy;
mod lock;
mod lua_api;
pub mod luaspec;
mod manager;
mod ops;
mod plugin_config;
mod registry;
mod rtp;
mod scan;
pub mod semver;
mod spec;
mod startup;
mod triggers;
mod ui;

pub use api::{PluginInfo, Stats, executable, is_loaded, load, plugins, stats};
pub use config::Config;
pub use lazy::Lazy;
pub use manager::{LoadError, Reason};
pub use plugin_config::PluginConfig;
pub use registry::Registry;
pub use spec::{Build, Chunk, DEFAULT_PRIORITY, Loaded, Lua, SetupFn, Source, Spec, Version, local, plugin};
pub use startup::setup;
