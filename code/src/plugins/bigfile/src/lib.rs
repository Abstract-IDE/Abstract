//! Bigfile: open big files without the features that make them slow.
//!
//! A file bigger than [`Config::size`], or whose lines are longer than
//! [`Config::line_length`] on average (minified code), gets the filetype
//! `bigfile`: no treesitter, no language server, no filetype plugin. Its
//! window drops folding, the status column and conceal; matching parens
//! and completion are off in it; plain syntax highlighting for its real
//! filetype stays.
//!
//! [`setup`] with a [`Config`].

mod config;
mod detect;
mod setup;

pub use config::Config;
pub use detect::{FILETYPE, is_big};
pub use setup::setup;
