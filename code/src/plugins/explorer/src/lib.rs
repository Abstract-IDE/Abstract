//! Explorer: Abstract's file explorer — a sidebar tree of the files below
//! a root, the open buffers, or what git reports as changed.
//!
//! - File icons, folder icons, indent guides, the modified mark,
//!   diagnostics and git status (symbols, and names in its colours)
//! - Follows the current file and Neovim's working directory; opens in
//!   place of netrw for directories; quits when it is the last window
//! - Keys (all configurable): open / split / vsplit / tab, expand,
//!   collapse, preview, add, delete, rename, copy, move, cut / copy /
//!   paste, yank paths, hidden files, fuzzy filter, root up / here, info,
//!   git changes, sources, review, help
//! - A directory as text: its names are lines to edit, `:w` renames, moves,
//!   copies, creates and deletes (after asking), across directories
//! - The language servers are told of files created, renamed and deleted, so
//!   that imports follow
//! - A review: a tab with the git source and each changed file's diff
//!   against HEAD beside it
//! - `:AbstractExplorer toggle | open [dir] | close | focus | reveal |
//!   edit [dir] | review | refresh | filesystem | buffers | git_status`,
//!   `require("explorer")`
//! - [`setup`] with a [`Config`]; from Lua, `require("explorer").setup({ .. })`
//!
//! Built on ab-nui: its window is a `Popup` in a split, drawn with ab-nui's
//! renderer; prompts and confirmations are ab-nui's `Input` and `Menu`.

mod actions;
mod config;
mod confirm;
mod disk;
mod edit;
mod explorer;
mod fs;
mod git;
mod hl;
mod model;
mod plan;
mod render;
mod review;
mod setup;
mod text;

pub use config::{
    Action, Config, DiagnosticSymbols, GitSymbols, Highlights, Icons, Indent, Project, Side, Source, SourceLabels,
    Style,
};
pub use edit::FILETYPE as DIRECTORY_FILETYPE;
pub use explorer::{FILETYPE, FOOTER_FILETYPE, HEADER_FILETYPE};
pub use review::TAB_NAME_VAR;
pub use setup::{close, config, edit, open, reveal, review, setup, show, toggle};
