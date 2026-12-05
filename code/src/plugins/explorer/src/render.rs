//! A row as a line of the window: indent guides, icon, name, and on the
//! right the modified mark, diagnostics and git status.

use wp_ui::text::{Line, Span, display_width};

use crate::config::Config;
use crate::git::{Change, Status};
use crate::hl;
use crate::model::{Kind, Row};

/// Diagnostic severity, as Neovim numbers it (1 is the worst).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error = 1,
    Warn = 2,
    Info = 3,
    Hint = 4,
}

impl Severity {
    pub fn from_nvim(n: i64) -> Option<Self> {
        match n {
            1 => Some(Severity::Error),
            2 => Some(Severity::Warn),
            3 => Some(Severity::Info),
            4 => Some(Severity::Hint),
            _ => None,
        }
    }
}

/// What a row shows besides its name.
#[derive(Clone, Debug, Default)]
pub struct Marks {
    /// A file's own status.
    pub git: Option<Status>,
    /// A directory: the most important change below it.
    pub git_below: Option<Change>,
    /// A file's lines added and removed (`+9 -1`), shown before its status.
    pub stats: Option<(u32, u32)>,
    pub modified: bool,
    pub diagnostic: Option<Severity>,
    /// Char indices of the name the filter matched.
    pub matched: Vec<usize>,
}

/// The line for `row`: its text, and the marks for the window's right edge.
/// `width` is the window's (what the root and a detail are shortened to).
/// `icon` gives a file's icon and its highlight group (or `None`).
/// Where `row`'s icon starts (cells): after the padding and the indent.
pub fn icon_column(row: &Row, config: &Config) -> usize {
    let mut left = Line::from_spans([Span::raw(" ".repeat(config.indent.padding))]);
    indent(&mut left, row, config);
    left.width() as usize
}

pub fn line(
    row: &Row,
    marks: &Marks,
    config: &Config,
    width: u16,
    icon: &dyn Fn(&str) -> Option<(String, String)>,
) -> (Line, Line) {
    let mut left = Line::from_spans([Span::raw(" ".repeat(config.indent.padding))]);
    indent(&mut left, row, config);

    let dimmed = row.hidden || marks.git.is_some_and(|s| s.change == Change::Ignored);
    let (glyph, glyph_hl) = match row.kind {
        Kind::Root => (config.icons.folder_open.clone(), hl::DIRECTORY_ICON.to_string()),
        Kind::Dir { open: true, empty: true } => (config.icons.folder_empty.clone(), hl::DIRECTORY_ICON.to_string()),
        Kind::Dir { open: true, .. } => (config.icons.folder_open.clone(), hl::DIRECTORY_ICON.to_string()),
        Kind::Dir { open: false, .. } => (config.icons.folder_closed.clone(), hl::DIRECTORY_ICON.to_string()),
        Kind::File => match config.icons.file_icons.then(|| icon(&row.name)).flatten() {
            Some((i, h)) if !h.is_empty() => (i, h),
            Some((i, _)) => (i, hl::FILE_ICON.to_string()),
            None => (config.icons.default_file.clone(), hl::FILE_ICON.to_string()),
        },
    };
    if !glyph.is_empty() {
        left.spans
            .push(Span::hl(format!("{glyph} "), if dimmed { hl::HIDDEN.to_string() } else { glyph_hl }));
    }

    // The root: as much of its path as fits, the end kept.
    let name = if row.kind == Kind::Root {
        let room = (width as usize).saturating_sub(display_width(&text(&left)) as usize + 1);
        truncate_start(&row.name, room)
    } else {
        row.name.clone()
    };

    // The name, coloured by kind, git status, or dimmed.
    let git_hl = |c: Change| change_hl(c);
    let name_hl = if dimmed {
        hl::HIDDEN
    } else if row.kind == Kind::Root {
        hl::ROOT
    } else if config.git_color_names
        && let Some(c) = marks.git.map(|s| s.change).or(marks.git_below)
    {
        git_hl(c)
    } else if row.link {
        hl::SYMLINK
    } else if row.is_dir() {
        hl::DIRECTORY
    } else {
        hl::FILE
    };
    push_name(&mut left, &name, name_hl, &marks.matched);

    // Right side: modified, diagnostics, git.
    let mut right = Line::empty();
    if marks.modified && !config.modified_symbol.is_empty() {
        right.spans.push(Span::hl(format!(" {}", config.modified_symbol), hl::MODIFIED));
    }
    if let Some(sev) = marks.diagnostic {
        let s = &config.diagnostic_symbols;
        let (sym, group) = match sev {
            Severity::Error => (&s.error, hl::DIAG_ERROR),
            Severity::Warn => (&s.warn, hl::DIAG_WARN),
            Severity::Info => (&s.info, hl::DIAG_INFO),
            Severity::Hint => (&s.hint, hl::DIAG_HINT),
        };
        if !sym.trim().is_empty() {
            right.spans.push(Span::hl(format!(" {}", sym.trim_end()), group));
        }
    }
    if config.git {
        git_symbols(&mut right, marks, config);
    }
    // Room after them for icons drawn wider than their cell.
    if !right.spans.is_empty() && config.marks_padding > 0 {
        right.spans.push(Span::raw(" ".repeat(config.marks_padding)));
    }

    // The detail (a directory) in what is left, its end kept.
    if let Some(d) = &row.detail {
        let used = display_width(&text(&left)) as usize + display_width(&text(&right)) as usize;
        let room = (width as usize).saturating_sub(used + 1);
        if room > 1 {
            left.spans.push(Span::hl(format!(" {}", truncate_start(d, room - 1)), hl::HIDDEN));
        }
    }

    // The marks go at the window's right edge (as right-aligned virtual
    // text, so scrolling sideways doesn't move them).
    (left, right)
}

/// `s` in at most `max` cells: its end replaced by `…` when it is longer.
pub fn truncate_end(s: &str, max: usize) -> String {
    if display_width(s) as usize <= max {
        return s.to_string();
    }
    let mut out = String::new();
    let mut used = 1; // the `…`
    for c in s.chars() {
        let w = display_width(&c.to_string()) as usize;
        if used + w > max {
            break;
        }
        used += w;
        out.push(c);
    }
    out.push('…');
    out
}

/// `s` in at most `max` cells: its start replaced by `…` when it is longer.
pub fn truncate_start(s: &str, max: usize) -> String {
    if display_width(s) as usize <= max {
        return s.to_string();
    }
    let mut kept: Vec<char> = Vec::new();
    let mut used = 1; // the `…`
    for c in s.chars().rev() {
        let w = display_width(&c.to_string()) as usize;
        if used + w > max {
            break;
        }
        used += w;
        kept.push(c);
    }
    std::iter::once('…').chain(kept.into_iter().rev()).collect()
}

fn text(line: &Line) -> String {
    line.spans.iter().map(|s| s.text.as_str()).collect()
}

/// The guides for each level down to the row.
fn indent(line: &mut Line, row: &Row, config: &Config) {
    let size = config.indent.size;
    if size == 0 || row.last.is_empty() {
        return;
    }
    let mut guide = String::new();
    let levels = row.last.len();
    for (level, &last) in row.last.iter().enumerate() {
        let own = level + 1 == levels;
        let mark = if !config.indent.markers {
            ""
        } else if own {
            if last { &config.indent.last_marker } else { &config.indent.marker }
        } else if last {
            ""
        } else {
            &config.indent.marker
        };
        let w = display_width(mark) as usize;
        guide.push_str(mark);
        guide.push_str(&" ".repeat(size.saturating_sub(w)));
    }
    line.spans.push(Span::hl(guide, hl::INDENT));
}

fn push_name(line: &mut Line, name: &str, group: &str, matched: &[usize]) {
    if matched.is_empty() {
        line.spans.push(Span::hl(name.to_string(), group));
        return;
    }
    for (i, c) in name.chars().enumerate() {
        let g = if matched.binary_search(&i).is_ok() { hl::MATCH } else { group };
        match line.spans.last_mut() {
            Some(last) if last.hl.as_deref() == Some(g) => last.text.push(c),
            _ => line.spans.push(Span::hl(c.to_string(), g)),
        }
    }
}

pub fn change_hl(c: Change) -> &'static str {
    match c {
        Change::Conflict => hl::GIT_CONFLICT,
        Change::Deleted => hl::GIT_DELETED,
        Change::Added => hl::GIT_ADDED,
        Change::Renamed => hl::GIT_RENAMED,
        Change::Modified => hl::GIT_MODIFIED,
        Change::Untracked => hl::GIT_UNTRACKED,
        Change::Ignored => hl::GIT_IGNORED,
    }
}

fn git_symbols(right: &mut Line, marks: &Marks, config: &Config) {
    let s = &config.git_symbols;
    let symbol = |c: Change| match c {
        Change::Conflict => &s.conflict,
        Change::Deleted => &s.deleted,
        Change::Added => &s.added,
        Change::Renamed => &s.renamed,
        Change::Modified => &s.modified,
        Change::Untracked => &s.untracked,
        Change::Ignored => &s.ignored,
    };
    let mut push = |sym: &str, group: &str| {
        if !sym.is_empty() {
            right.spans.push(Span::hl(format!(" {sym}"), group));
        }
    };
    if let Some((added, removed)) = marks.stats {
        if added > 0 {
            push(&format!("+{added}"), hl::GIT_ADDED);
        }
        if removed > 0 {
            push(&format!("-{removed}"), hl::GIT_DELETED);
        }
    }
    match (marks.git, marks.git_below) {
        (Some(st), _) => {
            push(symbol(st.change), change_hl(st.change));
            if st.unstaged {
                push(&s.unstaged, hl::GIT_UNSTAGED);
            } else if st.staged {
                push(&s.staged, hl::GIT_STAGED);
            }
        },
        // A directory: what changed below it (ignored ones say nothing).
        (None, Some(c)) if c != Change::Ignored => push(symbol(c), change_hl(c)),
        _ => {},
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn row(name: &str, kind: Kind, depth: usize, last: Vec<bool>) -> Row {
        Row {
            path: PathBuf::from(name),
            name: name.into(),
            kind,
            depth,
            last,
            link: false,
            hidden: false,
            detail: None,
        }
    }

    fn plain(l: &Line) -> String {
        l.spans.iter().map(|s| s.text.as_str()).collect::<String>().trim_end().to_string()
    }

    fn config() -> Config {
        let mut c = Config::default();
        c.icons.file_icons = false;
        c.icons.default_file = "f".into();
        c.icons.folder_closed = "D".into();
        c.icons.folder_open = "O".into();
        c
    }

    #[test]
    fn guides_follow_the_levels() {
        let c = config();
        let none = |_: &str| None;
        let m = Marks::default();
        assert_eq!(
            plain(&line(&row("src", Kind::Dir { open: true, empty: false }, 1, vec![false]), &m, &c, 40, &none).0),
            " │ O src"
        );
        assert_eq!(plain(&line(&row("a.rs", Kind::File, 2, vec![false, true]), &m, &c, 40, &none).0), " │ └ f a.rs");
        assert_eq!(plain(&line(&row("z.rs", Kind::File, 2, vec![true, true]), &m, &c, 40, &none).0), "   └ f z.rs");
    }

    #[test]
    fn long_roots_keep_their_end() {
        assert_eq!(truncate_start("/tmp/abc/proj", 20), "/tmp/abc/proj");
        assert_eq!(truncate_start("/tmp/abc/proj", 6), "…/proj");
    }

    #[test]
    fn marks_are_kept_apart_from_the_text() {
        let c = config();
        let none = |_: &str| None;
        let m = Marks {
            git: Some(Status { change: Change::Added, staged: true, unstaged: false }),
            modified: true,
            ..Default::default()
        };
        let (left, right) = line(&row("a.rs", Kind::File, 1, vec![true]), &m, &c, 30, &none);
        assert_eq!(plain(&left), " └ f a.rs");
        let marks: String = right.spans.iter().map(|s| s.text.as_str()).collect();
        assert!(marks.contains(&c.modified_symbol) && marks.trim_end().ends_with(&c.git_symbols.staged));
    }
}
