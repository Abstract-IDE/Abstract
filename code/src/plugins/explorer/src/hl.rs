//! Highlight groups. Each is set from its configured [`Style`]: the text
//! colour of the first of its groups that has one, else a fixed colour.

use wp_ui::theme::Highlight;
use wp_ui::{Result, theme};

use crate::config::{Highlights, Style};

pub const ROOT: &str = "AbstractExplorerRoot";
pub const DIRECTORY: &str = "AbstractExplorerDirectory";
pub const DIRECTORY_ICON: &str = "AbstractExplorerDirectoryIcon";
pub const FILE: &str = "AbstractExplorerFile";
pub const FILE_ICON: &str = "AbstractExplorerFileIcon";
pub const SYMLINK: &str = "AbstractExplorerSymlink";
pub const HIDDEN: &str = "AbstractExplorerHidden";
pub const INDENT: &str = "AbstractExplorerIndent";
pub const MODIFIED: &str = "AbstractExplorerModified";
pub const MATCH: &str = "AbstractExplorerMatch";
pub const FILTER_BORDER: &str = "AbstractExplorerFilterBorder";
/// The selected row (a background: linked, not styled).
pub const SELECTED: &str = "AbstractExplorerSelected";
pub const SOURCE: &str = "AbstractExplorerSource";
pub const SOURCE_ACTIVE: &str = "AbstractExplorerSourceActive";
pub const GIT_ADDED: &str = "AbstractExplorerGitAdded";
pub const GIT_MODIFIED: &str = "AbstractExplorerGitModified";
pub const GIT_DELETED: &str = "AbstractExplorerGitDeleted";
pub const GIT_RENAMED: &str = "AbstractExplorerGitRenamed";
pub const GIT_UNTRACKED: &str = "AbstractExplorerGitUntracked";
pub const GIT_IGNORED: &str = "AbstractExplorerGitIgnored";
pub const GIT_CONFLICT: &str = "AbstractExplorerGitConflict";
pub const GIT_STAGED: &str = "AbstractExplorerGitStaged";
pub const GIT_UNSTAGED: &str = "AbstractExplorerGitUnstaged";
pub const DIAG_ERROR: &str = "AbstractExplorerDiagnosticError";
pub const DIAG_WARN: &str = "AbstractExplorerDiagnosticWarn";
pub const DIAG_INFO: &str = "AbstractExplorerDiagnosticInfo";
pub const DIAG_HINT: &str = "AbstractExplorerDiagnosticHint";

/// (Re)define the groups; a colorscheme clears them. Each takes its look
/// from its [`Style`] (see [`Highlights`]).
pub fn define(styles: &Highlights) -> Result<()> {
    theme::link(SELECTED, "CursorLine")?;
    let names = styles.named();
    let groups = [
        ROOT,
        DIRECTORY,
        DIRECTORY_ICON,
        FILE,
        FILE_ICON,
        SYMLINK,
        HIDDEN,
        INDENT,
        MODIFIED,
        MATCH,
        FILTER_BORDER,
        SOURCE,
        SOURCE_ACTIVE,
        GIT_ADDED,
        GIT_MODIFIED,
        GIT_DELETED,
        GIT_RENAMED,
        GIT_UNTRACKED,
        GIT_IGNORED,
        GIT_CONFLICT,
        GIT_STAGED,
        GIT_UNSTAGED,
        DIAG_ERROR,
        DIAG_WARN,
        DIAG_INFO,
        DIAG_HINT,
    ];
    for (group, (_, style)) in groups.into_iter().zip(names) {
        theme::set_hl(group, &resolve(style))?;
    }
    Ok(())
}

/// The text colour of the first group in `from` that has one, else `fg`;
/// never a background.
fn resolve(style: &Style) -> Highlight {
    let found = style
        .from
        .iter()
        .filter_map(|g| wl_nvim::highlight::get(g, true).ok())
        .find(|h| h.fg.is_some() || h.ctermfg.is_some());
    match found {
        Some(h) => Highlight {
            fg: h.fg,
            ctermfg: h.ctermfg,
            bold: h.bold || style.bold,
            italic: h.italic || style.italic,
            underline: h.underline || style.underline,
            ..Default::default()
        },
        None => Highlight {
            fg: style.fg,
            bold: style.bold,
            italic: style.italic,
            underline: style.underline,
            ..Default::default()
        },
    }
}
