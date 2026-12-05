//! Indent guides: a line at each indentation level, and the scope the cursor
//! is in drawn brighter, growing out from the cursor when it changes.
//!
//! Drawn while Neovim redraws (a decoration provider), on the lines in view
//! only; nothing is stored in the buffer. The scope comes from treesitter
//! when the buffer has a parser, from indentation otherwise.

mod animate;
mod config;
mod levels;
mod render;
mod scope;
mod setup;
mod source;
mod state;
mod treesitter;

pub use config::{AnimateStyle, Animation, GuidesConfig, IndentGuides, ScopeGuide};
pub use setup::{Switch, set_enabled, setup};
