//! Renamer: rename the symbol under the cursor, everywhere, through the
//! language server.
//!
//! The prompt opens beside the symbol, holding its name, with every place
//! it is used in the buffer highlighted. `<CR>` renames; what changed is
//! listed in the quickfix list.
//!
//! - `:AbstractRename [name]` (without a name, it asks)
//! - `require("renamer").rename(name?)`, `.setup({ .. })`
//! - [`setup`] with a [`Config`], [`rename`], [`rename_to`]

mod config;
mod edits;
mod rename;
mod setup;

pub use config::Config;
pub use rename::{rename, rename_to};
pub use setup::{config, setup};
