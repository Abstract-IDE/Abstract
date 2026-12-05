//! The history window: every notification so far, oldest at the top, the
//! cursor on the newest. `q` or `<Esc>` closes it; opening it again while
//! it is open closes it too.

use std::cell::RefCell;
use std::mem::ManuallyDrop;

use wp_ui::geometry::Size;
use wp_ui::nvim::WindowOptions;
use wp_ui::text::Line;
use wp_ui::widget::{Popup, PopupOptions};

use crate::history;
use crate::notifier::with_state;

thread_local! {
    // `ManuallyDrop`: not closed from a thread-exit destructor (after Lua is gone).
    static OPEN: ManuallyDrop<RefCell<Option<Popup>>> = const { ManuallyDrop::new(RefCell::new(None)) };
}

/// Open the history (or close it, when it is open).
pub fn show_history() -> wp_ui::Result<()> {
    if let Some(open) = OPEN.with(|o| o.borrow_mut().take()) {
        if open.is_open() {
            open.close();
            return Ok(());
        }
        open.close();
    }
    // Plain text: the records aren't one markdown document (a stray
    // backtick in one would pair with the next record's).
    let Some(mut rows) = with_state(|s| history::rows(s.history.records(), &s.config.date_format)) else {
        return Err(wp_ui::Error::invalid("notifier: setup() was not called"));
    };
    if rows.is_empty() {
        rows.push(Line::raw("No notifications yet"));
    }
    let popup = Popup::new(PopupOptions {
        size: Size::ratio(0.6, 0.6),
        title: Some(" Notification History ".into()),
        close_on_leave: true,
        window: WindowOptions { wrap: Some(false), ..WindowOptions::bare() },
        ..Default::default()
    })?;
    popup.open()?;
    // Not left open without its keys.
    let filled = popup
        .set_content(&rows)
        .and_then(|_| popup.on_close_key("q"))
        .and_then(|_| popup.on_close_key("<Esc>"));
    if let Err(e) = filled {
        popup.close();
        return Err(e);
    }
    let _ = popup.set_cursor(rows.len() as i64, 0);
    OPEN.with(|o| *o.borrow_mut() = Some(popup));
    Ok(())
}
