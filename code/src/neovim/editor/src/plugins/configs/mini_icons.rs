//! mini.icons — Icon provider. Part of the 'mini.nvim' library.
//! <https://github.com/nvim-mini/mini.icons>
//!
//! A library: nothing to configure; it loads when a plugin `require`s it.

use wp_abspm::{PluginConfig, Spec, plugin};

pub struct MiniIcons;

impl PluginConfig for MiniIcons {
    fn spec() -> Spec {
        plugin("nvim-mini/mini.icons").lazy(true)
    }
}
