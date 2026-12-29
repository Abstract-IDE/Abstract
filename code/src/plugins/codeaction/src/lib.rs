//! Code actions: what the language servers offer at the cursor (or for the
//! selection), each with the changes it makes shown as a diff before it is
//! applied.
//!
//! Neovim asks the servers, lists what they answer and applies the one
//! chosen (`vim.lsp.buf.code_action()`). This adds the preview, through the
//! standard way to give `vim.ui.select` one (`preview_item`), so it is there
//! however code actions are asked for.
//!
//! - `:AbstractCodeAction`
//! - `require("codeaction")`: `.code_action()`, `.setup({ .. })`
//! - [`setup`] with a [`Config`], [`code_action`]

mod changes;
mod config;
mod preview;
mod setup;

pub use config::Config;
pub use setup::{code_action, config, setup};
