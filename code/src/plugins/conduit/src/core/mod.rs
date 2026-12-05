//! Conduit's driver interface, shared by the plugin and every driver.
//!
//! A driver connects to one kind of server (a database, a key-value store,
//! a message broker) from a [`ConnUrl`] and then:
//!
//! - runs one statement or command at a time ([`Driver::execute`]), sending
//!   what it gets back to a [`Sink`] as [`Output`]s: tables of [`Value`]s,
//!   status lines, text, or broker [`Message`]s (as they arrive, for a live
//!   subscription);
//! - lists its schema as a tree of [`Node`]s ([`Driver::children`]): databases,
//!   tables, columns, keys, topics, queues…, each with the queries to run on it;
//! - offers names to complete ([`Driver::completions`]).
//!
//! Each driver module exports a [`DriverInfo`]: its URL schemes, the filetype
//! of its query buffers, how its statements are split ([`StatementStyle`])
//! and how to connect. Nothing here touches Neovim.

mod driver;
mod error;
mod output;
mod schema;
mod sink;
pub mod split;
mod url;
mod value;

pub use async_trait::async_trait;
pub use driver::{ConnectFuture, Driver, DriverInfo, Exec, Kind, StatementStyle};
pub use error::{Error, Result};
pub use output::{Column, Message, Output, Table};
pub use schema::{Action, Completion, CompletionKind, Node, NodeKind};
pub use sink::Sink;
pub use url::{ConnUrl, Host};
pub use value::Value;
