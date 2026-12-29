//! Shows which keys can come next: after a prefix such as `<Leader>` or `g`,
//! and a moment, a popup lists the mappings that start with it, and
//! Neovim's own keys.
//!
//! - [`setup`] with a [`Config`]; [`add`] names groups of keys
//! - `:AbstractKeys [prefix]` and [`show`] open the popup at once
//! - `require("keys").add({ .. })` maps and names keys from Lua

mod config;
mod keys;
mod lists;
mod popup;
mod presets;
mod session;
mod setup;
mod spec;
mod tree;
mod triggers;

pub use config::Config;
pub use session::{Show, show};
pub use setup::{config, setup};
pub use spec::{add, group};
