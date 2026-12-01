//! The status line's pieces, as `'statusline'` format text. Pure: everything
//! read from Neovim is gathered into a [`Line`] first, so this is all
//! testable without it.

use std::borrow::Cow;
use std::fmt::Write;

use crate::hl;

/// Everything one status line shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Line {
    /// `mode()`'s short name (`"n"`, `"i"`, `"V"`, `"\x16"`, `"no"`, ...).
    pub mode: String,
    /// The file name as shown (relative to the cwd, or to `~`), shortened.
    pub path: String,
    pub icon: Option<String>,
    pub filetype: String,
    pub modified: bool,
    pub readonly: bool,
    /// The file's size on disk, if it is a file.
    pub size: Option<u64>,
    /// `$VIRTUAL_ENV`'s name.
    pub venv: Option<String>,
    pub git: Option<Git>,
    /// grapple's status (`None`: grapple isn't loaded).
    pub grapple: Option<String>,
    pub lsp: Option<Lsp>,
    pub search: Option<Search>,
    /// Cursor line (1-based), line count, byte column (1-based).
    pub pos: (usize, usize, usize),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Git {
    pub head: String,
    pub added: i64,
    pub changed: i64,
    pub removed: i64,
}

/// The buffer's language servers and diagnostics.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Lsp {
    /// Client names, hidden ones already left out.
    pub clients: Vec<String>,
    pub errors: i64,
    pub warnings: i64,
    pub infos: i64,
    pub hints: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Search {
    pub pattern: String,
    pub current: i64,
    pub total: i64,
}

/// `%` is the format's escape: shown text must double it.
pub fn escape(text: &str) -> Cow<'_, str> {
    if text.contains('%') { Cow::Owned(text.replace('%', "%%")) } else { Cow::Borrowed(text) }
}

/// The mode as shown: upper-cased, control characters as `^X`.
pub fn mode_label(mode: &str) -> String {
    let mut out = String::with_capacity(mode.len() + 1);
    for c in mode.chars() {
        if c.is_ascii_control() {
            out.push('^');
            out.push(((c as u8) ^ 0x40) as char);
        } else {
            out.extend(c.to_uppercase());
        }
    }
    out
}

/// The highlight group for a mode.
pub fn mode_group(mode: &str) -> &'static str {
    match mode.chars().next() {
        Some('n') => hl::MODE_NORMAL,
        Some('i') => hl::MODE_INSERT,
        Some('R') => hl::MODE_REPLACE,
        Some('v' | 'V' | '\x16') => hl::MODE_VISUAL,
        _ => hl::MODE_OTHER,
    }
}

/// `fnamemodify(name, ":~:.")`: relative to `cwd` inside it, else with the
/// home directory as `~`.
pub fn relative_path<'a>(name: &'a str, cwd: &str, home: &str) -> Cow<'a, str> {
    let under = |dir: &str| {
        let dir = dir.trim_end_matches('/');
        (!dir.is_empty()).then(|| name.strip_prefix(dir)?.strip_prefix('/')).flatten()
    };
    if let Some(rest) = under(cwd).filter(|r| !r.is_empty()) {
        return Cow::Borrowed(rest);
    }
    match under(home) {
        Some(rest) => Cow::Owned(format!("~/{rest}")),
        None => Cow::Borrowed(name),
    }
}

/// `pathshorten()`: every directory to its first letter (leading `.` and
/// `~` kept with it), the file name whole.
pub fn pathshorten(path: &str) -> String {
    let mut parts = path.split('/').peekable();
    let mut out = String::with_capacity(path.len());
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            out.push_str(part);
            break;
        }
        let lead = part.len() - part.trim_start_matches(['.', '~']).len();
        out.push_str(&part[..lead]);
        if let Some(c) = part[lead..].chars().next() {
            out.push(c);
        }
        out.push('/');
    }
    out
}

/// `0B`, `512B`, `11.56K`, `3.20M`.
pub fn filesize(bytes: Option<u64>) -> String {
    match bytes.unwrap_or(0) {
        b if b < 1024 => format!("{b}B"),
        b if b < 1024 * 1024 => format!("{:.2}K", b as f64 / 1024.0),
        b => format!("{:.2}M", b as f64 / (1024.0 * 1024.0)),
    }
}

/// The last name in `$VIRTUAL_ENV`.
pub fn venv_name(path: &str) -> Option<&str> {
    path.rsplit('/').find(|p| !p.is_empty())
}

/// grapple's status, or nothing when it is just its icon (no tags).
pub fn grapple_display(status: &str) -> &str {
    if status.trim() == "\u{f06e2}" { "" } else { status }
}

fn group(out: &mut String, group: &str, text: &str) {
    let _ = write!(out, "%#{group}#{text}%*");
}

/// The whole line.
pub fn render(line: &Line) -> String {
    let mut out = String::with_capacity(256);

    // Left: mode, file, size, virtualenv, git, grapple.
    out.push(' ');
    group(&mut out, mode_group(&line.mode), &mode_label(&line.mode));
    out.push(' ');

    let lock = if line.readonly { "\u{1f512}" } else { "" };
    let path = escape(&line.path);
    match &line.icon {
        Some(icon) => {
            let text = format!("{lock}{path} {icon} {} ", escape(&line.filetype));
            group(&mut out, hl::FILENAME, &text);
        },
        None => {
            out.push_str(lock);
            out.push_str(&path);
        },
    }
    group(&mut out, hl::MODIFIED, if line.modified { "\u{25cf} " } else { "" });

    out.push(' ');
    group(&mut out, hl::FILESIZE, &format!("{} ", filesize(line.size)));

    if let Some(venv) = &line.venv {
        group(&mut out, hl::VENV, &format!("\u{e0a0}{}", escape(venv)));
    }

    if let Some(git) = line.git.as_ref().filter(|g| !g.head.is_empty()) {
        group(&mut out, hl::GIT, &format!("\u{e725} {}", escape(&git.head)));
        for (n, sign, hl) in
            [(git.added, '+', hl::GIT_ADDED), (git.changed, '~', hl::GIT_CHANGED), (git.removed, '-', hl::GIT_REMOVED)]
        {
            if n > 0 {
                group(&mut out, hl, &format!("{sign}{n}"));
            }
        }
    }

    if let Some(status) = &line.grapple {
        group(&mut out, hl::FILENAME, &format!(" {}", escape(grapple_display(status))));
    }

    // Middle: diagnostics and language servers.
    out.push_str("%=");
    if let Some(lsp) = line.lsp.as_ref().filter(|l| !l.clients.is_empty()) {
        for (n, icon, hl) in [
            (lsp.errors, '\u{f057}', hl::DIAG_ERROR),
            (lsp.warnings, '\u{f071}', hl::DIAG_WARN),
            (lsp.infos, '\u{f449}', hl::DIAG_INFO),
            (lsp.hints, '\u{f0eb}', hl::DIAG_HINT),
        ] {
            if n > 0 {
                group(&mut out, hl, &format!(" {icon} {n}"));
            }
        }
        out.push(' ');
        group(&mut out, hl::CLIENTS, &format!("\u{f085}  {}", escape(&lsp.clients.join("+"))));
    }

    // Right: search matches, position.
    out.push_str("%=");
    if let Some(s) = line.search.as_ref().filter(|s| s.total > 0) {
        group(&mut out, hl::SEARCH, &format!("{} {}/{}", escape(&s.pattern), s.current, s.total));
        out.push(' ');
    }
    let (row, count, col) = line.pos;
    let percent = (100 * row).div_ceil(count.max(1));
    group(&mut out, hl::BASE, &format!(" \u{2113}={percent:2}%%({count}) \u{2102}{col:2}"));

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_percent() {
        assert_eq!(escape("a%b"), "a%%b");
        assert!(matches!(escape("ab"), Cow::Borrowed(_)));
    }

    #[test]
    fn mode_labels() {
        assert_eq!(mode_label("n"), "N");
        assert_eq!(mode_label("niI"), "NII");
        assert_eq!(mode_label("\x16"), "^V");
        assert_eq!(mode_label("\x13"), "^S");
        assert_eq!(mode_group("\x16"), hl::MODE_VISUAL);
        assert_eq!(mode_group("no"), hl::MODE_NORMAL);
        assert_eq!(mode_group("c"), hl::MODE_OTHER);
        assert_eq!(mode_group("Rv"), hl::MODE_REPLACE);
    }

    #[test]
    fn paths_like_fnamemodify() {
        let home = "/home/u";
        assert_eq!(relative_path("/home/u/p/src/a.rs", "/home/u/p", home), "src/a.rs");
        assert_eq!(relative_path("/home/u/p/src/a.rs", "/home/u/p/", home), "src/a.rs");
        assert_eq!(relative_path("/home/u/q/a.rs", "/home/u/p", home), "~/q/a.rs");
        assert_eq!(relative_path("/etc/hosts", "/home/u/p", home), "/etc/hosts");
        // A sibling whose name starts like the cwd is not inside it.
        assert_eq!(relative_path("/home/u/pp/a.rs", "/home/u/p", home), "~/pp/a.rs");
        assert_eq!(relative_path("", "/home/u/p", home), "");
        assert_eq!(relative_path("term://x", "/", home), "term://x");
    }

    #[test]
    fn shortens_like_pathshorten() {
        assert_eq!(pathshorten("code/src/neovim/editor/src/plugins/lazy.rs"), "c/s/n/e/s/p/lazy.rs");
        assert_eq!(pathshorten("~/.config/nvim/init.lua"), "~/.c/n/init.lua");
        assert_eq!(pathshorten("/etc/hosts"), "/e/hosts");
        assert_eq!(pathshorten("a.rs"), "a.rs");
        assert_eq!(pathshorten("ünï/x"), "ü/x");
        assert_eq!(pathshorten(""), "");
    }

    #[test]
    fn sizes() {
        assert_eq!(filesize(None), "0B");
        assert_eq!(filesize(Some(512)), "512B");
        assert_eq!(filesize(Some(11_837)), "11.56K");
        assert_eq!(filesize(Some(3 * 1024 * 1024 + 210_000)), "3.20M");
    }

    #[test]
    fn venv_and_grapple() {
        assert_eq!(venv_name("/a/b/.venv"), Some(".venv"));
        assert_eq!(venv_name("/a/b/env/"), Some("env"));
        assert_eq!(grapple_display("\u{f06e2} "), "");
        assert_eq!(grapple_display("\u{f06e2}  [1] "), "\u{f06e2}  [1] ");
    }

    #[test]
    fn renders_the_screenshot_line() {
        let line = Line {
            mode: "n".into(),
            path: "c/s/n/e/s/p/lazy.rs".into(),
            icon: Some("R".into()),
            filetype: "rust".into(),
            size: Some(11_837),
            git: Some(Git { head: "rust-rewrite".into(), added: 1, ..Default::default() }),
            lsp: Some(Lsp { clients: vec!["rust-analyzer".into()], ..Default::default() }),
            pos: (141, 300, 41),
            ..Default::default()
        };
        let out = render(&line);
        assert!(out.starts_with(" %#AbstractlineModeNormal#N%* %#AbstractlineFilename#c/s/n/e/s/p/lazy.rs R rust %*"));
        assert!(out.contains("%#AbstractlineFilesize#11.56K %*"));
        assert!(out.contains("%#AbstractlineGit#\u{e725} rust-rewrite%*%#AbstractlineGitAdded#+1%*"));
        assert!(out.contains("%= %#AbstractlineLsprovidername#\u{f085}  rust-analyzer%*%="));
        assert!(out.ends_with("%#Abstractline# \u{2113}=47%%(300) \u{2102}41%*"));
    }

    #[test]
    fn hides_what_is_empty() {
        let out = render(&Line { mode: "i".into(), pos: (1, 1, 1), ..Default::default() });
        assert!(out.contains("AbstractlineModeInsert#I"));
        assert!(!out.contains("AbstractlineGit"));
        assert!(!out.contains("Lsprovidername"));
        assert!(!out.contains("AbstractlineSearch"));
        assert!(out.ends_with("\u{2113}=100%%(1) \u{2102} 1%*"));

        // Only hidden clients (null-ls): no LSP section at all.
        let lsp = Some(Lsp { clients: vec![], errors: 3, ..Default::default() });
        assert!(!render(&Line { lsp, ..Default::default() }).contains("DiagError"));
    }

    #[test]
    fn escapes_shown_text() {
        let line = Line {
            path: "100%.txt".into(),
            search: Some(Search { pattern: "a%d".into(), current: 2, total: 5 }),
            ..Default::default()
        };
        let out = render(&line);
        assert!(out.contains("100%%.txt"));
        assert!(out.contains("%#AbstractlineSearch#a%%d 2/5%* "));
    }
}
