//! nvim-web-devicons — File-type icons, with colors.
//! <https://github.com/nvim-tree/nvim-web-devicons>
//!
//! A library: nothing to configure; it loads when a plugin `require`s it.

use wp_abspm::{PluginConfig, Spec, plugin};

pub struct WebDevicons;

impl PluginConfig for WebDevicons {
    fn spec() -> Spec {
        plugin("nvim-tree/nvim-web-devicons").lazy(true)
    }
}
