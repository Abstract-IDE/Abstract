//! Colorizer: colours written in a text (`#ff8800`, `rgb(255 136 0)`,
//! `hsl(32 100% 50%)`) shown in their own colour.
//!
//! - `:AbstractColorizer [toggle | enable | disable]`
//! - `require("colorizer")`: `.setup({ .. })`, `.toggle()`, `.enable()`,
//!   `.disable()`
//! - [`setup`] with a [`Config`]
//!
//! Nothing is kept in the buffer: the lines being drawn are searched
//! ([`parse`]) while Neovim redraws, so it is always current and costs
//! nothing off screen.

mod config;
mod draw;
mod names;
mod parse;
mod setup;

pub use config::{Config, Style};
pub use draw::{is_enabled, set_enabled};
pub use parse::{Color, Formats, find};
pub use setup::{config, setup};
