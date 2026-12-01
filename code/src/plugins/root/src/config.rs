//! Options: `require("root").setup({ .. })`, stored in
//! `vim.g.abstract_root_opts`. Every field is optional; anything missing or
//! mistyped keeps its default.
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

use mlua::{Table, Value};
use wp_ui::{Result, lua};

use crate::detect::Scope;

const OPTS_VAR: &str = "abstract_root_opts";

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
    /// Save the user's options table (or `nil`).
    pub fn store(opts: Value) -> Result<()> {
        let g: Table = lua::vim()?.get("g")?;
        g.set(OPTS_VAR, opts)?;
        Ok(())
    }

    /// Load from `vim.g.abstract_root_opts`.
    pub fn load() -> Result<Self> {
        let g: Table = lua::vim()?.get("g")?;
        let mut c = Self::default();
        if let Value::Table(opts) = g.get::<Value>(OPTS_VAR)? {
            c.apply(&opts);
        }
        Ok(c)
    }

    fn apply(&mut self, t: &Table) {
        set_bool(t, "auto_cd", &mut self.auto_cd);
        set_bool(t, "notify", &mut self.notify);
        if let Some(s) = string(t, "scope").as_deref().and_then(Scope::parse) {
            self.scope = s;
        }
        match string(t, "cd").as_deref() {
            Some("global") => self.cd = Cd::Global,
            Some("tab") => self.cd = Cd::Tab,
            Some("window") => self.cd = Cd::Window,
            _ => {},
        }
        match string(t, "fallback").as_deref() {
            Some("keep") => self.fallback = Fallback::Keep,
            Some("file_dir") => self.fallback = Fallback::FileDir,
            _ => {},
        }
        if let Some(m) = table(t, "markers") {
            for (key, out) in
                [("explicit", &mut self.explicit), ("workspace", &mut self.workspace), ("package", &mut self.package)]
            {
                if let Some(list) = strings(&m, key) {
                    *out = list;
                }
            }
        }
        if let Some(list) = strings(t, "exclude") {
            self.exclude = list.iter().map(|d| expand(d)).collect();
        }
        if let Some(list) = strings(t, "ignore_filetypes") {
            self.ignore_filetypes = list;
        }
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

fn table(t: &Table, key: &str) -> Option<Table> {
    match t.get::<Value>(key) {
        Ok(Value::Table(t)) => Some(t),
        _ => None,
    }
}

fn string(t: &Table, key: &str) -> Option<String> {
    t.get::<Option<String>>(key).ok().flatten()
}

fn strings(t: &Table, key: &str) -> Option<Vec<String>> {
    table(t, key).map(|l| l.sequence_values::<String>().filter_map(|v| v.ok()).collect())
}

fn set_bool(t: &Table, key: &str, out: &mut bool) {
    if let Ok(Some(v)) = t.get::<Option<bool>>(key) {
        *out = v;
    }
}
