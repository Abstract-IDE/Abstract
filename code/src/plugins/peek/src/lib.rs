//! Peek: where a symbol is defined, implemented or used, in a window over
//! the text. It is the file itself: it can be edited, and peeked from again.
//!
//! - `:AbstractPeek definition | type_definition | implementation |
//!   declaration | references | close`
//! - `require("peek")` has a function for each, and `.setup({ .. })`
//! - [`setup`] with a [`Config`], [`peek`] at a [`Kind`], [`open`] any place
//!   of a buffer, [`close_all`]

mod config;
mod lsp;
mod setup;
mod window;

pub use config::Config;
pub use lsp::{Kind, Place, peek, places};
pub use setup::{config, setup};
pub use window::{close_all, open};
