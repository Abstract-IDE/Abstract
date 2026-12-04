//! plenary.nvim — All the Lua functions I don't want to write twice.
//! <https://github.com/nvim-lua/plenary.nvim>
//!
//! A library: nothing to configure; it loads when a plugin `require`s it.

use wp_abspm::{PluginConfig, Spec, plugin};

pub struct Plenary;

impl PluginConfig for Plenary {
    fn spec() -> Spec {
        plugin("nvim-lua/plenary.nvim").lazy(true)
    }
}
