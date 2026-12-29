//! Reading the tabs and windows, for [`line`] to lay out.

use std::cell::RefCell;
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};

use wl_nvim::{Buffer, TabPage, Window, option};

use crate::config::Config;
use crate::line::{self, Item};
use crate::names;
use crate::setup::config;

/// What a click on a window's name calls.
const CLICK: &str = "v:lua.require'tabline'.click";

thread_local! {
    /// The last window of each tab that shows a file: what the tab is
    /// called by while the cursor is in a float or a sidebar.
    static LAST: RefCell<HashMap<TabPage, Window>> = RefCell::default();
}

/// The tab line. Never fails: an expression that errors is switched off by
/// Neovim.
pub fn render() -> String {
    match catch_unwind(AssertUnwindSafe(try_render)) {
        Ok(Ok(line)) => line,
        Ok(Err(e)) => {
            tracing::warn!("tabline: {e}");
            String::new()
        },
        Err(_) => String::new(),
    }
}

/// A tab's windows that show a file, and the one it is called by.
struct Tab {
    tab: TabPage,
    windows: Vec<(Window, Buffer)>,
    main: Option<Buffer>,
}

fn read(tab: TabPage, config: &Config) -> wl_nvim::Result<Tab> {
    let mut windows = Vec::new();
    for win in tab.windows()? {
        let buf = win.buffer()?;
        if !win.is_float() && !config.ignore_filetypes.contains(&buf.option::<String>("filetype")?) {
            windows.push((win, buf));
        }
    }
    let shows = |win: Window| windows.iter().find(|(w, _)| *w == win).copied();
    let current = shows(tab.window()?);
    let last = || LAST.with(|l| l.borrow().get(&tab).copied()).and_then(shows);
    let main = current.or_else(last).or_else(|| windows.first().copied());
    if let Some((win, _)) = main {
        LAST.with(|l| l.borrow_mut().insert(tab, win));
    }
    Ok(Tab { tab, main: main.map(|(_, buf)| buf), windows })
}

fn try_render() -> wl_nvim::Result<String> {
    let config = config();
    LAST.with(|l| l.borrow_mut().retain(|tab, _| tab.is_valid()));
    names::save()?;

    let here = TabPage::current();
    let tabs = TabPage::list().into_iter().map(|t| read(t, &config)).collect::<wl_nvim::Result<Vec<_>>>()?;

    // Told apart from everything on the line, and only that.
    let mut bufs: Vec<Buffer> = tabs
        .iter()
        .flat_map(|t| t.main.into_iter().chain(t.windows.iter().filter(|_| t.tab == here).map(|(_, buf)| *buf)))
        .collect();
    bufs.sort();
    bufs.dedup();
    let paths = bufs.iter().map(|b| b.name()).collect::<wl_nvim::Result<Vec<_>>>()?;
    let short: HashMap<Buffer, String> = bufs
        .iter()
        .copied()
        .zip(line::short_names(&paths).iter().map(|n| line::cut(n, config.max_name)))
        .collect();
    let name = |buf: &Buffer| short.get(buf).cloned().unwrap_or_default();

    let labels = tabs
        .iter()
        .zip(1..)
        .map(|(t, id)| {
            let own = || t.tab.var::<String>(&config.name_var).ok().filter(|n| !n.is_empty());
            let text = match (names::given(t.tab).or_else(own), &t.main) {
                (Some(own), _) => line::cut(&own, config.max_name),
                (None, Some(buf)) if t.windows.len() > 1 => format!("{}[{}+]", name(buf), t.windows.len() - 1),
                (None, Some(buf)) => name(buf),
                // Nothing but a sidebar.
                (None, None) => "-".into(),
            };
            Item { id, text: format!(" {text} "), current: t.tab == here }
        })
        .collect::<Vec<_>>();
    let number = tabs.iter().position(|t| t.tab == here).map_or(0, |i| i + 1);

    // A buffer once, however many windows it is in.
    let mut windows: Vec<Item> = Vec::new();
    let mut listed: Vec<Buffer> = Vec::new();
    if let Some(tab) = tabs.iter().find(|t| t.tab == here) {
        for (win, buf) in &tab.windows {
            if listed.contains(buf) {
                continue;
            }
            listed.push(*buf);
            let icon = wp_ui::icons::file(&buf.name()?).map(|(icon, _)| format!("{icon} ")).unwrap_or_default();
            windows.push(Item { id: win.id(), text: format!(" {icon}{}", name(buf)), current: Some(*buf) == tab.main });
        }
    }

    let columns: i64 = option::get("columns")?;
    Ok(line::render(&format!("{number}/{}", tabs.len()), &labels, &windows, columns.max(0) as usize, CLICK))
}
