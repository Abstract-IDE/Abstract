//! nui.nvim — UI component library for Neovim.
//! <https://github.com/MunifTanjim/nui.nvim>
//!
//! A library: nothing to configure; it loads when a plugin `require`s it.

use wp_abspm::{PluginConfig, Spec, plugin};

pub struct Nui;

impl PluginConfig for Nui {
    fn spec() -> Spec {
        plugin("MunifTanjim/nui.nvim").lazy(true)
    }
}
