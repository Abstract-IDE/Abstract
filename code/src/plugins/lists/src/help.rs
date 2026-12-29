//! The keys of a list, in a popup.

use wl_nvim::Window;
use wp_ui::Result;
use wp_ui::geometry::Size;
use wp_ui::text::{Line, Span, display_width};
use wp_ui::theme::groups;
use wp_ui::widget::{Popup, PopupOptions};

pub fn show(title: &str, keys: &[(String, &str)]) -> Result<()> {
    let wide = keys.iter().map(|(k, _)| display_width(k)).max().unwrap_or(0) as usize;
    let line = |(lhs, desc): &(String, &str)| {
        let pad = " ".repeat(wide - display_width(lhs) as usize);
        Line::from_spans([Span::hl(format!(" {lhs}{pad}  "), groups::ACCENT), Span::raw(format!("{desc} "))])
    };
    let lines: Vec<Line> = keys.iter().map(line).collect();
    let popup = Popup::new(PopupOptions {
        title: Some(format!(" {title} ").into()),
        size: Size::fit_content(100, 40),
        locked: true,
        close_on_leave: true,
        ..Default::default()
    })?;
    let from = Window::current();
    popup.set_content(&lines)?;
    for lhs in ["q", "<Esc>", "?"] {
        let p = popup.clone();
        popup.on_key("n", lhs, move || {
            p.close();
            // Neovim itself never goes back to a quickfix window.
            let _ = from.focus();
        })?;
    }
    popup.open()
}
