//! Neovim's own message UI, `vim._core.ui2`: turning it on, and taking its
//! place where messages are shown.
//!
//! It is private to Neovim (an experiment that is to become the default), so
//! everything used of it is here. A Neovim without it, or with another one,
//! keeps the message UI it has.

use std::cell::RefCell;
use std::mem::ManuallyDrop;

use mlua::{Function, MultiValue, Table, Value};
use wl_nvim::{Buffer, Window, lua, option};
use wp_ui::{Error, Result};

use crate::{cmdline, show};

/// Its modules, and the functions of theirs that were replaced.
#[derive(Clone)]
struct Ui {
    ui: Table,
    cmd: Table,
    msg: Table,
    msg_show: Function,
    cmdline_show: Function,
}

thread_local! {
    // `ManuallyDrop`: Lua is gone at thread exit.
    static UI: ManuallyDrop<RefCell<Option<Ui>>> = const { ManuallyDrop::new(RefCell::new(None)) };
}

fn ui() -> Option<Ui> {
    UI.with(|ui| ui.borrow().clone())
}

pub fn is_on() -> bool {
    UI.with(|ui| ui.borrow().is_some())
}

/// Whether there is a screen to draw on: without one Neovim prints.
pub fn has_screen() -> Result<bool> {
    let uis: Table = lua::vim_fn("api.nvim_list_uis")?.call(())?;
    Ok(!uis.is_empty())
}

/// Turn it on, once.
pub fn enable() -> Result<()> {
    if is_on() {
        return Ok(());
    }
    let require: Function = lua::lua().globals().get("require")?;
    let ui: Table = require.call("vim._core.ui2")?;
    let msg: Table = require.call("vim._core.ui2.messages")?;
    let cmd: Table = require.call("vim._core.ui2.cmdline")?;
    // What is used below: missing, nothing is changed.
    let (msg_show, cmdline_show) = (msg.get("msg_show")?, cmd.get("cmdline_show")?);
    let _: (Function, Function) = (msg.get("show_msg")?, msg.get("set_pos")?);
    let _: (Table, Table) = (ui.get("bufs")?, ui.get("wins")?);
    ui.get::<Function>("enable")?.call::<()>(lua::lua().create_table()?)?;

    let l = lua::lua();
    msg.set(
        "msg_show",
        l.create_function(|_, args: MultiValue| {
            if !show::on_message(&args) {
                show_as_neovim(args);
            }
            Ok(())
        })?,
    )?;
    cmd.set(
        "cmdline_show",
        l.create_function(|_, args: MultiValue| {
            // A prompt: what was said before it belongs above it.
            if integer(args.get(6)).is_some_and(|hl| hl >= 0) {
                show::release();
            }
            let Some(ui) = self::ui() else { return Ok(()) };
            ui.cmdline_show.call::<()>(args.clone())?;
            // Without its icon it is still a command line.
            let _ = cmdline::decorate(&args);
            Ok(())
        })?,
    )?;
    UI.with(|slot| *slot.borrow_mut() = Some(Ui { ui, cmd, msg, msg_show, cmdline_show }));
    Ok(())
}

pub fn integer(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Integer(n) => Some(*n),
        Value::Number(n) => Some(*n as i64),
        _ => None,
    }
}

/// Show a message (`msg_show`'s arguments) where Neovim would.
pub fn show_as_neovim(args: MultiValue) {
    if let Some(ui) = ui() {
        let _ = ui.msg_show.call::<()>(args);
    }
}

/// Whether Neovim is asking something on the command line.
pub fn at_prompt() -> bool {
    ui().is_some_and(|ui| ui.cmd.get("prompt").unwrap_or(false))
}

/// Show messages (each `msg_show`'s arguments) in the pager, and go there.
/// `more`: below what it shows.
pub fn page(messages: &[MultiValue], more: bool) -> Result<()> {
    let ui = ui().ok_or_else(|| Error::invalid("messages: not set up"))?;
    ui.ui.get::<Function>("check_targets")?.call::<()>(())?;
    let show: Function = ui.msg.get("show_msg")?;
    if !more {
        let pager = Buffer::from_id(ui.ui.get::<Table>("bufs")?.get("pager")?);
        pager.set_lines(.., &[] as &[&str])?;
    }
    for (i, args) in messages.iter().enumerate() {
        let arg = |n: usize| args.get(n).cloned().unwrap_or(Value::Nil);
        // The first goes on the empty line there is.
        let replace = if i == 0 && !more { Value::Boolean(true) } else { arg(2) };
        show.call::<()>(("pager", arg(0), arg(1), replace, arg(4), arg(5)))?;
    }
    ui.msg.get::<Function>("set_pos")?.call::<()>(("pager", true))?;
    Ok(())
}

/// The command line's buffer, window, and the row being typed on.
pub fn cmdline() -> Option<(Buffer, Window, usize)> {
    let ui = ui()?;
    let handle = |of: &str| ui.ui.get::<Table>(of).ok()?.get::<i64>("cmd").ok();
    let row = ui.cmd.get::<usize>("erow").ok()?;
    Some((Buffer::from_id(handle("bufs")?), Window::from_id(handle("wins")?), row))
}

/// Rows kept for the command line when it isn't used.
pub fn cmdheight() -> i64 {
    option::get("cmdheight").unwrap_or(1)
}
