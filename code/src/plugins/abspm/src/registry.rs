//! What [`setup`](crate::setup) is given: the plugins, declared in Lua spec
//! files, in Rust, or both.

use crate::plugin_config::PluginConfig;
use crate::spec::{Chunk, Spec};

/// The plugins to manage, added one by one:
///
/// ```ignore
/// Registry::new()
///     .lua(chunk)              // a Lua spec file
///     .load(configs::Plenary)  // a type implementing `PluginConfig`
/// ```
#[derive(Clone, Debug, Default)]
pub struct Registry {
    pub(crate) lua: Vec<Chunk>,
    pub(crate) rust: Vec<Spec>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    /// A Lua spec file (lazy.nvim's format, see [`crate::luaspec`]): it
    /// declares its plugin (and nested dependencies) and configures it.
    pub fn lua(mut self, file: Chunk) -> Self {
        self.lua.push(file);
        self
    }

    /// A plugin declared in Rust: its [`PluginConfig::spec`], configured by
    /// its [`PluginConfig::setup`] once loaded.
    pub fn load<C: PluginConfig>(mut self, _config: C) -> Self {
        let mut spec = C::spec();
        spec.setup.get_or_insert(C::setup);
        self.rust.push(spec);
        self
    }

    /// A plugin spec as it is ([`plugin`](crate::plugin)`("…")…`), for one
    /// that needs no type of its own.
    pub fn spec(mut self, spec: Spec) -> Self {
        self.rust.push(spec);
        self
    }
}
