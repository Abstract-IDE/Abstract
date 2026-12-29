//! Surround: brackets, quotes, tags and calls around a text, added, changed
//! and deleted.
//!
//! - `ys{motion}{surround}`, `yss` the line, `S` a selection; `<C-g>s` in
//!   insert mode
//! - `ds{surround}`, `cs{surround}{new one}`
//! - `yS`, `ySS`, `gS`, `cS`, `<C-g>S`: on lines of their own
//! - `require("surround").setup({ .. })`; [`setup`] with a [`Config`]
//!
//! What to change is worked out on the text alone ([`find`], [`change`]);
//! [`ops`] makes operators of it, which `.` repeats without asking again.

mod ask;
mod change;
mod config;
mod find;
mod ops;
mod rename;
mod setup;
mod tags;
mod text;

pub use change::Delims;
pub use config::{Config, Keys, MoveCursor};
pub use setup::{config, setup};
