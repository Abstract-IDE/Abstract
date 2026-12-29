//! The calls of the function under the cursor, both ways. One request leads
//! to the next: `calls.lua`.

use mlua::{Function, Table};
use wl_nvim::{Window, lua};
use wp_ui::Result;
use wp_winbar::Kind;

use crate::place::Place;

pub struct Call {
    pub name: String,
    pub kind: Kind,
    pub place: Place,
}

/// Those that call it (`incoming`) or that it calls, then `done`; with none
/// when nobody can tell.
pub fn ask(win: Window, incoming: bool, done: impl Fn(Vec<Call>) + 'static) -> Result<()> {
    let l = lua::lua();
    let run: Function = l.load(include_str!("calls.lua")).set_name("=lists/calls").eval()?;
    let done = l.create_function(move |_, list: Table| {
        done(list.sequence_values::<Table>().filter_map(|t| read(&t.ok()?).ok()).collect());
        Ok(())
    })?;
    Ok(run.call((win.id(), incoming, done))?)
}

fn read(t: &Table) -> mlua::Result<Call> {
    Ok(Call {
        name: t.get("name")?,
        kind: Kind::Lsp(t.get("kind")?),
        place: Place {
            file: t.get("file")?,
            buf: None,
            row: t.get("row")?,
            col: t.get("col")?,
            end: Some((t.get("end_row")?, t.get("end_col")?)),
            encoding: Some(t.get("encoding")?),
        },
    })
}
