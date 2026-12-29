//! Helpview: help pages that are easier to read. Tags, links, options, keys
//! and code stand out, code blocks have a background and say their language,
//! chapters a line across the window.
//!
//! - `:AbstractHelpview [toggle | enable | disable]`
//! - `require("helpview")`: `.setup({ .. })`, `.toggle()`, `.enable()`,
//!   `.disable()`
//! - [`setup`] with a [`Config`]
//!
//! The page itself isn't touched: it is read ([`parse`]) when it changes,
//! and the lines in sight are marked while Neovim redraws.

mod config;
mod draw;
mod parse;
mod setup;

pub use config::Config;
pub use draw::{is_enabled, set_enabled};
pub use setup::{config, setup};
