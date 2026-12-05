//! Highlight groups. Each links to a standard group by default (`:hi
//! default link`), so a colorscheme or the user can restyle any of them.

use wp_ui::Result;
use wp_ui::theme::{self, Highlight};

// The results window.
pub const BORDER: &str = "ConduitBorder";
pub const HEADER: &str = "ConduitHeader";
pub const TYPE: &str = "ConduitType";
pub const NULL: &str = "ConduitNull";
pub const NUMBER: &str = "ConduitNumber";
pub const BOOLEAN: &str = "ConduitBoolean";
pub const STATEMENT: &str = "ConduitStatement";
pub const META: &str = "ConduitMeta";
pub const OK: &str = "ConduitOk";
pub const ERROR: &str = "ConduitError";
pub const NOTICE: &str = "ConduitNotice";
pub const RUNNING: &str = "ConduitRunning";
pub const CONNECTION: &str = "ConduitConnection";
/// The statement just run, flashed in its buffer.
pub const FLASH: &str = "ConduitFlash";
// Connection types (DBeaver's), wherever a connection shows.
pub const TYPE_DEVELOPMENT: &str = "ConduitTypeDevelopment";
pub const TYPE_TEST: &str = "ConduitTypeTest";
pub const TYPE_PRODUCTION: &str = "ConduitTypeProduction";
// The sidebar.
pub const TREE_CONNECTION: &str = "ConduitTreeConnection";
pub const TREE_FOLDER: &str = "ConduitTreeFolder";
pub const TREE_ICON: &str = "ConduitTreeIcon";
pub const TREE_DETAIL: &str = "ConduitTreeDetail";
pub const TREE_OPEN: &str = "ConduitTreeOpen";
pub const TREE_INDENT: &str = "ConduitTreeIndent";

const LINKS: &[(&str, &str)] = &[
    (BORDER, "FloatBorder"),
    (HEADER, "Title"),
    (TYPE, "Comment"),
    (NULL, "Comment"),
    (NUMBER, "Number"),
    (BOOLEAN, "Boolean"),
    (STATEMENT, "Statement"),
    (META, "Comment"),
    (OK, "DiagnosticOk"),
    (ERROR, "DiagnosticError"),
    (NOTICE, "DiagnosticWarn"),
    (RUNNING, "DiagnosticInfo"),
    (CONNECTION, "Directory"),
    (FLASH, "IncSearch"),
    (TYPE_DEVELOPMENT, "DiagnosticOk"),
    (TYPE_TEST, "DiagnosticWarn"),
    (TYPE_PRODUCTION, "DiagnosticError"),
    (TREE_CONNECTION, "Directory"),
    (TREE_FOLDER, "Directory"),
    (TREE_ICON, "Special"),
    (TREE_DETAIL, "Comment"),
    (TREE_OPEN, "DiagnosticOk"),
    (TREE_INDENT, "NonText"),
];

/// The group a connection of type `kind` shows in (`None` for no type).
pub fn of_type(kind: crate::config::ConnType) -> Option<&'static str> {
    use crate::config::ConnType;
    match kind {
        ConnType::None => None,
        ConnType::Development => Some(TYPE_DEVELOPMENT),
        ConnType::Test => Some(TYPE_TEST),
        ConnType::Production => Some(TYPE_PRODUCTION),
    }
}

/// Define the groups (again after a colorscheme cleared them).
pub fn define() -> Result<()> {
    for (group, to) in LINKS {
        theme::set_hl(group, &Highlight { link: Some((*to).to_owned()), default: true, ..Default::default() })?;
    }
    Ok(())
}
