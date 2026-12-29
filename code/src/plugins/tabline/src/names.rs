//! Names given to tabs. They are kept by tab here, and by tab number in
//! `g:AbstractTabNames`, which a session saves (`globals` in
//! `'sessionoptions'`).

use std::cell::RefCell;
use std::collections::HashMap;

use wl_nvim::{TabPage, editor, vimscript};
use wp_ui::Result;
use wp_ui::geometry::{Position, Size};
use wp_ui::widget::{Input, InputOptions};

use crate::setup::report;

const SAVED: &str = "AbstractTabNames";

thread_local! {
    static NAMES: RefCell<HashMap<TabPage, String>> = RefCell::default();
}

/// The name given to `tab`.
pub fn given(tab: TabPage) -> Option<String> {
    NAMES.with(|n| n.borrow().get(&tab).cloned())
}

/// Name the current tab; `None` asks for it. An empty name takes it back:
/// the tab goes by its file again.
pub fn rename(name: Option<&str>) -> Result<()> {
    let tab = TabPage::current();
    if let Some(name) = name {
        return give(tab, name);
    }
    let input = Input::new(InputOptions {
        title: Some(" Name of the tab ".into()),
        width: Size::fit_content(30, 60),
        position: Position::Beside { row: 0, col: 0 },
        initial: given(tab).unwrap_or_default(),
        ..Default::default()
    })?;
    input.open(move |name| {
        if let Some(name) = name.filter(|_| tab.is_valid()) {
            report(give(tab, &name));
        }
    })
}

fn give(tab: TabPage, name: &str) -> Result<()> {
    let name = name.trim();
    NAMES.with(|n| match name {
        "" => n.borrow_mut().remove(&tab),
        _ => n.borrow_mut().insert(tab, name.into()),
    });
    save()?;
    Ok(vimscript::command("redrawtabline")?)
}

fn sourcing_session() -> bool {
    editor::var::<i64>("SessionLoad").is_ok_and(|v| v == 1)
}

/// Write the names down by tab number. Tabs move and close without telling,
/// so this is called whenever the line is drawn.
pub fn save() -> wl_nvim::Result<()> {
    if sourcing_session() {
        return Ok(());
    }
    let mut names: Vec<(u32, String)> = NAMES.with(|n| {
        let mut names = n.borrow_mut();
        names.retain(|tab, _| tab.is_valid());
        names.iter().filter_map(|(tab, name)| Some((tab.number().ok()?, name.clone()))).collect()
    });
    names.sort();
    let text = to_text(&names);
    let saved: Option<String> = editor::var(SAVED).ok();
    match (text.is_empty(), saved) {
        (true, None) => Ok(()),
        (true, Some(_)) => editor::del_var(SAVED),
        (false, Some(saved)) if saved == text => Ok(()),
        (false, _) => editor::set_var(SAVED, text),
    }
}

/// A session is about to be loaded: the names are those of the tabs it
/// closes. One without names wouldn't replace them.
pub fn clear() -> wl_nvim::Result<()> {
    NAMES.with(|n| n.borrow_mut().clear());
    if editor::var::<String>(SAVED).is_ok() { editor::del_var(SAVED) } else { Ok(()) }
}

/// Take the names a loaded session brought.
pub fn load() -> wl_nvim::Result<()> {
    let saved: String = editor::var(SAVED).unwrap_or_default();
    let tabs = TabPage::list();
    let names = from_text(&saved)
        .into_iter()
        .filter_map(|(number, name)| Some((*tabs.get(number.checked_sub(1)? as usize)?, name)))
        .collect();
    NAMES.with(|n| *n.borrow_mut() = names);
    vimscript::command("redrawtabline")
}

/// A line for each: `2 name`.
fn to_text(names: &[(u32, String)]) -> String {
    names.iter().map(|(number, name)| format!("{number} {name}")).collect::<Vec<_>>().join("\n")
}

fn from_text(text: &str) -> Vec<(u32, String)> {
    let named = |line: &str| {
        let (number, name) = line.split_once(' ')?;
        Some((number.parse().ok()?, name.to_string()))
    };
    text.lines().filter_map(named).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_read_as_written() {
        let names = vec![(1, "the api".to_string()), (12, "3 docs".to_string())];
        assert_eq!(from_text(&to_text(&names)), names);
        assert!(from_text("").is_empty());
        assert_eq!(from_text("what\nx y\n2 ok"), [(2, "ok".to_string())]);
    }
}
