//! Highlight group helpers and the library's default groups.

use wl_nvim::highlight;
pub use wl_nvim::highlight::Highlight;

use crate::error::Result;

/// The highlight groups ab-nui's built-in widgets use. They link to standard
/// Neovim groups by default so they look right in any colorscheme; override
/// them with [`set_hl`] to restyle.
pub mod groups {
    pub const NORMAL: &str = "AbNuiNormal";
    pub const BORDER: &str = "AbNuiBorder";
    pub const TITLE: &str = "AbNuiTitle";
    pub const SELECTION: &str = "AbNuiSelection";
    pub const PROMPT: &str = "AbNuiPrompt";
    pub const MUTED: &str = "AbNuiMuted";
    pub const FIELD: &str = "AbNuiField";
    pub const FOCUS: &str = "AbNuiFocus";
    pub const SCROLLBAR: &str = "AbNuiScrollbar";
    pub const SCROLLBAR_THUMB: &str = "AbNuiScrollbarThumb";
    pub const HEADER: &str = "AbNuiHeader";
    pub const ACCENT: &str = "AbNuiAccent";
    pub const SUCCESS: &str = "AbNuiSuccess";
    pub const WARN: &str = "AbNuiWarn";
    pub const ERROR: &str = "AbNuiError";
    pub const INFO: &str = "AbNuiInfo";
    pub const TAB_ACTIVE: &str = "AbNuiTabActive";
    pub const TAB_INACTIVE: &str = "AbNuiTabInactive";
    pub const CURSOR: &str = "AbNuiCursor";
    /// The backdrop behind a modal surface, fading the editor (the editor's
    /// own background by default).
    pub const BACKDROP: &str = "AbNuiBackdrop";
    /// The highlighted line in a code view.
    pub const CODE_LINE: &str = "AbNuiCodeLine";
    /// Highlighted ranges (matches) in a code view.
    pub const CODE_MATCH: &str = "AbNuiCodeMatch";
    /// Placeholder text in an empty input.
    pub const PLACEHOLDER: &str = "AbNuiPlaceholder";
    /// Matched characters (e.g. of a search query) in list rows. On a
    /// selected row they are drawn inverted against the selection.
    pub const MATCH: &str = "AbNuiMatch";
}

/// How a derived group is made from the colorscheme's colours.
#[derive(Clone)]
enum Derived {
    Mix {
        fg_from: String,
        bg_from: String,
    },
    Inverse {
        group: String,
    },
    /// Matched text on a selection bar (see [`match_on`]).
    MatchOn {
        group: String,
    },
    /// A fixed text colour (e.g. a kitty image id).
    Fg(u32),
}

thread_local! {
    /// Every derived group, by name: defined on first use and defined again
    /// after `:colorscheme` (which clears all non-default groups).
    static DERIVED: std::cell::RefCell<std::collections::HashMap<String, Derived>> =
        std::cell::RefCell::new(Default::default());
}

fn derived(name: String, how: Derived) -> String {
    if DERIVED.with(|d| d.borrow().contains_key(&name)) {
        return name;
    }
    if define(&name, &how).is_ok() {
        DERIVED.with(|d| d.borrow_mut().insert(name.clone(), how));
    }
    name
}

/// A highlight group with `fg_from`'s text colour and style on `bg_from`'s
/// background — e.g. a match highlight that stays visible on a selected row.
/// Created on first use and kept in sync with colorscheme changes.
pub fn mix(fg_from: &str, bg_from: &str) -> String {
    let name = format!("AbNuiMix_{}_{}", sanitize(fg_from), sanitize(bg_from));
    derived(name, Derived::Mix { fg_from: fg_from.into(), bg_from: bg_from.into() })
}

/// `group`'s background with its text in the complementary colour (bold) —
/// e.g. a match standing out on a selected row without breaking the row's
/// background. Kept in sync with colorscheme changes.
pub fn inverse(group: &str) -> String {
    let name = format!("AbNuiInverse_{}", sanitize(group));
    derived(name, Derived::Inverse { group: group.into() })
}

/// Matched characters ([`groups::MATCH`]) on a selection bar drawn with
/// `group`. A bar that only sets a background (like `Visual`) keeps the
/// match's own colour on it; a bar with its own text colour (like
/// `PmenuSel`) gets the complementary colour instead ([`inverse`]), as the
/// match colour may clash with it.
pub fn match_on(group: &str) -> String {
    let name = format!("AbNuiMatchOn_{}", sanitize(group));
    derived(name, Derived::MatchOn { group: group.into() })
}

/// A group named `name` whose text colour is `rgb`, kept across colorscheme
/// changes until [`forget`].
pub fn fixed_fg(name: &str, rgb: u32) -> Result<()> {
    let how = Derived::Fg(rgb);
    define(name, &how)?;
    DERIVED.with(|d| d.borrow_mut().insert(name.to_string(), how));
    Ok(())
}

/// Stop keeping a group made by [`fixed_fg`] (it is cleared).
pub fn forget(name: &str) {
    if DERIVED.with(|d| d.borrow_mut().remove(name)).is_some() {
        let _ = set_hl(name, &Highlight::default());
    }
}

/// The colours a group really shows: links followed, `reverse` applied, and
/// what it leaves unset taken from the float background ([`groups::NORMAL`],
/// then `Normal`).
struct Colors {
    fg: Option<u32>,
    bg: Option<u32>,
    ctermfg: Option<u8>,
    ctermbg: Option<u8>,
    attrs: Highlight,
}

/// `group`'s definition with links followed.
fn get_hl(group: &str) -> Result<Highlight> {
    Ok(highlight::get(group, true)?)
}

fn colors(group: &str) -> Result<Colors> {
    let raw = get_hl(group)?;
    let (float, normal) = (get_hl(groups::NORMAL)?, get_hl("Normal")?);
    let mut fg = raw.fg.or(float.fg).or(normal.fg);
    let mut bg = raw.bg.or(float.bg).or(normal.bg);
    let (mut ctermfg, mut ctermbg) = (raw.ctermfg, raw.ctermbg);
    if raw.reverse {
        std::mem::swap(&mut fg, &mut bg);
        std::mem::swap(&mut ctermfg, &mut ctermbg);
    }
    Ok(Colors { fg, bg, ctermfg, ctermbg, attrs: raw })
}

/// Whether `group` draws its own text colour.
fn has_own_fg(group: &str) -> Result<bool> {
    let own = get_hl(group)?;
    Ok(own.fg.is_some() || own.reverse)
}

fn define(name: &str, how: &Derived) -> Result<()> {
    let out = match how {
        Derived::Mix { fg_from, bg_from } => {
            let (text, under) = (colors(fg_from)?, colors(bg_from)?);
            let a = &text.attrs;
            Highlight {
                bold: a.bold,
                italic: a.italic,
                underline: a.underline,
                undercurl: a.undercurl,
                strikethrough: a.strikethrough,
                sp: a.sp,
                // Without its own colour, the text keeps the background group's.
                fg: if has_own_fg(fg_from)? { text.fg } else { under.fg },
                ctermfg: text.ctermfg.or(under.ctermfg),
                bg: under.bg,
                ctermbg: under.ctermbg,
                ..Highlight::default()
            }
        },
        Derived::Inverse { group } => {
            let c = colors(group)?;
            Highlight {
                bg: c.bg,
                fg: c.bg.map(|bg| 0xFF_FFFF - (bg & 0xFF_FFFF)),
                // Terminal colours: keep the group's, the text just turns bold.
                ctermbg: c.ctermbg,
                ctermfg: c.ctermfg,
                bold: true,
                ..Highlight::default()
            }
        },
        Derived::Fg(rgb) => Highlight::fg(*rgb),
        Derived::MatchOn { group } => {
            let how = if has_own_fg(group)? {
                Derived::Inverse { group: group.clone() }
            } else {
                Derived::Mix { fg_from: groups::MATCH.into(), bg_from: group.clone() }
            };
            return define(name, &how);
        },
    };
    set_hl(name, &out)
}

fn sanitize(group: &str) -> String {
    group.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect()
}

/// Define (or override) a highlight group (`nvim_set_hl(0, name, ..)`).
pub fn set_hl(name: &str, hl: &Highlight) -> Result<()> {
    Ok(highlight::set(name, hl)?)
}

/// Link one highlight group to another (as a default, so user overrides win).
pub fn link(name: &str, to: &str) -> Result<()> {
    set_hl(name, &Highlight { default: true, ..Highlight::link(to) })
}

/// The modal backdrop: the editor's own background (unless something
/// defined the group already). Laid half see-through over the editor, it
/// fades the text there while the background keeps its colour, so a surface
/// in the colorscheme's float colours stands out with no hardcoded colour —
/// and no band where its border meets what is behind it.
fn define_backdrop() {
    let _ = link(groups::BACKDROP, "Normal");
}

fn redefine_all() {
    // Not a link, so `:colorscheme` clears it like the derived groups.
    define_backdrop();
    let all: Vec<(String, Derived)> =
        DERIVED.with(|d| d.borrow().iter().map(|(n, h)| (n.clone(), h.clone())).collect());
    for (name, how) in all {
        let _ = define(&name, &how);
    }
}

/// Install the default highlight groups. Safe to call repeatedly; the links are
/// registered with `default = true`, so user overrides win.
pub fn setup() -> Result<()> {
    link(groups::NORMAL, "NormalFloat")?;
    link(groups::BORDER, "FloatBorder")?;
    link(groups::TITLE, "FloatTitle")?;
    // The standard selection highlight: in most colorschemes a background
    // only, so text keeps its colours (icons, dim paths, matches) on it.
    link(groups::SELECTION, "Visual")?;
    link(groups::PROMPT, "Question")?;
    link(groups::MUTED, "Comment")?;
    link(groups::FIELD, "Pmenu")?;
    // A selection in a widget that isn't focused: quieter still.
    link(groups::FOCUS, "CursorLine")?;
    link(groups::SCROLLBAR, "PmenuSbar")?;
    link(groups::SCROLLBAR_THUMB, "PmenuThumb")?;
    link(groups::HEADER, "Title")?;
    link(groups::ACCENT, "Function")?;
    link(groups::SUCCESS, "DiagnosticOk")?;
    link(groups::WARN, "DiagnosticWarn")?;
    link(groups::ERROR, "DiagnosticError")?;
    link(groups::INFO, "DiagnosticInfo")?;
    link(groups::TAB_ACTIVE, "TabLineSel")?;
    link(groups::TAB_INACTIVE, "TabLine")?;
    link(groups::CURSOR, "Cursor")?;
    link(groups::CODE_LINE, "CursorLine")?;
    link(groups::CODE_MATCH, "Search")?;
    link(groups::PLACEHOLDER, "Comment")?;
    link(groups::MATCH, "Special")?;
    define_backdrop();
    // A colorscheme clears every group that isn't a default link: define
    // the derived ones again from the new colours (same names, so whatever
    // shows them updates).
    crate::nvim::autocmd(&["ColorScheme"], None, Some(crate::nvim::augroup("AbNuiTheme")?), |_| {
        redefine_all();
        // Again once every other `ColorScheme` handler has run: plugins
        // (an icon plugin…) restore the groups ours are made from there.
        let _ = crate::nvim::schedule(redefine_all);
    })?;
    Ok(())
}
