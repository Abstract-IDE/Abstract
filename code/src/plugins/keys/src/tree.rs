//! What keys lead to. No Neovim.

use std::cmp::Ordering;

use crate::keys::modified;

/// Keys that mean something, or are the start of others.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub keys: Vec<String>,
    pub desc: String,
    /// What it stands for, next to the description: a register's text.
    pub value: String,
    pub kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The user's or a plugin's. `nowait`: no longer mapping counts.
    Mapping { local: bool, nowait: bool },
    /// Neovim's own.
    Builtin,
    /// Only a name for the keys that start so.
    Group,
    /// Its next key is one of a list, made when it is needed.
    List(List),
    /// One of a list's.
    Item,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum List {
    Registers,
    Marks,
    Spelling,
}

impl Entry {
    pub fn new(keys: Vec<String>, desc: impl Into<String>, kind: Kind) -> Self {
        Self { keys, desc: desc.into(), value: String::new(), kind }
    }

    fn is_mapping(&self) -> bool {
        matches!(self.kind, Kind::Mapping { .. })
    }
}

/// What to do after some keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// Run the mapping of the first `.0` of them; the rest follow.
    Run(usize),
    /// Neovim's own keys, or nobody's.
    Type,
    /// More are to come. `or_run`: unless there is no more in time; they are
    /// a mapping too.
    Wait {
        or_run: bool,
    },
    List(List),
}

pub fn next(entries: &[Entry], keys: &[String]) -> Next {
    let longer = entries.iter().any(|e| e.keys.len() > keys.len() && e.keys.starts_with(keys));
    let mapping = |keys: &[String]| entries.iter().find(|e| e.is_mapping() && e.keys == keys);
    match mapping(keys) {
        Some(Entry { kind: Kind::Mapping { nowait: false, .. }, .. }) if longer => return Next::Wait { or_run: true },
        Some(_) => return Next::Run(keys.len()),
        None => {},
    }
    if longer {
        return Next::Wait { or_run: false };
    }
    let exact = |e: &&Entry| e.keys == keys;
    if let Some(Entry { kind: Kind::List(list), .. }) =
        entries.iter().filter(exact).find(|e| matches!(e.kind, Kind::List(_)))
    {
        return Next::List(*list);
    }
    // As Neovim does: the longest mapping they start with.
    let start = (1..keys.len()).rev().find(|&n| mapping(&keys[..n]).is_some());
    match start {
        Some(n) if !entries.iter().any(|e| exact(&e)) => Next::Run(n),
        _ => Next::Type,
    }
}

/// A line of the popup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// The next key; several where there is only one way on.
    pub keys: Vec<String>,
    pub desc: String,
    pub value: String,
    pub group: bool,
    local: bool,
    /// Its place in a list.
    order: usize,
}

/// What can come after `keys`, sorted; `local`: only the buffer's own.
pub fn rows(entries: &[Entry], keys: &[String], local: bool) -> Vec<Row> {
    let n = keys.len();
    let is_local = |e: &Entry| matches!(e.kind, Kind::Mapping { local: true, .. });
    let after: Vec<(usize, &Entry)> =
        entries.iter().enumerate().filter(|(_, e)| e.keys.len() > n && e.keys.starts_with(keys)).collect();
    let mut rows: Vec<Row> = Vec::new();
    for (i, first) in &after {
        let key = &first.keys[n];
        if rows.iter().any(|r| r.keys[0] == *key) {
            continue;
        }
        let same: Vec<&Entry> = after.iter().map(|(_, e)| *e).filter(|e| e.keys[n] == *key).collect();
        let leaves: Vec<&&Entry> = same.iter().filter(|e| e.kind != Kind::Group && (!local || is_local(e))).collect();
        // A name for keys there are none of.
        let Some(leaf) = leaves.first() else { continue };
        let order = if leaf.kind == Kind::Item { i + 1 } else { 0 };
        let row = |keys: &[String], desc: String, value: &str, group| Row {
            keys: keys.to_vec(),
            desc,
            value: value.into(),
            group,
            local: leaves.iter().all(|e| is_local(e)),
            order,
        };
        rows.push(if leaves.len() == 1 {
            row(&leaf.keys[n..], leaf.desc.clone(), &leaf.value, matches!(leaf.kind, Kind::List(_)))
        } else {
            let name = same.iter().find(|e| e.kind == Kind::Group && e.keys.len() == n + 1);
            let name = name.or_else(|| leaves.iter().copied().find(|e| e.keys.len() == n + 1)).map(|e| e.desc.clone());
            let name = name.filter(|n| !n.is_empty()).unwrap_or_else(|| format!("{} keys", leaves.len()));
            row(std::slice::from_ref(key), name, "", true)
        });
    }
    rows.sort_by(compare);
    rows
}

/// A buffer's own first, then lists in their order; keys before groups,
/// letters before signs, and those with a modifier last.
fn compare(a: &Row, b: &Row) -> Ordering {
    let place = |r: &Row| {
        let key = &r.keys[0];
        let alphanumeric = key.chars().all(char::is_alphanumeric);
        (!r.local, r.order, r.group, !alphanumeric, modified(key).is_some(), key.to_lowercase(), key.clone())
    };
    let (a, b) = (place(a), place(b));
    // `a` before `A`.
    a.0.cmp(&b.0)
        .then(a.1.cmp(&b.1))
        .then(a.2.cmp(&b.2))
        .then(a.3.cmp(&b.3))
        .then(a.4.cmp(&b.4))
        .then(a.5.cmp(&b.5))
        .then(b.6.cmp(&a.6))
}

/// The name of `keys` as a group.
pub fn name<'a>(entries: &'a [Entry], keys: &[String]) -> Option<&'a str> {
    let here = |group: bool| entries.iter().find(move |e| e.keys == keys && (e.kind == Kind::Group) == group);
    here(true).or_else(|| here(false)).map(|e| e.desc.as_str())
}

/// The first keys to stop at, to show what can come next. `typing`: a mode
/// where characters are typed.
pub fn triggers(entries: &[Entry], typing: bool) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for Entry { keys, kind, .. } in entries {
        let Some(key) = keys.first() else { continue };
        let waits = keys.len() > 1 || matches!(kind, Kind::List(_));
        if waits && *kind != Kind::Group && !out.contains(key) && is_safe(key, typing) && !is_mapped(entries, key) {
            out.push(key.clone());
        }
    }
    out
}

/// A mapping of its own is Neovim's to run.
fn is_mapped(entries: &[Entry], key: &String) -> bool {
    entries.iter().any(|e| e.is_mapping() && e.keys.len() == 1 && e.keys[0] == *key)
}

/// Whether nothing is lost when `key` waits: a letter does something alone,
/// but for `g`, `z` and `Z`.
fn is_safe(key: &str, typing: bool) -> bool {
    let mut chars = key.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => !typing && (!c.is_alphanumeric() || matches!(c, 'g' | 'z' | 'Z')),
        _ if typing => !matches!(key, "<Esc>" | "<Space>" | "<lt>" | "<Bar>" | "<Bslash>" | "<CR>" | "<Tab>" | "<BS>"),
        _ => key != "<Esc>",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::split;

    fn map(keys: &str) -> Entry {
        Entry::new(split(keys), keys, Kind::Mapping { local: false, nowait: false })
    }

    fn local(keys: &str, nowait: bool) -> Entry {
        Entry::new(split(keys), keys, Kind::Mapping { local: true, nowait })
    }

    fn builtin(keys: &str) -> Entry {
        Entry::new(split(keys), keys, Kind::Builtin)
    }

    fn group(keys: &str, name: &str) -> Entry {
        Entry::new(split(keys), name, Kind::Group)
    }

    fn after(entries: &[Entry], keys: &str) -> Next {
        next(entries, &split(keys))
    }

    #[test]
    fn keys_lead_to_a_mapping() {
        let entries = [map("<Space>ff"), map("gc"), map("gcc"), local("s", true), map("sa"), builtin("gg")];
        assert_eq!(after(&entries, "<Space>"), Next::Wait { or_run: false });
        assert_eq!(after(&entries, "<Space>ff"), Next::Run(3));
        assert_eq!(after(&entries, "gc"), Next::Wait { or_run: true });
        assert_eq!(after(&entries, "gcc"), Next::Run(3));
        // `gc` and a motion.
        assert_eq!(after(&entries, "gci"), Next::Run(2));
        assert_eq!(after(&entries, "s"), Next::Run(1));
        assert_eq!(after(&entries, "gg"), Next::Type);
        assert_eq!(after(&entries, "gQ"), Next::Type);
        assert_eq!(after(&entries, ""), Next::Wait { or_run: false });
    }

    #[test]
    fn a_list_is_asked_for_until_it_is_there() {
        let mut entries = vec![Entry::new(split("z="), "Spelling", Kind::List(List::Spelling))];
        assert_eq!(after(&entries, "z"), Next::Wait { or_run: false });
        assert_eq!(after(&entries, "z="), Next::List(List::Spelling));
        entries.push(Entry::new(split("z=1"), "word", Kind::Item));
        assert_eq!(after(&entries, "z="), Next::Wait { or_run: false });
        assert_eq!(after(&entries, "z=1"), Next::Type);
    }

    #[test]
    fn the_rows_after_a_prefix() {
        let entries = [
            map("<Space>wq"),
            map("<Space>B"),
            map("<Space>b"),
            map("<Space><M-x>"),
            map("<Space>?"),
            local("<Space>z", false),
            map("<Space>la"),
            map("<Space>lb"),
            group("<Space>l", "LSP"),
            group("<Space>x", "Nothing"),
            map("<Space>ka"),
            map("<Space>kb"),
        ];
        let list = |local| -> Vec<(String, String, bool)> {
            rows(&entries, &split("<Space>"), local)
                .into_iter()
                .map(|r| (r.keys.concat(), r.desc, r.group))
                .collect()
        };
        let row = |keys: &str, desc: &str, group| (keys.to_string(), desc.to_string(), group);
        assert_eq!(
            list(false),
            [
                row("z", "<Space>z", false),
                row("b", "<Space>b", false),
                row("B", "<Space>B", false),
                row("wq", "<Space>wq", false),
                row("?", "<Space>?", false),
                row("<M-x>", "<Space><M-x>", false),
                row("k", "2 keys", true),
                row("l", "LSP", true),
            ]
        );
        assert_eq!(list(true), [row("z", "<Space>z", false)]);
        assert_eq!(name(&entries, &split("<Space>l")), Some("LSP"));
    }

    #[test]
    fn lists_keep_their_order() {
        let item = |key: &str| Entry::new(split(key), key, Kind::Item);
        let rows = rows(&[item("'b"), item("'a"), item("'<lt>")], &split("'"), false);
        assert_eq!(rows.iter().map(|r| r.keys[0].as_str()).collect::<Vec<_>>(), ["b", "a", "<lt>"]);
    }

    #[test]
    fn where_to_stop() {
        let entries = [
            map("<Space>f"),
            map("gd"),
            map("ys"),
            map("<M-q>"),
            map("<M-q>x"),
            map(";f"),
            builtin("<C-W>s"),
            builtin("w"),
            group("<M-t>", "Terminal"),
            map("<Esc><Esc>"),
            Entry::new(split("\""), "Registers", Kind::List(List::Registers)),
        ];
        assert_eq!(triggers(&entries, false), ["<Space>", "g", ";", "<C-W>", "\""]);
        assert_eq!(triggers(&entries, true), ["<C-W>"]);
    }
}
