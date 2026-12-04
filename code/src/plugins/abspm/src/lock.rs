//! The lockfile, `abspm.lock`: the exact commit of every plugin, so an
//! install anywhere gets the same code. Generated; keep it under version
//! control.
//!
//! TOML, in Cargo.lock's spirit: one `[[plugin]]` block per plugin, sorted
//! by name, one field per line, so a change is a one-line diff:
//!
//! ```toml
//! version = 1
//!
//! [[plugin]]
//! name = "blink.cmp"
//! source = "https://github.com/saghen/blink.cmp.git"
//! follows = "1.*"
//! tag = "v1.7.0"
//! commit = "78336bc89ee5365633bcf754d93df01678b5c08f"
//! ```
//!
//! Besides the commit it records where the plugin came from (`source`) and
//! what its spec asked for (`follows`), so a spec that changed since (a
//! fork, another version range) is noticed instead of silently ignored.
//!
//! A lazy.nvim lockfile (`plugin-lock.json`) next to it is imported once.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// The lockfile format this version writes.
const FORMAT: u32 = 1;

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Entry {
    /// The git remote it was installed from.
    #[serde(default)]
    pub source: String,
    /// What the spec followed when it was locked ([`Version::follows`]).
    ///
    /// [`Version::follows`]: crate::spec::Version::follows
    #[serde(default)]
    pub follows: String,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub tag: Option<String>,
    pub commit: String,
}

#[derive(Deserialize)]
struct LockToml {
    version: u32,
    #[serde(default)]
    plugin: Vec<NamedEntry>,
}

#[derive(Deserialize)]
struct NamedEntry {
    name: String,
    #[serde(flatten)]
    entry: Entry,
}

/// lazy.nvim's `{ "name": { "branch": …, "commit": … } }`.
#[derive(Deserialize)]
struct LazyEntry {
    branch: Option<String>,
    commit: String,
}

#[derive(Clone, Debug, Default)]
pub struct Lockfile {
    path: PathBuf,
    entries: BTreeMap<String, Entry>,
    dirty: bool,
    /// Read failed: never written, so nothing in it is lost.
    frozen: bool,
    /// Imported from lazy.nvim's lockfile at this path.
    imported: Option<PathBuf>,
    /// lazy.nvim's lockfile was there but could not be read (it is ignored).
    import_error: Option<String>,
}

impl Lockfile {
    /// Read `path`. A missing file is empty (or imported from a lazy.nvim
    /// `plugin-lock.json` beside it); an unreadable one is an error (it is
    /// never overwritten blindly).
    pub fn read(path: &Path) -> io::Result<Self> {
        let mut lock = Self { path: path.to_path_buf(), ..Default::default() };
        match fs::read_to_string(path) {
            Ok(text) => lock.entries = parse(&text)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let lazy = path.with_file_name("plugin-lock.json");
                if let Ok(text) = fs::read_to_string(&lazy) {
                    // A broken legacy file is skipped, not a reason to freeze ours.
                    match serde_json::from_str::<BTreeMap<String, LazyEntry>>(&text) {
                        Ok(old) => {
                            lock.entries = old
                                .into_iter()
                                .map(|(name, e)| {
                                    (name, Entry { branch: e.branch, commit: e.commit, ..Default::default() })
                                })
                                .collect();
                            lock.dirty = true;
                            lock.imported = Some(lazy);
                        },
                        Err(e) => lock.import_error = Some(format!("{}: {e}", lazy.display())),
                    }
                }
            },
            Err(e) => return Err(e),
        }
        Ok(lock)
    }

    /// An empty stand-in for a lockfile that could not be read; it refuses
    /// to be saved over the original.
    pub fn frozen(path: &Path) -> Self {
        Self { path: path.to_path_buf(), frozen: true, ..Default::default() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The lazy.nvim lockfile this one was imported from (until saved).
    pub fn imported(&self) -> Option<&Path> {
        self.imported.as_deref()
    }

    /// Why lazy.nvim's lockfile was not imported, when it was there.
    pub fn import_error(&self) -> Option<&str> {
        self.import_error.as_deref()
    }

    pub fn get(&self, name: &str) -> Option<&Entry> {
        self.entries.get(name)
    }

    pub fn set(&mut self, name: &str, entry: Entry) {
        if self.entries.get(name) != Some(&entry) {
            self.entries.insert(name.to_string(), entry);
            self.dirty = true;
        }
    }

    /// Fill in an entry's `source` and `follows` where they are missing (an
    /// entry imported from lazy.nvim's lockfile), without touching its commit.
    pub fn complete(&mut self, name: &str, source: &str, follows: &str) {
        if let Some(e) = self.entries.get_mut(name) {
            if e.source.is_empty() {
                e.source = source.to_string();
                self.dirty = true;
            }
            if e.follows.is_empty() {
                e.follows = follows.to_string();
                self.dirty = true;
            }
        }
    }

    /// Drop the entries of plugins no longer declared.
    pub fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        let before = self.entries.len();
        self.entries.retain(|name, _| keep(name));
        self.dirty |= self.entries.len() != before;
    }

    #[cfg(test)]
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Write it if anything changed (atomically: a temporary file renamed).
    pub fn save(&mut self) -> io::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        if self.frozen {
            return Err(io::Error::other("it could not be read at startup; fix or remove it first"));
        }
        let tmp = self.path.with_extension("lock.tmp");
        fs::write(&tmp, render(&self.entries))?;
        fs::rename(&tmp, &self.path)?;
        self.dirty = false;
        self.imported = None;
        Ok(())
    }
}

fn parse(text: &str) -> io::Result<BTreeMap<String, Entry>> {
    let file: LockToml = toml::from_str(text).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if file.version > FORMAT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("lockfile format {} is newer than this abspm ({FORMAT})", file.version),
        ));
    }
    Ok(file.plugin.into_iter().map(|p| (p.name, p.entry)).collect())
}

fn render(entries: &BTreeMap<String, Entry>) -> String {
    // A TOML basic string: JSON's escaping is valid TOML.
    let q = |s: &str| serde_json::to_string(s).unwrap_or_default();
    let mut out = format!(
        "# abspm lockfile: the exact commit of every plugin. Generated by abspm; commit it.\nversion = {FORMAT}\n"
    );
    for (name, e) in entries {
        out.push_str(&format!("\n[[plugin]]\nname = {}\n", q(name)));
        if !e.source.is_empty() {
            out.push_str(&format!("source = {}\n", q(&e.source)));
        }
        if !e.follows.is_empty() {
            out.push_str(&format!("follows = {}\n", q(&e.follows)));
        }
        if let Some(b) = &e.branch {
            out.push_str(&format!("branch = {}\n", q(b)));
        }
        if let Some(t) = &e.tag {
            out.push_str(&format!("tag = {}\n", q(t)));
        }
        out.push_str(&format!("commit = {}\n", q(&e.commit)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(commit: &str) -> Entry {
        Entry {
            source: "https://github.com/a/b.git".into(),
            follows: "1.*".into(),
            branch: None,
            tag: Some("v1.0.0".into()),
            commit: commit.into(),
        }
    }

    #[test]
    fn round_trip_is_stable_and_sorted() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("abspm.lock");
        let mut lock = Lockfile::read(&path).unwrap();
        lock.set("zeta", entry("222"));
        lock.set("alpha", Entry { branch: Some("main".into()), tag: None, follows: "default".into(), ..entry("111") });
        lock.save().unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.find("alpha").unwrap() < text.find("zeta").unwrap(), "{text}");
        assert!(text.contains("[[plugin]]\nname = \"zeta\"\nsource = \"https://github.com/a/b.git\"\nfollows = \"1.*\"\ntag = \"v1.0.0\"\ncommit = \"222\"\n"), "{text}");

        let mut again = Lockfile::read(&path).unwrap();
        assert_eq!(again.get("zeta"), Some(&entry("222")));
        assert_eq!(again.get("alpha").unwrap().branch.as_deref(), Some("main"));
        // Same content: nothing to write.
        again.set("zeta", entry("222"));
        assert!(!again.is_dirty());
    }

    #[test]
    fn imports_lazy_lockfile_once() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("plugin-lock.json"), r#"{ "x.nvim": { "branch": "main", "commit": "abc" } }"#)
            .unwrap();
        let path = tmp.path().join("abspm.lock");
        let mut lock = Lockfile::read(&path).unwrap();
        assert_eq!(lock.get("x.nvim").unwrap().commit, "abc");
        assert!(lock.imported().is_some() && lock.is_dirty());
        lock.save().unwrap();
        assert!(Lockfile::read(&path).unwrap().imported().is_none());
    }

    #[test]
    fn garbage_and_future_formats_are_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let bad = tmp.path().join("abspm.lock");
        fs::write(&bad, "[[nope").unwrap();
        assert!(Lockfile::read(&bad).is_err());
        fs::write(&bad, "version = 99\n").unwrap();
        assert!(Lockfile::read(&bad).unwrap_err().to_string().contains("newer"));
    }
}
