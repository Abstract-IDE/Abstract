//! Winbar: along the top of each window, the file it shows and the symbols
//! the cursor is in, each a click away from those beside it.
//!
//! - `:AbstractWinbar [toggle | enable | disable | pick]`
//! - `require("winbar")` has a function for each, and `.setup({ .. })`
//! - [`setup`] with a [`Config`], [`set_enabled`], [`pick`]
//! - for other plugins: the [`symbols`] of a buffer. They are asked for again
//!   by [`refresh_symbols`], and `User AbstractSymbolsChanged` tells when
//!   there are others.

mod bar;
mod config;
mod kinds;
mod line;
mod menu;
mod setup;
mod source;
mod symbols;
mod treesitter;

pub use bar::{is_enabled, set_enabled};
pub use config::Config;
pub use kinds::Kind;
pub use menu::pick;
pub use setup::{config, setup};
pub use source::{Tree, refresh as refresh_symbols, symbols};
pub use symbols::Symbol;
