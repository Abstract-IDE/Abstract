//! Hover: what is known about the word under the cursor, in a popup beside
//! it, from several places: the language server, the man pages, a
//! dictionary. The popup's title lists those that may know it.
//!
//! - `:AbstractHover [show | next | prev | enter | close]`
//! - `require("hover")`: `.show()` (again: into the popup), `.next()`,
//!   `.prev()`, `.enter()`, `.close()`, `.is_open()`, `.setup({ .. })`
//! - [`setup`] with a [`Config`], [`show`], [`step`], [`enter`], [`close`]

mod config;
mod dictionary;
mod lsp;
mod man;
mod markdown;
mod popup;
mod setup;

pub use config::{Config, Source};
pub use popup::{close, enter, is_open, show, step};
pub use setup::{config, setup};
