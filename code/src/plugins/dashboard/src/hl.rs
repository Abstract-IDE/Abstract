//! Highlight groups, linked by default so colorschemes and users can override.

use wp_ui::{Result, theme};

pub const HEADER: &str = "AbstractDashboardHeader";
pub const ICON: &str = "AbstractDashboardIcon";
pub const DESC: &str = "AbstractDashboardDesc";
pub const KEY: &str = "AbstractDashboardKey";
pub const FOOTER: &str = "AbstractDashboardFooter";
pub const SPECIAL: &str = "AbstractDashboardSpecial";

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
    Ok(())
}
