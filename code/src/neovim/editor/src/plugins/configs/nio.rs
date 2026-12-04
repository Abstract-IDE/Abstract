//! nvim-nio — A library for asynchronous IO in Neovim.
//! <https://github.com/nvim-neotest/nvim-nio>
//!
//! A library: nothing to configure; it loads when a plugin `require`s it.

use wp_abspm::{PluginConfig, Spec, plugin};

pub struct Nio;

impl PluginConfig for Nio {
    fn spec() -> Spec {
        plugin("nvim-neotest/nvim-nio").version("*").lazy(true)
    }
}
