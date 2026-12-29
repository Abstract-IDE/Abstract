//! # neovim-rs — Abstract's gateway to Neovim
//!
//! Every call Abstract makes into Neovim goes through this crate. It calls
//! Neovim's **C API** wherever there is one; the [`lua`] module is the
//! explicit fallback for the few things only Lua has.
//!
//! ## Design
//!
//! - **Our own types.** [`Buffer`], [`Window`] and [`TabPage`] are `Copy`
//!   handles (4 bytes: Neovim's own handle). Options, variables and function
//!   results are [`Value`]s, converted with [`FromValue`] / [`IntoValue`].
//!   Window configurations, extmarks, autocommands, commands and mappings
//!   are plain structs and builders.
//! - **Hot paths stay lean.** Lines, extmarks and highlights go straight to
//!   the C functions with borrowed data, never through [`Value`].
//! - **One backend.** Today the C calls are made through the vendored
//!   nvim-oxi; it is private (no nvim-oxi type is part of this API), so it
//!   can be replaced by our own FFI module by module, without touching a
//!   caller.
//!
//! ## Map
//!
//! | module        | what                                                    |
//! | ------------- | ------------------------------------------------------- |
//! | [`buffer`]    | [`Buffer`]: lines, text, name, options, variables       |
//! | [`window`]    | [`Window`]: open floats/splits ([`WinConfig`]), view     |
//! | [`tabpage`]   | [`TabPage`]                                             |
//! | [`option`]    | options, global or in a [`Scope`]                       |
//! | [`diff`]      | what differs between two texts                          |
//! | [`extmark`]   | [`Namespace`], [`Extmark`], [`DecorationProvider`]      |
//! | [`highlight`] | highlight groups: define, link, read ([`Highlight`])    |
//! | [`autocmd`]   | [`Autocmd`], [`Augroup`]                                |
//! | [`keymap`]    | mappings to keys or Rust callbacks                      |
//! | [`operator`]  | operators of our own, repeated by `.`                   |
//! | [`command`]   | user [`Command`]s                                       |
//! | [`vimscript`] | Ex commands, vimscript functions, expressions           |
//! | [`editor`]    | mode, input, messages, variables, runtime paths         |
//! | [`lua`]       | the Lua fallback: schedule, timers, work on a thread, … |
//! | [`value`]     | [`Value`] and its conversions                           |
//!
//! Everything must run on Neovim's main thread (from a callback, an
//! autocommand, [`lua::schedule`], ...).

pub mod autocmd;
mod backend;
pub mod buffer;
pub mod buftype;
pub mod command;
pub mod diff;
pub mod editor;
pub mod error;
pub mod extmark;
pub mod highlight;
pub mod keymap;
pub mod lua;
pub mod operator;
pub mod option;
pub mod tabpage;
pub mod value;
pub mod vimscript;
pub mod window;

pub use autocmd::{Augroup, Autocmd, AutocmdArgs, AutocmdId, AutocmdInfo};
pub use buffer::Buffer;
pub use buftype::Buftype;
pub use command::{Addr, Command, CommandArgs, Complete, Nargs};
pub use diff::Hunk;
pub use error::{Error, Result};
pub use extmark::{Chunk, DecorationProvider, DrawRange, DrawWin, Extmark, HlMode, Namespace, VirtTextPos};
pub use highlight::Highlight;
pub use keymap::{BorrowedKey, KeymapOpts, Mode};
pub use operator::MotionKind;
pub use option::Scope;
pub use tabpage::TabPage;
pub use value::{Dict, FromValue, IntoArgs, IntoValue, Value};
pub use window::{Anchor, Border, Relative, SplitDir, TitlePos, WinConfig, Window};
