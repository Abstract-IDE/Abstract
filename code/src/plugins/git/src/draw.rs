//! The signs, and their colours.

use std::ops::Range;

use wl_nvim::Buffer;
use wl_nvim::extmark::{Extmark, Namespace};
use wl_nvim::highlight::{self, Highlight};
use wp_ui::Result;

use crate::config::Config;
use crate::files::File;
use crate::hunks::{self, Sign};

const ADD: &str = "AbstractGitAdd";
const CHANGE: &str = "AbstractGitChange";
const DELETE: &str = "AbstractGitDelete";
const UNTRACKED: &str = "AbstractGitUntracked";
const STAGED_ADD: &str = "AbstractGitStagedAdd";
const STAGED_CHANGE: &str = "AbstractGitStagedChange";
const STAGED_DELETE: &str = "AbstractGitStagedDelete";
/// In the preview: lines put in and taken out, and what differs in them.
pub const ADDED_LINE: &str = "AbstractGitAddedLine";
pub const REMOVED_LINE: &str = "AbstractGitRemovedLine";
pub const ADDED_TEXT: &str = "AbstractGitAddedText";
pub const REMOVED_TEXT: &str = "AbstractGitRemovedText";
/// Who changed a line.
pub const BLAME: &str = "AbstractGitBlame";
pub const SHA: &str = "AbstractGitSha";
pub const AUTHOR: &str = "AbstractGitAuthor";
pub const DATE: &str = "AbstractGitDate";

fn namespace() -> Namespace {
    Namespace::create("abstract_git")
}

fn group(sign: Sign, staged: bool) -> &'static str {
    match (sign, staged) {
        (Sign::Add, false) => ADD,
        (Sign::Add, true) => STAGED_ADD,
        (Sign::Change | Sign::ChangeDelete, false) => CHANGE,
        (Sign::Change | Sign::ChangeDelete, true) => STAGED_CHANGE,
        (Sign::Delete | Sign::TopDelete, false) => DELETE,
        (Sign::Delete | Sign::TopDelete, true) => STAGED_DELETE,
        (Sign::Untracked, _) => UNTRACKED,
    }
}

pub fn clear(buf: Buffer) {
    let _ = buf.clear_namespace(namespace(), ..);
}

/// Draw `file`'s signs in `buf`.
pub fn signs(buf: Buffer, file: &File, config: &Config) -> Result<()> {
    clear(buf);
    let lines = buf.line_count()?;
    let mut signs: Vec<(Range<usize>, Sign, bool)> = Vec::new();
    if file.base.entry.is_none() {
        if config.untracked && file.text.len() > 0 {
            signs.push((0..lines, Sign::Untracked, false));
        }
    } else {
        signs.extend(file.hunks.iter().flat_map(hunks::signs).map(|(rows, sign)| (rows, sign, false)));
        if config.staged_signs && lines <= config.max_lines {
            signs.extend(staged(file));
        }
    }
    for (rows, sign, staged) in signs {
        let text = config.signs.text(sign);
        if text.is_empty() || rows.start >= lines {
            continue;
        }
        let mark = Extmark {
            // One mark for all of its lines.
            end_row: (rows.len() > 1).then(|| rows.end.min(lines) - 1),
            sign_text: Some(text.into()),
            sign_hl_group: Some(group(sign, staged).into()),
            priority: Some(config.priority),
            ..Default::default()
        };
        buf.set_extmark(namespace(), rows.start, 0, &mark)?;
    }
    Ok(())
}

/// The signs of what is staged, where nothing changed since.
fn staged(file: &File) -> Vec<(Range<usize>, Sign, bool)> {
    let mut out: Vec<(Range<usize>, Sign, bool)> = Vec::new();
    for (rows, sign) in file.base.staged.iter().flat_map(hunks::signs) {
        for row in rows.filter_map(|row| hunks::forth(&file.hunks, row)) {
            // Lines may be gone below this one since.
            if hunks::at(&file.hunks, row).is_some() {
                continue;
            }
            match out.last_mut() {
                Some((rows, last, _)) if *last == sign && rows.end == row => rows.end += 1,
                _ => out.push((row..row + 1, sign, true)),
            }
        }
    }
    out
}

/// (Re)define the groups; a colorscheme clears them.
pub fn define_highlights() -> Result<()> {
    let colour = |names: &[&str], other: u32| {
        let found = names.iter().filter_map(|n| highlight::get(n, true).ok()).find_map(|h| h.fg);
        found.unwrap_or(other)
    };
    let behind = ["Normal"].iter().find_map(|n| highlight::get(n, true).ok()?.bg);
    let faint = |fg: u32| match behind {
        Some(bg) => blend(fg, bg),
        None => blend(fg, 0),
    };
    let set = |name: &str, hl: Highlight| highlight::set(name, &Highlight { default: true, ..hl });
    for (name, staged, fg) in [
        (ADD, STAGED_ADD, colour(&["GitSignsAdd", "GitGutterAdd", "Added"], 0x5faf5f)),
        (CHANGE, STAGED_CHANGE, colour(&["GitSignsChange", "GitGutterChange", "Changed"], 0xd7af5f)),
        (DELETE, STAGED_DELETE, colour(&["GitSignsDelete", "GitGutterDelete", "Removed"], 0xff5900)),
    ] {
        set(name, Highlight::fg(fg))?;
        set(staged, Highlight::fg(faint(fg)))?;
    }
    for (name, to) in [
        (UNTRACKED, ADD),
        (ADDED_LINE, "DiffAdd"),
        (REMOVED_LINE, "DiffDelete"),
        (ADDED_TEXT, "DiffText"),
        (REMOVED_TEXT, "DiffText"),
        (BLAME, "NonText"),
        (SHA, "Identifier"),
        (AUTHOR, "Normal"),
        (DATE, "Comment"),
    ] {
        set(name, Highlight::link(to))?;
    }
    Ok(())
}

/// Halfway between two colours.
fn blend(a: u32, b: u32) -> u32 {
    [16, 8, 0].iter().fold(0, |out, shift| {
        let part = |c: u32| c >> shift & 0xff;
        out | ((part(a) + part(b)) / 2) << shift
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn halfway() {
        assert_eq!(super::blend(0xff8000, 0x000000), 0x7f4000);
        assert_eq!(super::blend(0x202020, 0x404040), 0x303030);
    }
}
