//! Key mappings.
//!
//! Mappings to keys or to Rust callbacks go through the C API. Two things
//! go through Lua, which has what the C path lacks: *expr* mappings whose
//! callback returns the keys to type (nvim-oxi's callbacks can't return a
//! value), and listing mappings with their descriptions (nvim-oxi's keymap
//! type leaves `desc` out).

use std::str::FromStr;

use nvim_oxi::api::{self, opts::SetKeymapOpts, types::Mode as OxiMode};

use crate::backend::{self, CbError};
use crate::error::{Error, Result};
use crate::{Buffer, lua};

/// A mapping mode, as `:map` commands and `vim.keymap.set` name them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mode {
    /// `""`: normal, visual, select and operator-pending (`:map`).
    NormalVisualOperator,
    /// `"n"`
    Normal,
    /// `"v"`: visual and select.
    VisualSelect,
    /// `"x"`
    Visual,
    /// `"s"`
    Select,
    /// `"o"`
    OperatorPending,
    /// `"i"`
    Insert,
    /// `"!"`: insert and command-line.
    InsertCmdLine,
    /// `"c"`
    CmdLine,
    /// `"t"`
    Terminal,
    /// `"l"`: insert, command-line, lang-arg.
    Langmap,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::NormalVisualOperator => "",
            Mode::Normal => "n",
            Mode::VisualSelect => "v",
            Mode::Visual => "x",
            Mode::Select => "s",
            Mode::OperatorPending => "o",
            Mode::Insert => "i",
            Mode::InsertCmdLine => "!",
            Mode::CmdLine => "c",
            Mode::Terminal => "t",
            Mode::Langmap => "l",
        }
    }

    fn to_backend(self) -> OxiMode {
        match self {
            Mode::NormalVisualOperator => OxiMode::NormalVisualOperator,
            Mode::Normal => OxiMode::Normal,
            Mode::VisualSelect => OxiMode::VisualSelect,
            Mode::Visual => OxiMode::Visual,
            Mode::Select => OxiMode::Select,
            Mode::OperatorPending => OxiMode::OperatorPending,
            Mode::Insert => OxiMode::Insert,
            Mode::InsertCmdLine => OxiMode::InsertCmdLine,
            Mode::CmdLine => OxiMode::CmdLine,
            Mode::Terminal => OxiMode::Terminal,
            Mode::Langmap => OxiMode::Langmap,
        }
    }
}

impl FromStr for Mode {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        Ok(match s {
            "" | " " => Mode::NormalVisualOperator,
            "n" => Mode::Normal,
            "v" => Mode::VisualSelect,
            "x" => Mode::Visual,
            "s" => Mode::Select,
            "o" => Mode::OperatorPending,
            "i" => Mode::Insert,
            "!" => Mode::InsertCmdLine,
            "c" => Mode::CmdLine,
            "t" => Mode::Terminal,
            "l" => Mode::Langmap,
            other => return Err(Error::invalid(format!("unknown mode \"{other}\""))),
        })
    }
}

/// A mapping's options. The default is `vim.keymap.set`'s: not remapped,
/// everything else off.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeymapOpts {
    pub noremap: bool,
    pub silent: bool,
    pub nowait: bool,
    pub unique: bool,
    pub desc: Option<String>,
}

impl Default for KeymapOpts {
    fn default() -> Self {
        Self { noremap: true, silent: false, nowait: false, unique: false, desc: None }
    }
}

impl KeymapOpts {
    fn builder(&self) -> nvim_oxi::api::opts::SetKeymapOptsBuilder {
        let mut b = SetKeymapOpts::builder();
        b.noremap(self.noremap).silent(self.silent).nowait(self.nowait).unique(self.unique);
        if let Some(d) = &self.desc {
            b.desc(d.as_str());
        }
        b
    }
}

fn callback_opts(opts: &KeymapOpts, mut f: impl FnMut() + 'static) -> SetKeymapOpts {
    let mut b = opts.builder();
    b.callback(move |()| {
        f();
        Ok::<_, CbError>(())
    });
    b.build()
}

/// Map `lhs` to the keys `rhs`, everywhere.
pub fn set(mode: Mode, lhs: &str, rhs: &str, opts: &KeymapOpts) -> Result<()> {
    Ok(api::set_keymap(mode.to_backend(), lhs, rhs, &opts.builder().build())?)
}

/// Map `lhs` to a Rust callback, everywhere.
pub fn set_fn(mode: Mode, lhs: &str, opts: &KeymapOpts, f: impl FnMut() + 'static) -> Result<()> {
    Ok(api::set_keymap(mode.to_backend(), lhs, "", &callback_opts(opts, f))?)
}

/// Map `lhs` to whatever keys `f` returns when pressed (an *expr* mapping;
/// `<>` notation is replaced). It runs under the text lock: it may decide,
/// not edit. Set through Lua.
pub fn set_expr(mode: Mode, lhs: &str, opts: &KeymapOpts, f: impl Fn() -> String + 'static) -> Result<()> {
    lua::keymap_set_expr(None, mode.as_str(), lhs, opts, f)
}

pub fn del(mode: Mode, lhs: &str) -> Result<()> {
    Ok(api::del_keymap(mode.to_backend(), lhs)?)
}

/// A buffer's key while something else has it ([`Buffer::borrow_key`]).
/// Dropping it gives the key back.
#[must_use = "the key is given back when this is dropped"]
pub struct BorrowedKey {
    buf: Buffer,
    mode: Mode,
    lhs: String,
    before: Option<mlua::Table>,
}

impl Drop for BorrowedKey {
    fn drop(&mut self) {
        if !self.buf.is_valid() {
            return;
        }
        let _ = self.buf.del_keymap(self.mode, &self.lhs);
        if let Some(before) = self.before.take() {
            let _ = lua::restore_mapping(self.buf, before);
        }
    }
}

/// A mapping, as listed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeymapInfo {
    /// The mode letters it applies to (`" "` for `:map`).
    pub mode: String,
    pub lhs: String,
    /// `lhs` as [`crate::editor::getkey`] names its keys, one after another.
    pub keys: String,
    /// The keys it maps to, none (`""`) for `<Nop>`; `None` for a callback.
    pub rhs: Option<String>,
    pub desc: Option<String>,
    /// For a buffer-local mapping, its buffer.
    pub buffer: Option<Buffer>,
    pub noremap: bool,
    pub silent: bool,
    pub nowait: bool,
    pub expr: bool,
}

/// The global mappings of `mode`. Read through Lua (see the module docs).
pub fn list(mode: Mode) -> Result<Vec<KeymapInfo>> {
    lua::keymaps(None, mode.as_str())
}

/// Map `to`, everywhere, to what `lhs` is mapped to in the current buffer
/// (its own mapping, or the global one), with all its options. Whether there
/// was one. A way to run a mapping whose keys something else has: feed `to`,
/// a `<Plug>(..)` name.
pub fn copy(mode: Mode, lhs: &str, to: &str) -> Result<bool> {
    lua::copy_mapping(mode.as_str(), lhs, to)
}

impl Buffer {
    /// Map `lhs` to the keys `rhs`, in this buffer.
    pub fn set_keymap(self, mode: Mode, lhs: &str, rhs: &str, opts: &KeymapOpts) -> Result<()> {
        Ok(backend::buf(self).set_keymap(mode.to_backend(), lhs, rhs, &opts.builder().build())?)
    }

    /// Map `lhs` to a Rust callback, in this buffer.
    pub fn set_keymap_fn(self, mode: Mode, lhs: &str, opts: &KeymapOpts, f: impl FnMut() + 'static) -> Result<()> {
        Ok(backend::buf(self).set_keymap(mode.to_backend(), lhs, "", &callback_opts(opts, f))?)
    }

    /// [`set_expr`] for this buffer.
    pub fn set_keymap_expr(
        self,
        mode: Mode,
        lhs: &str,
        opts: &KeymapOpts,
        f: impl Fn() -> String + 'static,
    ) -> Result<()> {
        lua::keymap_set_expr(Some(self), mode.as_str(), lhs, opts, f)
    }

    /// Map `lhs` to a Rust callback in this buffer for as long as the
    /// [`BorrowedKey`] is kept; then the buffer's own mapping of it, if there
    /// was one, is back.
    pub fn borrow_key(
        self,
        mode: Mode,
        lhs: &str,
        opts: &KeymapOpts,
        f: impl FnMut() + 'static,
    ) -> Result<BorrowedKey> {
        let before = lua::buffer_mapping(self, mode.as_str(), lhs)?;
        self.set_keymap_fn(mode, lhs, opts, f)?;
        Ok(BorrowedKey { buf: self, mode, lhs: lhs.into(), before })
    }

    pub fn del_keymap(self, mode: Mode, lhs: &str) -> Result<()> {
        Ok(backend::buf(self).del_keymap(mode.to_backend(), lhs)?)
    }

    /// This buffer's own mappings of `mode`. Read through Lua.
    pub fn keymaps(self, mode: Mode) -> Result<Vec<KeymapInfo>> {
        lua::keymaps(Some(self), mode.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_round_trip() {
        for m in ["", "n", "v", "x", "s", "o", "i", "!", "c", "t", "l"] {
            assert_eq!(m.parse::<Mode>().unwrap().as_str(), m);
        }
        assert!("q".parse::<Mode>().is_err());
    }
}
