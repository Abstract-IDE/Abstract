//! Grapple: tag the files you are working on, and go to each with a key;
//! the cursor goes back to where it was.
//!
//! - [`toggle`] tags the current file, [`select`] goes to the nth tag,
//!   [`cycle`] to the next or the one before
//! - [`tags`], [`scopes`], [`loaded`] list them, to open, move and remove
//! - `:AbstractGrapple [..]`, `require("grapple")`, [`setup`] with a
//!   [`Config`]
//! - [`status`]: the tags at a glance, for a status line
//!
//! Every [`Scope`] (a repository, by default) has tags of its own, kept
//! between sessions ([`store`]).

mod config;
mod files;
mod list;
mod scope;
mod setup;
mod store;
mod tags;

pub use config::Config;
pub use files::{cycle, select, status, toggle};
pub use list::{loaded, scopes, tags, toggle_scopes, toggle_tags};
pub use scope::Scope;
pub use setup::{config, setup};
