//! What a plugin is: where it comes from, which revision, when it loads, and
//! the Lua that configures it.
//!
//! Everything but the configuration is plain Rust data, known without running
//! any Lua. The configuration is a [`Chunk`]: a function producing Lua source,
//! called only when its plugin loads, so a plugin that never loads in a
//! session costs nothing beyond its entry in the table.
//!
//! ```ignore
//! plugin("saghen/blink.cmp")
//!     .version("1.*")
//!     .lazy(Lazy::new().event(&["InsertEnter", "CmdlineEnter"]))
//!     .config(chunk)
//! ```

use std::fmt;

use crate::lazy::Lazy;

/// Lua source the manager runs for a plugin, produced on demand.
///
/// A config chunk returns a table with any of `init` (a function, run before
/// the plugin's files), `opts` (a table, or a function of `(plugin, opts)`
/// returning one) and `config` (a function of `(plugin, opts)`, or `true`
/// to call `require(main).setup(opts)`). With `opts` and no `config`,
/// `require(main).setup(opts)` is called.
///
/// A keys chunk returns a list of `{ lhs, rhs?, mode = "n"|{...}, desc = ... }`
/// entries (which-key's format; entries with a `group` are skipped).
#[derive(Clone, Copy)]
pub struct Chunk {
    /// A name for messages, usually the file the Lua comes from.
    pub name: &'static str,
    /// Where the chunk is declared (`file!()`, `line!()`), for error reports.
    pub file: &'static str,
    pub line: u32,
    /// Produces the Lua source.
    pub code: fn() -> String,
}

impl fmt::Debug for Chunk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Chunk({} @ {}:{})", self.name, self.file, self.line)
    }
}

/// Lua the manager runs for a plugin: a [`Chunk`] declared in Rust, or a
/// piece of a Lua spec file (its `keys` list, its `cond` function).
#[derive(Clone, Debug)]
pub enum Lua {
    Chunk(Chunk),
    Text { name: String, code: String },
}

impl Lua {
    pub(crate) fn code(&self) -> String {
        match self {
            Lua::Chunk(c) => (c.code)(),
            Lua::Text { code, .. } => code.clone(),
        }
    }

    /// The chunk it came from, for error reports that point at the file.
    pub(crate) fn chunk(&self) -> Option<Chunk> {
        match self {
            Lua::Chunk(c) => Some(*c),
            Lua::Text { .. } => None,
        }
    }
}

/// Which revision of a plugin to follow.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Version {
    /// The remote's default branch.
    #[default]
    Default,
    Branch(String),
    Tag(String),
    Commit(String),
    /// The newest release whose tag fits a semver range: `"*"`, `"1.*"`,
    /// `"^6"`, `"~1.2"`, `">=1.0 <2"`, ...
    Range(String),
}

impl Version {
    /// How the lockfile records it: `default`, `branch:x`, `tag:v1`,
    /// `commit:abc`, or the range itself.
    pub fn follows(&self) -> String {
        match self {
            Version::Default => "default".into(),
            Version::Branch(b) => format!("branch:{b}"),
            Version::Tag(t) => format!("tag:{t}"),
            Version::Commit(c) => format!("commit:{c}"),
            Version::Range(r) => r.clone(),
        }
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Version::Default => f.write_str("default branch"),
            Version::Branch(b) => write!(f, "branch {b}"),
            Version::Tag(t) => write!(f, "tag {t}"),
            Version::Commit(c) => write!(f, "commit {}", short(c, 8)),
            Version::Range(r) => write!(f, "version {r}"),
        }
    }
}

/// What to run after a plugin is installed or updated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Build {
    /// A shell command, run in the plugin's directory, off the main thread.
    Shell(String),
    /// An Ex command (`":TSUpdate"`), run with the plugin loaded.
    Vim(String),
}

impl Build {
    /// lazy.nvim's convention: `":Cmd"` is an Ex command, anything else a
    /// shell command.
    pub fn parse(s: &str) -> Build {
        if s.starts_with(':') { Build::Vim(s.to_string()) } else { Build::Shell(s.to_string()) }
    }
}

/// Where a plugin's files come from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// A git remote.
    Git(String),
    /// A directory on disk, used as it is (never installed or updated).
    Dir(String),
}

/// One plugin.
#[derive(Clone, Debug)]
pub struct Spec {
    pub(crate) name: String,
    pub(crate) source: Source,
    pub(crate) version: Version,
    pub(crate) lazy: Option<bool>,
    pub(crate) priority: i32,
    pub(crate) events: Vec<String>,
    pub(crate) cmds: Vec<String>,
    pub(crate) fts: Vec<String>,
    /// (modes, lhs): `("n", "gc")`, `("nx", "S")`.
    pub(crate) keys: Vec<(String, String)>,
    pub(crate) files: Vec<String>,
    pub(crate) lsp: Vec<String>,
    pub(crate) roots: Vec<String>,
    pub(crate) when: Option<fn() -> bool>,
    /// A Lua condition (a spec file's `cond`), checked at startup.
    pub(crate) cond: Option<Lua>,
    pub(crate) key_specs: Option<Lua>,
    pub(crate) deps: Vec<String>,
    pub(crate) build: Option<Build>,
    pub(crate) config: Option<Chunk>,
    /// Where in `config`'s table this plugin's spec is: `[2]` is
    /// `dependencies[2]`, `[2, 1]` that one's `dependencies[1]`. Empty: the
    /// table itself.
    pub(crate) config_path: Vec<usize>,
    /// Dependencies declared in full here (`.dependency(plugin(…))`).
    pub(crate) dependencies: Vec<Spec>,
    /// Configuration in Rust, run when it loads (after its scripts).
    pub(crate) setup: Option<SetupFn>,
    pub(crate) main: Option<String>,
    pub(crate) enabled: bool,
    /// Declared inside another plugin's `dependencies`: like a plugin only
    /// named there, it loads with that plugin unless it says otherwise.
    pub(crate) nested: bool,
}

/// What a Rust [`setup`](Spec::setup) is told about its plugin.
#[derive(Clone, Copy, Debug)]
pub struct Loaded<'a> {
    pub name: &'a str,
    /// Where its files are.
    pub dir: &'a std::path::Path,
}

/// A plugin configured in Rust: called once it has loaded.
pub type SetupFn = fn(Loaded<'_>) -> Result<(), String>;

/// The default priority; eager plugins load highest first.
pub const DEFAULT_PRIORITY: i32 = 50;

/// A plugin from a git remote: `"owner/repo"` (GitHub) or a full URL.
pub fn plugin(repo: &str) -> Spec {
    Spec::new(name_of(repo), Source::Git(url_of(repo)))
}

/// A plugin in a local directory, used as it is.
pub fn local(name: &str, dir: impl Into<String>) -> Spec {
    Spec::new(name.to_string(), Source::Dir(dir.into()))
}

/// Hosts a source can name by prefix: `gitlab:owner/repo`.
const HOSTS: &[(&str, &str)] = &[
    ("github:", "https://github.com/"),
    ("gitlab:", "https://gitlab.com/"),
    ("codeberg:", "https://codeberg.org/"),
    ("sourcehut:", "https://git.sr.ht/"),
    ("srht:", "https://git.sr.ht/"),
    ("bitbucket:", "https://bitbucket.org/"),
];

/// The git URL of a source: `owner/repo` is GitHub's; `gitlab:owner/repo`,
/// `codeberg:owner/repo`, `sourcehut:~user/repo`, `bitbucket:owner/repo`
/// those hosts'; URLs (`https://…`, `ssh://…`, `file://…`) and `git@host:…`
/// are used as they are.
pub(crate) fn url_of(repo: &str) -> String {
    // Already something git understands: a URL, `user@host:path` (scp-like
    // SSH), or a local path.
    let scp = repo.split_once(':').is_some_and(|(head, _)| head.contains('@') && !head.contains('/'));
    if repo.contains("://") || scp || repo.starts_with(['/', '.']) {
        return repo.to_string();
    }
    if let Some(rest) = repo.strip_prefix("~/") {
        return std::env::var("HOME").map_or_else(|_| repo.to_string(), |home| format!("{home}/{rest}"));
    }
    let (base, path) = HOSTS
        .iter()
        .find_map(|(prefix, base)| repo.strip_prefix(prefix).map(|path| (*base, path)))
        .unwrap_or(("https://github.com/", repo));
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    // sourcehut serves no `.git` suffix.
    if base.contains("sr.ht") { format!("{base}{path}") } else { format!("{base}{path}.git") }
}

/// The directory name: the last path segment, without `.git`.
pub(crate) fn name_of(repo: &str) -> String {
    let base = repo.trim_end_matches('/').rsplit(['/', ':']).next().unwrap_or(repo);
    base.strip_suffix(".git").unwrap_or(base).to_string()
}

/// At most `n` characters of `s` (commit hashes for display): never
/// splits a character, whatever a hand-edited lockfile holds.
pub(crate) fn short(s: &str, n: usize) -> &str {
    s.char_indices().nth(n).map_or(s, |(i, _)| &s[..i])
}

pub(crate) fn owned(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

impl Spec {
    pub(crate) fn new(name: String, source: Source) -> Self {
        Self {
            name,
            source,
            version: Version::Default,
            lazy: None,
            priority: DEFAULT_PRIORITY,
            events: Vec::new(),
            cmds: Vec::new(),
            fts: Vec::new(),
            keys: Vec::new(),
            files: Vec::new(),
            lsp: Vec::new(),
            roots: Vec::new(),
            when: None,
            cond: None,
            key_specs: None,
            deps: Vec::new(),
            build: None,
            config: None,
            config_path: Vec::new(),
            dependencies: Vec::new(),
            setup: None,
            main: None,
            enabled: true,
            nested: false,
        }
    }

    /// Install it under another directory name.
    pub fn name(mut self, name: &str) -> Self {
        self.name = name.to_string();
        self
    }

    /// Follow this branch.
    pub fn branch(mut self, branch: &str) -> Self {
        self.version = Version::Branch(branch.into());
        self
    }

    /// Stay on this tag.
    pub fn tag(mut self, tag: &str) -> Self {
        self.version = Version::Tag(tag.into());
        self
    }

    /// Stay on this commit.
    pub fn commit(mut self, commit: &str) -> Self {
        self.version = Version::Commit(commit.into());
        self
    }

    /// Follow the newest release in a semver range (`"*"` for any release).
    pub fn version(mut self, range: &str) -> Self {
        self.version = Version::Range(range.into());
        self
    }

    /// Load on demand: `true`, or a [`Lazy`] with its triggers
    /// (`Lazy::new().event(&["InsertEnter"]).ft(&["lua"])`). A lazy plugin
    /// also loads with a plugin that depends on it, and when its Lua is
    /// `require`d. Without it a plugin loads at startup.
    pub fn lazy(mut self, lazy: impl Into<Lazy>) -> Self {
        let l: Lazy = lazy.into();
        self.lazy = Some(l.enable);
        self.events.extend(l.events);
        self.cmds.extend(l.cmds);
        self.fts.extend(l.fts);
        self.keys.extend(l.keys);
        if l.key_specs.is_some() {
            self.key_specs = l.key_specs;
        }
        self.files.extend(l.files);
        self.lsp.extend(l.lsp);
        self.roots.extend(l.roots);
        self
    }

    /// Startup order among eager plugins: higher first (default 50).
    pub fn priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }

    /// Use the plugin only if `cond` holds when Neovim starts (it is checked
    /// once, at startup): `.when(|| abspm::executable("cargo"))`. Otherwise
    /// it is left out as if disabled (still kept on disk).
    pub fn when(mut self, cond: fn() -> bool) -> Self {
        self.when = Some(cond);
        self
    }

    /// Plugins loaded before this one: names, or `"owner/repo"` (a plugin
    /// not declared on its own is added, loading with this one).
    pub fn deps(mut self, deps: &[&str]) -> Self {
        self.deps.extend(owned(deps));
        self
    }

    /// A dependency declared in full, like a nested spec in lazy.nvim's
    /// `dependencies`: it loads with this plugin unless it says otherwise.
    pub fn dependency(mut self, dep: Spec) -> Self {
        self.deps.push(dep.name.clone());
        self.dependencies.push(Spec { nested: true, ..dep });
        self
    }

    pub fn build(mut self, build: Build) -> Self {
        self.build = Some(build);
        self
    }

    /// The Lua that configures it, run when it loads.
    pub fn config(mut self, config: Chunk) -> Self {
        self.config = Some(config);
        self
    }

    /// Configure it in Rust, once it has loaded (its scripts sourced; after
    /// a Lua `config` if it has both):
    ///
    /// ```ignore
    /// plugin("nvim-mini/mini.icons").setup(|_| {
    ///     let lua = wl_nvim::lua::lua();
    ///     lua.load("require('mini.icons').setup({ style = 'glyph' })").exec().map_err(|e| e.to_string())
    /// })
    /// ```
    pub fn setup(mut self, setup: SetupFn) -> Self {
        self.setup = Some(setup);
        self
    }

    /// The module `opts` are handed to (`require(main).setup(opts)`), when
    /// it isn't found from the plugin's name.
    pub fn main(mut self, module: &str) -> Self {
        self.main = Some(module.into());
        self
    }

    /// Leave it out entirely (not installed, not loaded).
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn get_name(&self) -> &str {
        &self.name
    }

    pub fn source(&self) -> &Source {
        &self.source
    }

    pub fn get_version(&self) -> &Version {
        &self.version
    }

    pub(crate) fn has_triggers(&self) -> bool {
        !self.events.is_empty()
            || !self.cmds.is_empty()
            || !self.fts.is_empty()
            || !self.keys.is_empty()
            || self.key_specs.is_some()
            || !self.files.is_empty()
            || !self.lsp.is_empty()
            || !self.roots.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_urls() {
        assert_eq!(name_of("saghen/blink.cmp"), "blink.cmp");
        assert_eq!(name_of("https://github.com/folke/which-key.nvim.git"), "which-key.nvim");
        assert_eq!(name_of("git@github.com:owner/repo.git"), "repo");
        assert_eq!(url_of("saghen/blink.cmp"), "https://github.com/saghen/blink.cmp.git");
        assert_eq!(url_of("https://codeberg.org/a/b"), "https://codeberg.org/a/b");
        assert_eq!(url_of("gitlab:group/sub/repo"), "https://gitlab.com/group/sub/repo.git");
        assert_eq!(url_of("codeberg:owner/repo"), "https://codeberg.org/owner/repo.git");
        assert_eq!(url_of("sourcehut:~user/repo"), "https://git.sr.ht/~user/repo");
        assert_eq!(url_of("git@gitlab.com:a/b.git"), "git@gitlab.com:a/b.git");
        assert_eq!(name_of("codeberg:owner/repo"), "repo");
        assert_eq!(name_of("gitlab:group/sub/repo"), "repo");
        // Found by review.
        assert_eq!(url_of("owner/repo.git"), "https://github.com/owner/repo.git");
        assert_eq!(url_of("owner/repo/"), "https://github.com/owner/repo.git");
        assert_eq!(url_of("aur@aur.archlinux.org:foo.git"), "aur@aur.archlinux.org:foo.git");
        assert_eq!(url_of("/home/x/repo"), "/home/x/repo");
        assert_eq!(name_of("aur@aur.archlinux.org:foo.git"), "foo");
    }

    #[test]
    fn short_never_splits_characters() {
        assert_eq!(short("abcdef0123", 7), "abcdef0");
        assert_eq!(short("abc", 7), "abc");
        assert_eq!(short("ééééééééé", 3), "ééé");
        assert_eq!(Version::Commit("€€€€€€€€€€".into()).to_string(), "commit €€€€€€€€");
    }

    #[test]
    fn triggers_are_known() {
        assert!(!plugin("a/b").has_triggers());
        assert!(plugin("a/b").lazy(Lazy::new().ft(&["lua"])).has_triggers());
    }
}
