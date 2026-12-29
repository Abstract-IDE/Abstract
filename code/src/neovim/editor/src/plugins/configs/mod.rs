//! Plugins declared (and configured) in Rust: each a type implementing
//! `PluginConfig`. The `.lua` files beside them are spec files. Abstract's
//! own plugins (not managed by abspm) are configured here too.

pub mod bigfile;
pub mod conduit;
pub mod dashboard;
pub mod explorer;
pub mod indent;
pub mod java_ui;
mod nio;
pub mod notifier;
mod plenary;
mod schemastore;

pub use nio::Nio;
pub use plenary::Plenary;
pub use schemastore::SchemaStore;
