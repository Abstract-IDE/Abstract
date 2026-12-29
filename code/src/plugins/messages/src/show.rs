//! Messages as notifications: kept for a moment, so that those of one
//! command are shown as one.

use std::cell::{Cell, RefCell};
use std::mem::ManuallyDrop;

use mlua::{MultiValue, Table, Value};
use wl_nvim::lua;
use wp_notifier::{Level, Notification};
use wp_ui::Result;

use crate::route::{self, Class, Route, Text};
use crate::setup::{config, report};
use crate::{search, ui2};

struct Message {
    class: Class,
    text: Text,
    /// Out of a command that was typed.
    typed: bool,
    /// Says how far something is.
    progress: bool,
    /// Ended in failure (`:!cmd`).
    failed: bool,
    /// As Neovim sent it.
    args: MultiValue,
}

thread_local! {
    // `ManuallyDrop`: Lua is gone at thread exit.
    static WAITING: ManuallyDrop<RefCell<Vec<Message>>> = const { ManuallyDrop::new(RefCell::new(Vec::new())) };
    static SCHEDULED: Cell<bool> = const { Cell::new(false) };
    /// The last notification of plain messages, and of warnings.
    static LAST: RefCell<Vec<(Class, wp_notifier::Key)>> = const { RefCell::new(Vec::new()) };
    /// The last error, and how often in a row it came.
    static ERROR: RefCell<Option<(String, usize, wp_notifier::Key)>> = const { RefCell::new(None) };
}

fn is_true(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::Boolean(true)))
}

/// The text of `content`: `{ { attr, text, hl }, .. }`.
fn text(content: Option<&Value>) -> String {
    let Some(Value::Table(content)) = content else { return String::new() };
    let chunks = content.sequence_values::<Table>().filter_map(|c| c.ok()?.get::<mlua::String>(2).ok());
    chunks.map(|t| t.to_string_lossy()).collect()
}

fn string(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(s) => Some(s.to_string_lossy()),
        _ => None,
    }
}

/// A message, as `msg_show` gives it (kind, content, replace_last, history,
/// append, id, trigger). `false`: Neovim is to show it.
pub fn on_message(args: &MultiValue) -> bool {
    let kind = string(args.front()).unwrap_or_default();
    let id = string(args.get(5));
    let class = match route::route(&kind, id.as_deref(), ui2::at_prompt(), &config().skip) {
        Route::Notify(class) => class,
        Route::Drop => return true,
        Route::SearchCount => {
            if config().search_count {
                search::show(&text(args.get(1)));
            }
            return true;
        },
        Route::Neovim => {
            // The question's, or the ones before it.
            if kind == "confirm" {
                release();
            }
            return false;
        },
    };
    let append = is_true(args.get(4));
    // One with an id is in place of the last with it: a write says the file,
    // then again with what was written.
    let replace = is_true(args.get(2)) || matches!(class, Class::Progress(_)) && !append;
    let message = Message {
        text: Text { text: text(args.get(1)), append, replace },
        progress: kind == "progress",
        typed: string(args.get(6)).as_deref() == Some("typed_cmd"),
        failed: kind == "shell_ret",
        class,
        args: args.clone(),
    };
    WAITING.with(|w| w.borrow_mut().push(message));
    // Windows can't be made while Neovim handles a message.
    if !SCHEDULED.replace(true) && lua::schedule(show_waiting).is_err() {
        SCHEDULED.set(false);
        release();
    }
    true
}

fn take() -> Vec<Message> {
    WAITING.with(|w| w.take())
}

/// Give those waiting to Neovim to show: it is about to ask something, and
/// they belong to the question.
pub fn release() {
    for message in take() {
        ui2::show_as_neovim(message.args);
    }
}

fn show_waiting() {
    SCHEDULED.set(false);
    let mut waiting = take().into_iter().peekable();
    while let Some(first) = waiting.next() {
        let mut alike = vec![first];
        while let Some(next) = waiting.next_if(|m| m.class == alike[0].class || m.text.append) {
            alike.push(next);
        }
        report(show(alike));
    }
}

/// Show messages of one class.
fn show(messages: Vec<Message>) -> Result<()> {
    let text = route::join(messages.iter().map(|m| &m.text));
    if text.is_empty() {
        return Ok(());
    }
    let class = messages[0].class.clone();
    let typed = messages.iter().any(|m| m.typed) || class == Class::Shell;
    if class != Class::Error && typed && text.lines().count() > config().max_lines {
        let args: Vec<MultiValue> = messages.into_iter().map(|m| m.args).collect();
        return ui2::page(&args, false);
    }
    let progress = messages.iter().any(|m| m.progress);
    let failed = messages.iter().any(|m| m.failed);
    let (level, title) = match class {
        Class::Error => return show_error(text),
        Class::Warning => (Level::Warn, "Warning"),
        Class::Shell if failed => (Level::Error, "Shell"),
        Class::Shell => (Level::Info, "Shell"),
        Class::Progress(_) if progress => (Level::Info, "Progress"),
        Class::Progress(_) | Class::Info => (Level::Info, "Messages"),
    };
    let mut n = Notification { msg: text, level, title: Some(title.into()), ..Default::default() };
    if let Class::Progress(id) = &class {
        n.id = Some(wp_notifier::Key::Str(format!("message: {id}")));
        wp_notifier::notify(n)?;
        return Ok(());
    }
    // In place of the last of its kind, which is old news. The history has
    // both.
    let last = LAST.with_borrow_mut(|l| l.iter().position(|(c, _)| *c == class).map(|i| l.swap_remove(i).1));
    if let Some(last) = last {
        wp_notifier::hide(&last);
    }
    let key = wp_notifier::notify(n)?;
    LAST.with_borrow_mut(|l| l.push((class, key)));
    Ok(())
}

/// The same error again is counted, not piled up.
fn show_error(text: String) -> Result<()> {
    let again = ERROR.take().filter(|(last, ..)| *last == text);
    let (times, id) = again.map_or((1, None), |(_, times, key)| (times + 1, Some(key)));
    let title = if times > 1 { format!("Error ({times})") } else { "Error".into() };
    let n = Notification { msg: text.clone(), level: Level::Error, title: Some(title), id, ..Default::default() };
    let key = wp_notifier::notify(n)?;
    ERROR.set(Some((text, times, key)));
    Ok(())
}
