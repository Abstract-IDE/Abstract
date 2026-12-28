//! Autopairs: brackets and quotes close themselves as you type.
//!
//! - an opening bracket or a quote puts its closing one after the cursor,
//!   where that makes sense; typing the closing one goes past it
//! - `<BS>` between an empty pair deletes both; `<CR>` opens it over three
//!   lines, the cursor on the indented one in the middle
//! - `:AbstractAutopairs [toggle | enable | disable]`, `b:autopairs = false`
//! - `require("autopairs")`: `.setup({ .. })`, `.toggle()`, `.enable()`,
//!   `.disable()`
//! - [`setup`] with a [`Config`]
//!
//! What a key does is decided from the text of its line alone ([`pairs`]);
//! it is then typed, not edited in, so undo and `.` take it as one insert.

mod config;
mod keys;
mod pairs;
mod setup;

pub use config::Config;
pub use setup::{config, is_enabled, set_enabled, setup, toggle};
