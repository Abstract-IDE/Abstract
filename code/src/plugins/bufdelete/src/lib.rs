//! Bufdelete: delete buffers without closing the windows that show them.
//!
//! - `:AbstractBufDelete[!] [current | other | all]` (`!` discards unsaved
//!   changes)
//! - `require("bufdelete").delete({ buf, force, wipe })`, `.other()`, `.all()`

mod delete;
mod setup;

pub use delete::{Opts, all, delete, other};
pub use setup::setup;
