//! Messages: what Neovim says (`:echo`, errors, a command's output) as
//! notifications, and a command line with an icon for what is typed in it.
//!
//! Neovim's own message UI (`vim._core.ui2`) draws the command line, the
//! prompts (`:confirm`, `z=`) and the pager; it asks here where a message
//! goes ([`route`]).
//!
//! - `:AbstractMessages`: everything said so far (`:messages`)
//! - `require("messages")`: `.setup({ .. })`, `.show()`
//! - [`setup`] with a [`Config`]

mod cmdline;
mod config;
mod route;
mod search;
mod setup;
mod show;
mod ui2;

pub use config::Config;
pub use setup::{config, setup};
