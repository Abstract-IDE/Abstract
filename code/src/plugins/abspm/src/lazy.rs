//! When a lazy plugin loads: [`Lazy`], given to [`Spec::lazy`](crate::Spec::lazy)
//! (or `lazy = { … }` in a Lua spec).

use crate::spec::{Chunk, Lua};

/// A plugin's laziness and its triggers, in one place:
///
/// ```ignore
/// plugin("windwp/nvim-autopairs").lazy(Lazy::new().event(&["InsertEnter"]))
/// plugin("nvim-lua/plenary.nvim").lazy(true)   // lazy, no triggers: loads when required
/// ```
///
/// A lazy plugin also loads with a plugin that depends on it, and when its
/// Lua is `require`d.
#[derive(Clone, Debug)]
pub struct Lazy {
    pub(crate) enable: bool,
    pub(crate) events: Vec<String>,
    pub(crate) cmds: Vec<String>,
    pub(crate) fts: Vec<String>,
    /// (modes, lhs).
    pub(crate) keys: Vec<(String, String)>,
    pub(crate) key_specs: Option<Lua>,
    pub(crate) files: Vec<String>,
    pub(crate) lsp: Vec<String>,
    pub(crate) roots: Vec<String>,
}

impl Default for Lazy {
    fn default() -> Self {
        Self {
            enable: true,
            events: Vec::new(),
            cmds: Vec::new(),
            fts: Vec::new(),
            keys: Vec::new(),
            key_specs: None,
            files: Vec::new(),
            lsp: Vec::new(),
            roots: Vec::new(),
        }
    }
}

/// `true`: lazy with no triggers; `false`: loaded at startup.
impl From<bool> for Lazy {
    fn from(enable: bool) -> Self {
        Self { enable, ..Default::default() }
    }
}

fn owned(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

impl Lazy {
    /// Lazy, with the triggers added next.
    pub fn new() -> Self {
        Self::default()
    }

    /// `false` loads it at startup after all, keeping the triggers written.
    pub fn enable(mut self, enable: bool) -> Self {
        self.enable = enable;
        self
    }

    /// Load on these events. `"BufReadPost"`, `"BufEnter *.md"` (with a
    /// pattern), `"User Name"`, `"VeryLazy"` (once startup is over), or
    /// `"LazyFile"` (a file is read, created or written).
    pub fn event(mut self, events: &[&str]) -> Self {
        self.events.extend(owned(events));
        self
    }

    /// Load when one of these commands runs (or is completed).
    pub fn cmd(mut self, cmds: &[&str]) -> Self {
        self.cmds.extend(owned(cmds));
        self
    }

    /// Load for buffers of these filetypes.
    pub fn ft(mut self, fts: &[&str]) -> Self {
        self.fts.extend(owned(fts));
        self
    }

    /// Load when one of these keys is pressed in Normal mode; the keys are
    /// then replayed (the plugin is expected to map them).
    pub fn keys(self, keys: &[&str]) -> Self {
        self.keys_in("n", keys)
    }

    /// [`keys`](Self::keys) in these modes (`"nx"`, `"i"`, `"o"`, …).
    pub fn keys_in(mut self, modes: &str, keys: &[&str]) -> Self {
        self.keys.extend(keys.iter().map(|k| (modes.to_string(), k.to_string())));
        self
    }

    /// Mappings from a Lua list (which-key's format, see [`Chunk`]): listed
    /// (with their descriptions) from startup, mapped for real on load.
    pub fn key_list(mut self, keys: Chunk) -> Self {
        self.key_specs = Some(Lua::Chunk(keys));
        self
    }

    /// Load when a file matching one of these patterns is opened or created
    /// (`"*.rs"`, `"Cargo.toml"`).
    pub fn file(mut self, patterns: &[&str]) -> Self {
        self.files.extend(owned(patterns));
        self
    }

    /// Load when one of these language servers attaches (`"rust_analyzer"`).
    pub fn lsp(mut self, servers: &[&str]) -> Self {
        self.lsp.extend(owned(servers));
        self
    }

    /// Load when the cwd or the current file is in a project with one of
    /// these at its root (`"Cargo.toml"`, `".git"`).
    pub fn root(mut self, markers: &[&str]) -> Self {
        self.roots.extend(owned(markers));
        self
    }
}
