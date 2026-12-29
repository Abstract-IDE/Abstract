//! The tab line: which tab this is, the tabs, and on the right the files
//! shown in the current one. Shown when there is more than one tab
//! (`'showtabline'`).
//!
//! `'tabline'` is `%!v:lua.require'tabline'.render()`: Neovim asks for it
//! whenever it draws the line.
//!
//! - [`rename`], `:AbstractTabRename [name]`
//! - `require("tabline").setup({ .. })`; [`setup`] with a [`Config`]

mod config;
mod line;
mod names;
mod render;
mod setup;

pub use config::Config;
pub use names::rename;
pub use render::render;
pub use setup::{config, setup};
