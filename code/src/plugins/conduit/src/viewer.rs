//! A float showing text: a value in full, the keys, a driver's commands.
//! `q` or `<Esc>` closes it, and so does leaving it.

use wp_ui::Result;
use wp_ui::geometry::Size;
use wp_ui::nvim::WindowOptions;
use wp_ui::text::{Line, display_width};
use wp_ui::widget::{Popup, PopupOptions};

/// Show `text` titled `title`, highlighted as `filetype` when given.
pub fn show(title: &str, text: &str, filetype: Option<&str>) -> Result<()> {
    let lines: Vec<Line> = text.lines().map(|l| Line::raw(l.to_owned())).collect();
    show_lines(title, lines, filetype)
}

/// Show `lines` titled `title`.
pub fn show_lines(title: &str, lines: Vec<Line>, filetype: Option<&str>) -> Result<()> {
    let (cols, rows) = editor_size();
    let widest = lines.iter().map(|l| l.width() as u32).max().unwrap_or(0).max(display_width(title) as u32 + 4);
    let width = (widest + 2).clamp(20, cols.saturating_sub(8).max(20));
    let height = (lines.len() as u32).clamp(1, rows.saturating_sub(6).max(3));
    let popup = Popup::new(PopupOptions {
        size: Size::cells(width, height),
        title: Some(format!(" {title} ").into()),
        close_on_leave: true,
        // Above the manager and its forms.
        zindex: 70,
        window: WindowOptions { wrap: Some(false), cursorline: Some(false), ..WindowOptions::bare() },
        ..Default::default()
    })?;
    let buf = popup.buffer();
    if let Some(ft) = filetype {
        buf.set_option("filetype", ft)?;
    }
    popup.open()?;
    popup.set_content(&lines)?;
    buf.set_option("modifiable", false)?;
    popup.on_close_key("q")?;
    popup.on_close_key("<Esc>")?;
    Ok(())
}

fn editor_size() -> (u32, u32) {
    let cols = wl_nvim::vimscript::eval::<i64>("&columns").unwrap_or(80).max(20) as u32;
    let rows = wl_nvim::vimscript::eval::<i64>("&lines").unwrap_or(24).max(10) as u32;
    (cols, rows)
}
