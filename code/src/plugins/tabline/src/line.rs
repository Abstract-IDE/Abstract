//! What the line says: file names that can be told apart, and what fits. No
//! Neovim here.

use std::collections::HashMap;
use std::fmt::Write;
use std::ops::Range;

use wp_ui::text::display_width;

pub const FILL: &str = "TabLineFill";
pub const TAB: &str = "TabLine";
pub const CURRENT_TAB: &str = "TabLineSel";
pub const CURRENT_WINDOW: &str = "TabLineCurrentWin";

/// The name of a buffer that has none.
const NO_NAME: &str = "[No Name]";

/// A tab or a window on the line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// What a click is about: the tab's number, the window's id.
    pub id: i64,
    pub text: String,
    pub current: bool,
}

impl Item {
    fn width(&self) -> usize {
        display_width(&self.text) as usize
    }
}

/// The parts of a buffer's name to choose from: its file name last.
fn parts(name: &str) -> Vec<&str> {
    // `term://dir//pid:command args`: the command is its name.
    let name = match name.strip_prefix("term://") {
        Some(term) => {
            let command = term.rsplit_once("//").map_or(term, |(_, c)| c);
            let command = command.split_once(':').map_or(command, |(_, c)| c);
            let command = command.split_whitespace().next().unwrap_or(command);
            return vec![command.rsplit('/').next().unwrap_or(command)];
        },
        None => name,
    };
    name.split('/').filter(|p| !p.is_empty()).collect()
}

/// A short name for each buffer name: its file name, with as many of its
/// directories as tell it from the others with that name.
pub fn short_names(names: &[String]) -> Vec<String> {
    let parts: Vec<Vec<&str>> = names.iter().map(|n| parts(n)).collect();
    let short = |i: usize, depth: usize| {
        let p = &parts[i];
        if p.is_empty() { NO_NAME.to_string() } else { p[p.len().saturating_sub(depth)..].join("/") }
    };
    let mut out: Vec<String> = (0..names.len()).map(|i| short(i, 1)).collect();
    let deepest = parts.iter().map(Vec::len).max().unwrap_or(0);
    for depth in 2..=deepest {
        let mut same: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, name) in out.iter().enumerate() {
            same.entry(name).or_default().push(i);
        }
        let again: Vec<usize> = same.into_values().filter(|s| s.len() > 1).flatten().collect();
        if again.is_empty() {
            break;
        }
        for i in again {
            out[i] = short(i, depth);
        }
    }
    out
}

/// `name` on one line and in `max` cells, its end cut off.
pub fn cut(name: &str, max: usize) -> String {
    let name: String = name.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    if display_width(&name) as usize <= max {
        return name;
    }
    let mut out = String::new();
    for c in name.chars() {
        out.push(c);
        if display_width(&out) as usize + 1 > max {
            out.pop();
            break;
        }
    }
    out + "…"
}

/// The items around the current one that fit in `room` cells, in turns to
/// its right and its left. `mark` is what it takes to say that some are left
/// out, on either side.
fn around(items: &[Item], room: usize, mark: usize) -> Range<usize> {
    let total: usize = items.iter().map(Item::width).sum();
    if total <= room || items.is_empty() {
        return 0..items.len();
    }
    let room = room.saturating_sub(2 * mark);
    let current = items.iter().position(|i| i.current).unwrap_or(0);
    let (mut from, mut to) = (current, current + 1);
    let mut used = items[current].width();
    loop {
        let mut grown = false;
        if let Some(next) = items.get(to).filter(|i| used + i.width() <= room) {
            used += next.width();
            to += 1;
            grown = true;
        }
        if from > 0 && used + items[from - 1].width() <= room {
            from -= 1;
            used += items[from].width();
            grown = true;
        }
        if !grown {
            return from..to;
        }
    }
}

/// `%` starts a format item: shown, it is doubled.
fn escape(text: &str) -> String {
    text.replace('%', "%%")
}

/// The line, in `columns` cells: `head` and the tabs on the left, the
/// windows on the right. The tabs go first: when it gets tight, it is
/// windows that are left out, then the tabs farthest from the current one.
pub fn render(head: &str, tabs: &[Item], windows: &[Item], columns: usize, click: &str) -> String {
    let mut out = String::with_capacity(512);
    let head = format!("{head} ");
    let room = columns.saturating_sub(display_width(&head) as usize);
    let _ = write!(out, "%#{TAB}#{}", escape(&head));

    let shown = around(tabs, room, 2);
    let mut used: usize = tabs[shown.clone()].iter().map(Item::width).sum();
    if shown.start > 0 {
        out.push_str("‹ ");
        used += 2;
    }
    for tab in &tabs[shown.clone()] {
        let group = if tab.current { CURRENT_TAB } else { TAB };
        let _ = write!(out, "%#{group}#%{}T{}%T", tab.id, escape(&tab.text));
    }
    let _ = write!(out, "%#{TAB}#");
    if shown.end < tabs.len() {
        out.push_str(" ›");
        used += 2;
    }
    let _ = write!(out, "%#{FILL}#%=");

    // At least a cell between the two sides.
    let room = room.saturating_sub(used + 1);
    let shown = around(windows, room, 0);
    let windows = &windows[shown];
    if windows.iter().map(Item::width).sum::<usize>() <= room {
        for window in windows {
            let group = if window.current { CURRENT_WINDOW } else { TAB };
            let _ = write!(out, "%#{group}#%{}@{click}@{}%X", window.id, escape(&window.text));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn short(names: &[&str]) -> Vec<String> {
        short_names(&names.iter().map(|n| n.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn names_that_are_the_same_get_directories() {
        assert_eq!(short(&["/a/b/lib.rs", "/a/c/lib.rs", "/a/b/main.rs"]), ["b/lib.rs", "c/lib.rs", "main.rs"]);
        assert_eq!(short(&["/x/one/src/lib.rs", "/x/two/src/lib.rs"]), ["one/src/lib.rs", "two/src/lib.rs"]);
        // One is at the root: it has no more directories to give.
        assert_eq!(short(&["/lib.rs", "/a/lib.rs"]), ["lib.rs", "a/lib.rs"]);
        // Nothing tells them apart; it ends all the same.
        assert_eq!(short(&["", "", "/a/x", "/a/x"]), ["[No Name]", "[No Name]", "a/x", "a/x"]);
    }

    #[test]
    fn names_that_are_no_path() {
        assert_eq!(short(&["term://~/code//4242:/usr/bin/fish -l", "oil:///home/me/"]), ["fish", "me"]);
        assert_eq!(short(&["term://~/code//4242:htop"]), ["htop"]);
    }

    #[test]
    fn long_names_are_cut() {
        assert_eq!(cut("short", 5), "short");
        assert_eq!(cut("longer", 5), "long…");
        assert_eq!(cut("日本語", 5), "日本…");
        assert_eq!(cut("日本語", 4), "日…");
        assert_eq!(cut("a\nb", 5), "a b");
    }

    fn items(n: usize, current: usize) -> Vec<Item> {
        (1..=n).map(|i| Item { id: i as i64, text: format!(" t{i} "), current: i == current }).collect()
    }

    /// What is seen of a line: without `%` items.
    fn seen(line: &str) -> String {
        let mut out = String::new();
        let mut rest = line;
        while let Some(at) = rest.find('%') {
            out.push_str(&rest[..at]);
            rest = &rest[at + 1..];
            let item = rest.trim_start_matches(|c: char| c.is_ascii_digit());
            let c = item.chars().next().unwrap();
            rest = &item[c.len_utf8()..];
            match c {
                '%' => out.push('%'),
                '=' => out.push('='),
                '#' | '@' => rest = rest.split_once(c).unwrap().1,
                _ => {},
            }
        }
        out + rest
    }

    #[test]
    fn all_of_it_when_there_is_room() {
        let line = render("2/3", &items(3, 2), &items(2, 1), 80, "f");
        assert_eq!(seen(&line), "2/3  t1  t2  t3 = t1  t2 ");
        assert!(line.contains("%#TabLineSel#%2T t2 %T"), "{line}");
        assert!(line.contains("%#TabLineCurrentWin#%1@f@ t1 %X"), "{line}");
    }

    #[test]
    fn windows_give_way_to_tabs() {
        let at = |columns| seen(&render("2/3", &items(3, 2), &items(2, 2), columns, "f"));
        // 4 of the head, 12 of tabs, 1 between, 8 of windows.
        assert_eq!(at(25), "2/3  t1  t2  t3 = t1  t2 ");
        assert_eq!(at(24), "2/3  t1  t2  t3 = t2 ");
        assert_eq!(at(20), "2/3  t1  t2  t3 =");
        assert_eq!(at(16), "2/3  t1  t2  t3 =");
    }

    #[test]
    fn the_current_tab_stays_in_sight() {
        let at = |current| seen(&render("x", &items(9, current), &[], 20, "f"));
        assert_eq!(at(1), "x  t1  t2  t3  ›=");
        assert_eq!(at(5), "x ‹  t4  t5  t6  ›=");
        assert_eq!(at(9), "x ‹  t7  t8  t9 =");
        // Not even room for that one: Neovim cuts the line.
        assert_eq!(seen(&render("x", &items(9, 5), &[], 3, "f")), "x ‹  t5  ›=");
    }

    #[test]
    fn a_percent_sign_is_text() {
        let tabs = [Item { id: 1, text: " 100% ".into(), current: true }];
        assert!(render("1/1", &tabs, &[], 80, "f").contains(" 100%% "));
    }
}
