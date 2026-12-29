//! Symbols from the syntax tree, for a text no language server knows. The
//! parsers are Lua's.

use std::cell::RefCell;
use std::mem::ManuallyDrop;

use mlua::{Function, Table};
use wl_nvim::{Buffer, lua};
use wp_ui::Result;

use crate::kinds::Kind;
use crate::symbols::{Pos, Symbol};

thread_local! {
    /// `treesitter.lua`. `ManuallyDrop`: Lua is gone at thread exit.
    static MODULE: ManuallyDrop<RefCell<Option<(Table, Function)>>> = const { ManuallyDrop::new(RefCell::new(None)) };
}

fn module() -> Result<(Table, Function)> {
    if let Some(module) = MODULE.with(|m| m.borrow().clone()) {
        return Ok(module);
    }
    let l = lua::lua();
    let module: Table = l.load(include_str!("treesitter.lua")).set_name("=winbar/treesitter").eval()?;
    let kind = l.create_function(|_, node: String| Ok(Kind::of_node(&node).is_some()))?;
    MODULE.with(|m| *m.borrow_mut() = Some((module.clone(), kind.clone())));
    Ok((module, kind))
}

fn read(list: Table) -> Result<Vec<Symbol>> {
    list.sequence_values::<Table>()
        .map(|t| {
            let t = t?;
            let node: String = t.get("type")?;
            let at = |row: &str, col: &str| -> Result<Pos> { Ok((t.get(row)?, t.get(col)?)) };
            Ok(Symbol {
                name: t.get("name")?,
                kind: Kind::of_node(&node).unwrap_or(crate::kinds::FUNCTION),
                start: at("sr", "sc")?,
                end: at("er", "ec")?,
                at: at("nr", "nc")?,
                children: Vec::new(),
            })
        })
        .collect()
}

/// The symbols `pos` is in, from the outermost.
pub fn around(buf: Buffer, pos: Pos) -> Result<Vec<Symbol>> {
    let (module, kind) = module()?;
    read(module.get::<Function>("around")?.call((buf.id(), pos.0, pos.1, kind))?)
}

/// Those beside the one of `depth` (0: the outermost) that `pos` is in.
pub fn beside(buf: Buffer, pos: Pos, depth: usize) -> Result<Vec<Symbol>> {
    let (module, kind) = module()?;
    read(module.get::<Function>("beside")?.call((buf.id(), pos.0, pos.1, kind, depth + 1))?)
}

/// All of them, not nested.
pub fn all(buf: Buffer) -> Result<Vec<Symbol>> {
    let (module, kind) = module()?;
    read(module.get::<Function>("all")?.call((buf.id(), kind))?)
}
