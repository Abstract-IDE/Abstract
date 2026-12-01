//! The status line's highlight groups (abstract-line's names), drawn on
//! `StatusLine`'s background. A colorscheme clears them; [`define`] puts
//! them back.

use wl_nvim::highlight::{self, Highlight};

pub const BASE: &str = "Abstractline";
/// The mode, for the plain line of an excluded filetype.
pub const MODE: &str = "AbstractlineMode";
pub const MODE_NORMAL: &str = "AbstractlineModeNormal";
pub const MODE_INSERT: &str = "AbstractlineModeInsert";
pub const MODE_REPLACE: &str = "AbstractlineModeReplace";
pub const MODE_VISUAL: &str = "AbstractlineModeVisual";
pub const MODE_OTHER: &str = "AbstractlineModeOther";
pub const FILENAME: &str = "AbstractlineFilename";
pub const MODIFIED: &str = "AbstractlineFilemodify";
pub const FILESIZE: &str = "AbstractlineFilesize";
pub const VENV: &str = "AbstractlineVirtualEnv";
pub const GIT: &str = "AbstractlineGit";
pub const GIT_ADDED: &str = "AbstractlineGitAdded";
pub const GIT_CHANGED: &str = "AbstractlineGitChanged";
pub const GIT_REMOVED: &str = "AbstractlineGitRemoved";
pub const DIAG_ERROR: &str = "AbstractlineLSPDiagError";
pub const DIAG_WARN: &str = "AbstractlineLSPDiagWarn";
pub const DIAG_INFO: &str = "AbstractlineLSPDiagInfo";
pub const DIAG_HINT: &str = "AbstractlineLSPDiagHint";
pub const CLIENTS: &str = "AbstractlineLsprovidername";
pub const SEARCH: &str = "AbstractlineSearch";
/// The whole line in the editor's background: a hidden status line.
pub const HIDDEN: &str = "AbstractlineHidden";

/// Text colour of the plain parts.
const FG: u32 = 0x757575;

/// (Re)define every group.
pub fn define() -> wl_nvim::Result<()> {
    let bg = highlight::get("StatusLine", true)?.bg;
    let editor_bg = highlight::get("Normal", true)?.bg;
    let hl = |fg: u32, bold: bool, italic: bool| Highlight { fg: Some(fg), bg, bold, italic, ..Default::default() };

    let groups = [
        (BASE, hl(FG, false, false)),
        (MODE, hl(0x178c94, true, false)),
        (MODE_NORMAL, hl(0x178c94, true, false)),
        (MODE_INSERT, hl(0xfd4848, true, false)),
        (MODE_REPLACE, hl(0xfd4848, true, false)),
        (MODE_VISUAL, hl(0xd1d1d1, true, false)),
        (MODE_OTHER, hl(0xffaa00, true, false)),
        (FILENAME, hl(FG, false, true)),
        (MODIFIED, hl(0xff0000, false, false)),
        (FILESIZE, hl(FG, false, false)),
        (VENV, hl(0xb44200, true, false)),
        (GIT, hl(0x913500, true, false)),
        (GIT_ADDED, hl(0x3e682a, true, false)),
        (GIT_CHANGED, hl(0x913500, true, false)),
        (GIT_REMOVED, hl(0xbd1919, true, false)),
        (DIAG_ERROR, hl(0xa81818, false, false)),
        (DIAG_WARN, hl(0x5d5d00, false, false)),
        (DIAG_INFO, hl(0x812900, false, false)),
        (DIAG_HINT, hl(0x336481, false, false)),
        (CLIENTS, hl(FG, false, false)),
        (SEARCH, hl(0xabab18, false, false)),
        (HIDDEN, Highlight { fg: editor_bg, bg: editor_bg, ..Default::default() }),
    ];
    for (name, def) in &groups {
        highlight::set(name, def)?;
    }
    Ok(())
}
