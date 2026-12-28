//! Hop: every word on the screen gets a label; typing it jumps there.
//!
//! - [`words`], `:AbstractHop`, `require("hop").words()`
//! - `require("hop").setup({ .. })`; [`setup`] with a [`Config`]
//!
//! The nearer the word, the shorter its label ([`labels`]).

mod config;
mod jump;
mod labels;
mod setup;

pub use config::Config;
pub use jump::words;
pub use setup::{config, setup};
