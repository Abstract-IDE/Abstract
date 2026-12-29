//! Showing notifications: each one a toast (the same one again when it is
//! given the id of one still showing), and kept in the history.

use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::ManuallyDrop;
use std::rc::Rc;

use chrono::Local;
use wp_ui::geometry::editor_size;
use wp_ui::nvim::Border;
use wp_ui::view::{self, Corner, Keep, NotifyHandle, NotifyOptions, TextAlign};

use crate::config::Config;
use crate::history::{History, Key, Record};
use crate::level::Level;

/// The text of a [`Notification::plain`] one.
pub(crate) const HL_PLAIN: &str = "AbstractNotifierPlain";

/// A notification to show.
#[derive(Clone, Default)]
pub struct Notification {
    pub msg: String,
    pub level: Level,
    pub title: Option<String>,
    /// Instead of the level's icon.
    pub icon: Option<String>,
    /// How long it stays (ms), instead of the configured time.
    pub timeout_ms: Option<u64>,
    /// Stays until dismissed.
    pub sticky: bool,
    /// Show it in place of the notification with this id, if that one is
    /// still showing.
    pub id: Option<Key>,
    /// Stays past its timeout while this says so.
    pub keep: Option<Rc<dyn Fn() -> bool>>,
    /// Left out of the history.
    pub no_history: bool,
    /// Only its text, in the bottom-right corner: no border, title or icon.
    pub plain: bool,
}

pub(crate) struct State {
    pub config: Config,
    pub history: History,
    live: HashMap<Key, NotifyHandle>,
    next_id: i64,
}

thread_local! {
    // `ManuallyDrop`: nothing to tear down at thread exit (after Lua is gone).
    static STATE: ManuallyDrop<RefCell<Option<State>>> = const { ManuallyDrop::new(RefCell::new(None)) };
}

pub(crate) fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

/// Set up the state, or give it a new config (the history stays).
pub(crate) fn init(config: Config) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        match s.as_mut() {
            Some(state) => {
                state.history.set_cap(config.history_size);
                state.config = config;
            },
            None => {
                let history = History::new(config.history_size);
                *s = Some(State { config, history, live: HashMap::new(), next_id: 0 })
            },
        }
    });
}

/// Show `n` (when its level is shown) and keep it in the history. Returns
/// its id: the one it was given, or a new one.
pub fn notify(mut n: Notification) -> wp_ui::Result<Key> {
    // One line: it goes on a border (and on one history row).
    n.title = n.title.map(|t| t.replace(['\r', '\n'], " "));
    let Some((key, shown, opts, live)) = with_state(|s| {
        let key = n.id.clone().unwrap_or_else(|| {
            s.next_id += 1;
            Key::Num(s.next_id)
        });
        let icon = n.icon.clone().unwrap_or_else(|| s.config.icons.get(n.level).to_string());
        if !n.no_history {
            let title = n.title.clone().unwrap_or_default();
            let record = Record {
                key: key.clone(),
                level: n.level,
                title,
                icon: icon.clone(),
                msg: n.msg.clone(),
                added: Local::now(),
            };
            s.history.record(record);
        }
        s.live.retain(|_, h| h.is_alive());
        let shown = n.level >= s.config.level;
        (key.clone(), shown, toast_options(&n, &icon, &s.config), s.live.get(&key).copied())
    }) else {
        return Err(wp_ui::Error::invalid("notifier: setup() was not called"));
    };
    if !shown {
        return Ok(key);
    }
    // The same id as one still showing: that toast shows this now.
    if let Some(handle) = live
        && handle.update(n.msg.clone(), opts.clone())?
    {
        return Ok(key);
    }
    let handle = view::notify(n.msg, opts)?;
    let _ = with_state(|s| s.live.insert(key.clone(), handle));
    Ok(key)
}

/// A new id, for a notification shown later.
pub(crate) fn next_key() -> Option<Key> {
    with_state(|s| {
        s.next_id += 1;
        Key::Num(s.next_id)
    })
}

/// Dismiss the notification with this id, if it is showing.
pub fn hide(key: &Key) {
    if let Some(h) = with_state(|s| s.live.remove(key)).flatten() {
        h.dismiss();
    }
}

/// Whether the notification with this id is showing (or waits for room).
pub fn is_showing(key: &Key) -> bool {
    with_state(|s| s.live.get(key).is_some_and(|h| h.is_alive())).unwrap_or(false)
}

/// Dismiss every notification showing.
pub fn hide_all() {
    let handles: Vec<NotifyHandle> = with_state(|s| s.live.drain().map(|(_, h)| h).collect()).unwrap_or_default();
    for h in handles {
        h.dismiss();
    }
}

/// The toast for `n`: the icon and title on the top border, coloured by
/// level; as wide as its longest line within bounds; errors stacked first.
fn toast_options(n: &Notification, icon: &str, c: &Config) -> NotifyOptions {
    let title = format!("{} {}", icon.trim(), n.title.as_deref().unwrap_or("").trim()).trim().to_string();
    let (cols, lines) = editor_size().unwrap_or((80, 24));
    let level = match n.level {
        Level::Error => view::Level::Error,
        Level::Warn => view::Level::Warn,
        _ => view::Level::Info,
    };
    let in_cmdline = c.keep_in_cmdline;
    let theirs = n.keep.clone();
    let keep = (in_cmdline || theirs.is_some()).then(|| {
        Keep(Rc::new(move || {
            (in_cmdline && wl_nvim::vimscript::call::<i64>("getcmdpos", ()).unwrap_or(0) > 0)
                || theirs.as_ref().is_some_and(|k| k())
        }))
    });
    let options = NotifyOptions {
        title: Some(if title.is_empty() { n.level.name().to_string() } else { title }),
        level,
        timeout_ms: if n.sticky { None } else { Some(n.timeout_ms.unwrap_or(c.timeout_ms)) },
        width: c.min_width,
        hl: Some(n.level.hl().to_string()),
        max_width: Some(((cols as f64) * c.max_width.clamp(0.0, 1.0)) as u16),
        max_rows: Some((((lines as f64) * c.max_height.clamp(0.0, 1.0)) as u16).max(1)),
        more: c.more_format.clone(),
        padding: c.padding,
        keep,
        rank: n.level as i32,
        syntax: c.markdown.then(|| "markdown".to_string()),
        // A notification waiting for room isn't timed out unseen.
        timeout_from_shown: true,
        ..Default::default()
    };
    if !n.plain {
        return options;
    }
    NotifyOptions {
        corner: Corner::BottomRight,
        border: Border::None,
        align: TextAlign::Right,
        width: 1,
        text_hl: Some(HL_PLAIN.into()),
        syntax: None,
        ..options
    }
}
