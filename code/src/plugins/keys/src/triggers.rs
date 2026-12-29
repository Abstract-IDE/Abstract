//! Where keys stop: a prefix is mapped, in each buffer, to reading the rest
//! ([`crate::session`]). In the buffer because only there is `<nowait>`
//! sure to win over the longer mappings.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

use wl_nvim::keymap::{self, KeymapInfo};
use wl_nvim::{Buffer, KeymapOpts, Mode, editor, lua};
use wp_ui::Result;

use crate::keys::split;
use crate::presets::PRESETS;
use crate::session::start;
use crate::setup::report;
use crate::spec::{describe, named};
use crate::tree::{Entry, Kind, List, triggers};

/// How our own mappings are told from others'.
const DESC: &str = "Shows the keys that can follow";

const MODES: [Mode; 5] = [Mode::Normal, Mode::Visual, Mode::Insert, Mode::CmdLine, Mode::Terminal];

const LISTS: &[(&str, &str, &str, List)] = &[
    ("nx", "\"", "Registers", List::Registers),
    ("ic", "<C-R>", "Registers", List::Registers),
    ("nxo", "'", "Marks (line)", List::Marks),
    ("nxo", "`", "Marks", List::Marks),
    ("nxo", "g'", "Marks (line), without a jump", List::Marks),
    ("nxo", "g`", "Marks, without a jump", List::Marks),
    ("n", "z=", "Spelling", List::Spelling),
];

thread_local! {
    /// The prefixes mapped in each buffer.
    static SET: RefCell<HashMap<(Buffer, &'static str), HashSet<String>>> = RefCell::default();
    static SOON: Cell<bool> = const { Cell::new(false) };
}

/// Everything that means something in a mode of a buffer.
pub fn entries(buf: Buffer, mode: Mode) -> Result<Vec<Entry>> {
    let mut out: Vec<Entry> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let (local, global) = (buf.keymaps(mode)?, keymap::list(mode)?);
    for (map, local) in local.into_iter().map(|m| (m, true)).chain(global.into_iter().map(|m| (m, false))) {
        let KeymapInfo { keys, rhs, desc, nowait, .. } = map;
        let internal = ["<Plug>", "<SNR>"].iter().any(|start| keys.starts_with(start));
        if internal || (local && desc.as_deref() == Some(DESC)) || !seen.insert(keys.clone()) {
            continue;
        }
        // Mapped to nothing: neither is what it hides.
        if rhs.as_deref() == Some("") {
            continue;
        }
        let desc = desc
            .or_else(|| preset(mode, &keys).map(Into::into))
            .unwrap_or_else(|| describe(rhs.as_deref().unwrap_or_default()));
        out.push(Entry::new(split(&keys), desc, Kind::Mapping { local, nowait: local && nowait }));
    }
    let name = mode.as_str();
    out.extend(named(name));
    if crate::config().presets {
        for (_, keys, desc, list) in LISTS.iter().filter(|(modes, ..)| modes.contains(name)) {
            if !seen.contains(*keys) {
                out.push(Entry::new(split(keys), *desc, Kind::List(*list)));
            }
        }
        for (keys, desc) in PRESETS.iter().filter(|(modes, _)| modes.contains(name)).flat_map(|(_, keys)| *keys) {
            if seen.contains(*keys) {
                continue;
            }
            out.push(match desc.strip_prefix('+') {
                Some(group) => Entry::new(split(keys), group, Kind::Group),
                None => Entry::new(split(keys), *desc, Kind::Builtin),
            });
        }
    }
    Ok(out)
}

/// What `keys` do in Neovim: what a mapping of them that doesn't say must do
/// too, in its own way.
fn preset(mode: Mode, keys: &str) -> Option<&'static str> {
    let of_mode = PRESETS.iter().filter(|(modes, _)| modes.contains(mode.as_str()));
    of_mode.flat_map(|(_, keys)| *keys).find(|(k, _)| *k == keys).map(|(_, desc)| *desc)
}

/// Bring the current buffer's up to date, soon.
pub fn refresh_soon() {
    if SOON.replace(true) {
        return;
    }
    let refresh = || {
        SOON.set(false);
        if !editor::exiting() {
            SET.with_borrow_mut(|set| set.retain(|(buf, _), _| buf.is_valid()));
            report(refresh(Buffer::current()));
        }
    };
    if lua::schedule(refresh).is_err() {
        SOON.set(false);
    }
}

fn refresh(buf: Buffer) -> Result<()> {
    if !buf.is_valid() || !buf.is_loaded() {
        return Ok(());
    }
    let ignored = crate::config().ignore_filetypes.contains(&buf.filetype()?);
    for mode in MODES {
        let typing = matches!(mode, Mode::Insert | Mode::CmdLine | Mode::Terminal);
        let entries = entries(buf, mode)?;
        let wanted: HashSet<String> =
            if ignored { HashSet::new() } else { triggers(&entries, typing).into_iter().collect() };
        let set = SET.with_borrow_mut(|set| set.remove(&(buf, mode.as_str())).unwrap_or_default());
        for gone in set.difference(&wanted) {
            // Mapped by another since: theirs.
            if !is_local(&entries, gone) {
                let _ = buf.del_keymap(mode, gone);
            }
        }
        for key in &wanted {
            // Of the buffer's mappings, the last made comes first: this one
            // has to be made again after a longer one.
            let longer = entries
                .iter()
                .any(|e| matches!(e.kind, Kind::Mapping { local: true, .. }) && e.keys.len() > 1 && e.keys[0] == *key);
            if set.contains(key) && !longer {
                continue;
            }
            if set.contains(key) {
                let _ = buf.del_keymap(mode, key);
            }
            let opts = KeymapOpts { nowait: true, silent: true, desc: Some(DESC.into()), ..Default::default() };
            let keys = vec![key.clone()];
            buf.set_keymap_fn(mode, key, &opts, move || report(start(mode, keys.clone())))?;
        }
        SET.with_borrow_mut(|all| all.insert((buf, mode.as_str()), wanted));
    }
    Ok(())
}

fn is_local(entries: &[Entry], key: &str) -> bool {
    let local = |e: &Entry| matches!(e.kind, Kind::Mapping { local: true, .. });
    entries.iter().any(|e| local(e) && e.keys.len() == 1 && e.keys[0] == key)
}
