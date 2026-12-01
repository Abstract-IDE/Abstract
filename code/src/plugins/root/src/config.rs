//! Options: [`Config`], given to [`crate::setup`]. From Lua,
//! `require("root").setup({ .. })` applies a table over the current one:
//! every field is optional; anything missing or mistyped keeps its value.
//!
//! ```lua
//! require("root").setup({
//!   auto_cd = true,           -- follow the current file's project
//!   scope = "repo",           -- "repo" | "workspace" | "package": which root wins
//!   cd = "global",            -- "global" (:cd) | "tab" (:tcd) | "window" (:lcd)
//!   fallback = "keep",        -- no project found: "keep" the cwd | "file_dir"
//!   markers = { explicit = {}, workspace = {}, package = {} },  -- added to the built-in ones
//!   exclude = { "/nix/store" },               -- files under these never move the cwd
//!   ignore_filetypes = { "gitcommit", "gitrebase" },
//!   notify = false,           -- say so when the cwd changes
//! })
//! ```

use mlua::Table;
use wl_utils::opts::{Opts, set};

use crate::detect::Scope;

/// Which `:cd` follows the project.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cd {
    Global,
    Tab,
    Window,
}

impl Cd {
    pub fn command(self) -> &'static str {
        match self {
            Cd::Global => "cd",
            Cd::Tab => "tcd",
            Cd::Window => "lcd",
        }
    }
}

/// What happens for a file in no project.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fallback {
    /// Leave the cwd where it is.
    Keep,
    /// Go to the file's directory.
    FileDir,
}

#[derive(Clone, Debug)]
pub struct Config {
    pub auto_cd: bool,
    pub scope: Scope,
    pub cd: Cd,
    pub fallback: Fallback,
    pub explicit: Vec<String>,
    pub workspace: Vec<String>,
    pub package: Vec<String>,
    /// Directories (absolute, `~` expanded) whose files never move the cwd.
    pub exclude: Vec<String>,
    pub ignore_filetypes: Vec<String>,
    pub notify: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            auto_cd: true,
            scope: Scope::Repo,
            cd: Cd::Global,
            fallback: Fallback::Keep,
            explicit: Vec::new(),
            workspace: Vec::new(),
            package: Vec::new(),
            exclude: Vec::new(),
            ignore_filetypes: vec!["gitcommit".into(), "gitrebase".into()],
            notify: false,
        }
    }
}

impl Config {
    /// Apply `require("root").setup({ .. })`'s table over this.
    pub fn apply(&mut self, t: &Table) {
        set(&mut self.auto_cd, t.bool("auto_cd"));
        set(&mut self.notify, t.bool("notify"));
        set(&mut self.scope, t.string("scope").as_deref().and_then(Scope::parse));
        set(
            &mut self.cd,
            match t.string("cd").as_deref() {
                Some("global") => Some(Cd::Global),
                Some("tab") => Some(Cd::Tab),
                Some("window") => Some(Cd::Window),
                _ => None,
            },
        );
        set(
            &mut self.fallback,
            match t.string("fallback").as_deref() {
                Some("keep") => Some(Fallback::Keep),
                Some("file_dir") => Some(Fallback::FileDir),
                _ => None,
            },
        );
        if let Some(m) = t.table("markers") {
            set(&mut self.explicit, m.words("explicit"));
            set(&mut self.workspace, m.words("workspace"));
            set(&mut self.package, m.words("package"));
        }
        if let Some(list) = t.words("exclude") {
            self.exclude = list.iter().map(|d| expand(d)).collect();
        }
        set(&mut self.ignore_filetypes, t.words("ignore_filetypes"));
    }

    /// Whether `path` is inside an excluded directory.
    pub fn excluded(&self, path: &std::path::Path) -> bool {
        self.exclude.iter().any(|dir| path.starts_with(dir))
    }
}

/// `~` and `$VARS` expanded, trailing `/` dropped.
fn expand(path: &str) -> String {
    let full: String = wl_nvim::vimscript::call("expand", (path.to_string(),)).unwrap_or_else(|_| path.to_string());
    match full.trim_end_matches('/') {
        "" => "/".into(),
        s => s.into(),
    }
}
