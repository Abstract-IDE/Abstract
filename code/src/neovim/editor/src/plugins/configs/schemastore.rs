//! schemastore.nvim — JSON/YAML schemas from SchemaStore.org, for language servers.
//! <https://github.com/b0o/schemastore.nvim>
//!
//! A library: nothing to configure; it loads when a plugin `require`s it.

use wp_abspm::{PluginConfig, Spec, plugin};

pub struct SchemaStore;

impl PluginConfig for SchemaStore {
    fn spec() -> Spec {
        plugin("b0o/schemastore.nvim").lazy(true)
    }
}
