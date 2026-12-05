//! Plugins declared (and configured) in Rust: each a type implementing
//! `PluginConfig`. The `.lua` files beside them are spec files. Abstract's
//! own plugins (not managed by abspm) are configured here too.

pub mod conduit;
pub mod dashboard;
pub mod explorer;
mod mini_icons;
mod nio;
mod nui;
mod plenary;
mod schemastore;
mod web_devicons;

pub use mini_icons::MiniIcons;
pub use nio::Nio;
pub use nui::Nui;
pub use plenary::Plenary;
pub use schemastore::SchemaStore;
pub use web_devicons::WebDevicons;
