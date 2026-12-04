//! Plugins declared in Rust: one type per plugin, implementing
//! [`PluginConfig`].

use crate::spec::{Loaded, Spec};

/// A plugin declared, and optionally configured, in Rust:
///
/// ```ignore
/// pub struct MiniIcons;
///
/// impl PluginConfig for MiniIcons {
///     fn spec() -> Spec {
///         plugin("nvim-mini/mini.icons").lazy(true)
///     }
///
///     fn setup(plugin: Loaded<'_>) -> Result<(), String> {
///         // configure it, now that it is loaded
///         Ok(())
///     }
/// }
/// ```
///
/// Added with [`Registry::load`](crate::Registry::load).
pub trait PluginConfig {
    /// Where it comes from, which revision, when it loads, what it needs.
    fn spec() -> Spec;

    /// Configure it once it has loaded (its scripts sourced, after a Lua
    /// `config` if the spec has one). Nothing by default.
    fn setup(_plugin: Loaded<'_>) -> Result<(), String> {
        Ok(())
    }
}
