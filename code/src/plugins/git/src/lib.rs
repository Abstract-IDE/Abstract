//! Git: what changed in a file since it was last staged, shown by signs
//! beside its lines; staging and undoing it from there; and who changed what.
//!
//! - `:AbstractGit next | stage | reset | preview | blame | …`
//! - `require("git")` has a function for each, and `.setup({ .. })`
//! - [`setup`] with a [`Config`], [`status`], and a function for each command

mod actions;
mod annotate;
mod blame;
mod config;
mod draw;
mod files;
mod hunks;
mod popup;
mod repo;
mod setup;
mod text;
mod view;
mod watch;

pub use actions::{Lines, list, next, preview, previous, reset, reset_file, select, stage, stage_file, unstage_file};
pub use annotate::{line_popup as blame, toggle_line_blame, toggle_pane as blame_file};
pub use config::{Config, Signs};
pub use files::{Status, is_enabled, set_enabled, status};
pub use setup::{config, setup};
pub use view::{diff, show};
