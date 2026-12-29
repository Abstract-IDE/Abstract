//! `vim.notify`, `require("notifier")`, `:AbstractNotifier` and the
//! highlights.

use std::rc::Rc;

use mlua::{Function, Lua, Table, Value};
use wl_nvim::highlight::{self, Highlight};
use wl_nvim::lua::{self, Level as LogLevel};
use wl_nvim::{Augroup, Autocmd};
use wp_ui::nvim::{self, CommandOpts};
use wp_ui::view::{Order, set_order};

use crate::config::Config;
use crate::history::{HL_DATE, HL_TITLE, Key};
use crate::level::Level;
use crate::notifier::HL_PLAIN;
use crate::notifier::{self, Notification};
use crate::view;

/// Install `vim.notify`, `require("notifier")` and `:AbstractNotifier` with
/// `config`. ab-nui must already be initialised. Called again, the new
/// config replaces the old (the history stays).
pub fn setup(config: Config) {
    if let Err(e) = try_setup(config) {
        let _ = lua::notify_titled(&e.to_string(), LogLevel::Error, "Notifier");
    }
}

fn try_setup(config: Config) -> wp_ui::Result<()> {
    notifier::init(config);
    // Errors first, then the oldest: a new notification goes below the
    // ones already showing.
    set_order(Order::OldestFirst);
    highlights();
    let group = Augroup::create("ABSTRACT_NOTIFIER", true)?;
    Autocmd::new(["ColorScheme"]).group(group).create(|_| highlights())?;

    nvim::user_command(
        "AbstractNotifier",
        &CommandOpts {
            nargs: Some("1"),
            desc: Some("AbstractNotifier: history | dismiss".into()),
            choices: vec!["history".into(), "dismiss".into()],
            ..Default::default()
        },
        |args| match args.args.trim() {
            "history" => report(view::show_history()),
            "dismiss" => notifier::hide_all(),
            other => report(Err(wp_ui::Error::invalid(format!("unknown command \"{other}\"")))),
        },
    )?;
    crate::progress::setup()?;
    export_api()
}

/// Each level's group links to a diagnostic colour, unless something
/// defined it already.
fn highlights() {
    let links = Level::ALL.map(|l| (l.hl(), l.default_link()));
    for (name, to) in links.into_iter().chain([(HL_DATE, "Special"), (HL_TITLE, "Title"), (HL_PLAIN, "Comment")]) {
        let _ = highlight::set(name, &Highlight { default: true, ..Highlight::link(to) });
    }
}

/// `require("notifier")`, and `vim.notify` calling it.
fn export_api() -> wp_ui::Result<()> {
    let l = wp_ui::lua::lua()?;
    let api = l.create_table()?;

    let notify = l.create_function(|l, (msg, level, opts): (Value, Value, Value)| {
        // Options that aren't a table are ignored, as `vim.notify` does.
        let opts = match opts {
            Value::Table(t) => Some(t),
            _ => None,
        };
        let n = notification(msg, level, opts.as_ref());
        Ok(key_value(l, show(n)))
    })?;
    api.set("notify", notify.clone())?;
    api.set(
        "hide",
        l.create_function(|_, id: Value| {
            // An nvim-notify record: its id.
            let id = match id {
                Value::Table(t) => t.get::<Value>("id").unwrap_or(Value::Nil),
                v => v,
            };
            match key_of(&id) {
                Some(key) => notifier::hide(&key),
                None => notifier::hide_all(),
            }
            Ok(())
        })?,
    )?;
    api.set(
        "get_history",
        l.create_function(|l, ()| {
            let out = l.create_table()?;
            let records =
                notifier::with_state(|s| s.history.records().cloned().collect::<Vec<_>>()).unwrap_or_default();
            for (i, r) in records.into_iter().enumerate() {
                let t = l.create_table()?;
                t.set("id", key_value(l, Some(r.key)))?;
                t.set("level", r.level.name())?;
                t.set("title", r.title)?;
                t.set("icon", r.icon)?;
                t.set("msg", r.msg)?;
                t.set("added", r.added.timestamp())?;
                out.set(i + 1, t)?;
            }
            Ok(out)
        })?,
    )?;
    api.set(
        "history",
        l.create_function(|_, ()| {
            report(view::show_history());
            Ok(())
        })?,
    )?;

    let loaded: Table = l.globals().get::<Table>("package")?.get("loaded")?;
    loaded.set("notifier", api)?;
    l.globals().get::<Table>("vim")?.set("notify", notify)?;
    Ok(())
}

/// Show `n` now, or on the main loop when called from a fast event (a libuv
/// callback, where windows can't be made). Returns its id.
fn show(mut n: Notification) -> Option<Key> {
    // Its id from the start: a retry below replaces the same history record.
    let key = n.id.clone().or_else(notifier::next_key)?;
    n.id = Some(key.clone());
    let fast = lua::vim().and_then(|v| Ok(v.get::<Function>("in_fast_event")?.call::<bool>(())?)).unwrap_or(false);
    // From a fast event, or when windows can't be made right now (a text
    // lock): on the main loop.
    if fast || notifier::notify(n.clone()).is_err() {
        let _ = lua::schedule(move || show_or_retry(n));
    }
    Some(key)
}

fn show_or_retry(n: Notification) {
    if let Err(e) = notifier::notify(n.clone()) {
        wl_nvim::editor::err_writeln(&format!("{}: {} ({e})", n.title.unwrap_or_default(), n.msg));
    }
}

/// `vim.notify`'s arguments as a notification. The message may be a list
/// of lines; the level a number or a name; the options nvim-notify's and
/// more (`title`, `icon`, `timeout`, `id` or `replace`, `keep`, `history`).
fn notification(msg: Value, level: Value, opts: Option<&Table>) -> Notification {
    let msg = match msg {
        Value::String(s) => s.to_string_lossy(),
        Value::Table(t) => t.sequence_values::<String>().filter_map(Result::ok).collect::<Vec<_>>().join("\n"),
        Value::Nil => String::new(),
        other => other.to_string().unwrap_or_default(),
    };
    let level = match level {
        Value::Integer(n) => Level::from_number(n),
        Value::Number(n) => Level::from_number(n as i64),
        Value::String(s) => Level::from_name(&s.to_string_lossy()),
        _ => Level::Info,
    };
    let mut n = Notification { msg, level, ..Default::default() };
    let Some(o) = opts else { return n };
    n.title = o.get::<Option<String>>("title").ok().flatten().map(|t| t.replace('\n', " "));
    n.icon = o.get::<Option<String>>("icon").ok().flatten();
    match o.get::<Value>("timeout") {
        Ok(Value::Boolean(false)) => n.sticky = true,
        Ok(Value::Integer(0)) => n.sticky = true,
        Ok(Value::Integer(ms)) if ms > 0 => n.timeout_ms = Some(ms as u64),
        Ok(Value::Number(ms)) if ms > 0.0 => n.timeout_ms = Some(ms as u64),
        _ => {},
    }
    n.id = o.get::<Value>("id").ok().as_ref().and_then(key_of).or_else(|| match o.get::<Value>("replace") {
        Ok(Value::Table(t)) => t.get::<Value>("id").ok().as_ref().and_then(key_of),
        Ok(v) => key_of(&v),
        Err(_) => None,
    });
    if let Ok(Some(f)) = o.get::<Option<Function>>("keep") {
        n.keep = Some(Rc::new(move || f.call::<Value>(()).is_ok_and(|v| matches!(v, Value::Boolean(true)))));
    }
    n.no_history = matches!(o.get::<Value>("history"), Ok(Value::Boolean(false)))
        || matches!(o.get::<Value>("hide_from_history"), Ok(Value::Boolean(true)));
    n
}

fn key_of(v: &Value) -> Option<Key> {
    match v {
        Value::Integer(n) => Some(Key::Num(*n)),
        Value::Number(n) => Some(Key::Num(*n as i64)),
        Value::String(s) => Some(Key::Str(s.to_string_lossy())),
        _ => None,
    }
}

fn key_value(l: &Lua, key: Option<Key>) -> Value {
    match key {
        Some(Key::Num(n)) => Value::Integer(n),
        Some(Key::Str(s)) => l.create_string(s).map(Value::String).unwrap_or(Value::Nil),
        None => Value::Nil,
    }
}

/// Show an error from a callback, where there is no caller to return it to.
fn report(res: wp_ui::Result<()>) {
    if let Err(e) = res {
        let n = Notification {
            msg: e.to_string(),
            level: Level::Error,
            title: Some("Notifier".into()),
            ..Default::default()
        };
        if notifier::notify(n).is_err() {
            wl_nvim::editor::err_writeln(&format!("AbstractNotifier: {e}"));
        }
    }
}
