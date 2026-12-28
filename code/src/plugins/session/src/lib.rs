//! Session: what was open in a directory, saved when Neovim quits and
//! loaded again when asked.
//!
//! - `:AbstractSession [pick | here | last | save | delete | delete_here]`
//! - `require("session")`: the same, as functions, and `.setup({ .. })`
//! - [`setup`] with a [`Config`]; [`pick`], [`load_here`], [`load_last`],
//!   [`save`], [`delete`], [`delete_here`], [`actions`]
//!
//! One session per directory, a file `:mksession` writes ([`files`]).

mod config;
mod files;
mod session;
mod setup;

pub use config::Config;
pub use session::{actions, delete, delete_here, load_here, load_last, pick, save};
pub use setup::{config, setup};
