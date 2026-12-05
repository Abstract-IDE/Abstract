//! Highlight groups, linked by default so colorschemes and users can override.

use wp_ui::theme::Highlight;
use wp_ui::{Result, theme};

pub const HEADER: &str = "AbstractDashboardHeader";
pub const ICON: &str = "AbstractDashboardIcon";
pub const DESC: &str = "AbstractDashboardDesc";
pub const KEY: &str = "AbstractDashboardKey";
pub const FOOTER: &str = "AbstractDashboardFooter";
pub const SPECIAL: &str = "AbstractDashboardSpecial";
/// The cursor while the dashboard hides it: fully blended, which Neovim
/// draws as no cursor (`:h tui-cursor-shape`).
pub const HIDDEN_CURSOR: &str = "AbstractDashboardHiddenCursor";

/// (Re)define the links; a colorscheme clears them.
pub fn define() -> Result<()> {
    for (group, to) in [
        (HEADER, "Title"),
        (ICON, "Special"),
        (DESC, "Special"),
        (KEY, "Number"),
        (FOOTER, "Title"),
        (SPECIAL, "Special"),
    ] {
        theme::link(group, to)?;
    }
    theme::set_hl(HIDDEN_CURSOR, &Highlight { blend: Some(100), nocombine: true, ..Default::default() })
}
