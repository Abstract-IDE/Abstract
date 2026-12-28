//! Operators of our own: a Rust callback behind `g@` ('operatorfunc').
//!
//! [`set`] a callback, then type `g@` and a motion (or `g@` over a
//! selection): Neovim calls it with the `'[` and `']` marks around the text,
//! and `.` runs it again over the next one.

use crate::error::Result;
use crate::{lua, option};

/// What the motion covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MotionKind {
    /// From `'[` to `']`, that character included.
    Char,
    /// Whole lines.
    Line,
    /// The columns between the marks, on every line.
    Block,
}

/// 'operatorfunc' is a string: the callback is kept in this Lua module.
const MODULE: &str = "neovim-rs.operator";

/// Make `f` what `g@` does, until the next call.
pub fn set(f: impl Fn(MotionKind) + 'static) -> Result<()> {
    let l = lua::lua();
    let run = l.create_function(move |_, kind: String| {
        f(match kind.as_str() {
            "line" => MotionKind::Line,
            "block" => MotionKind::Block,
            _ => MotionKind::Char,
        });
        Ok(())
    })?;
    let module = l.create_table()?;
    module.set("run", run)?;
    let loaded: mlua::Table = l.globals().get::<mlua::Table>("package")?.get("loaded")?;
    loaded.set(MODULE, module)?;
    option::set("operatorfunc", format!("v:lua.require'{MODULE}'.run"))
}
