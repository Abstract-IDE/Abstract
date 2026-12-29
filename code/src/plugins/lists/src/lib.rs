//! Lists of places in the code: diagnostics, symbols, what the language
//! server knows about the word under the cursor, and the quickfix and
//! location lists; each shown where it is while you move through them. The
//! quickfix window itself gets the same keys, and more.
//!
//! - `:AbstractLists diagnostics | symbols | lsp | quickfix | …`
//! - `require("lists")` has a function for each, and `.setup({ .. })`
//! - [`setup`] with a [`Config`], [`toggle`], [`open`], [`close`]

mod calls;
mod config;
mod help;
mod place;
mod preview;
mod quickfix;
mod setup;
mod sources;
mod stack;
mod tree;
mod view;

pub use config::Config;
pub use setup::{config, setup};
pub use sources::List;
pub use view::{FILETYPE, close, open, toggle};
