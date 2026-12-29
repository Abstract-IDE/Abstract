//! A file in its repository: what git has of it, and changing what is staged.
//! Nothing here asks Neovim: it runs on any thread.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use wl_utils::git;

/// Where a file is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// The top of the work tree.
    pub root: PathBuf,
    /// Its `.git`.
    pub git_dir: PathBuf,
    /// The file, from the root.
    pub file: PathBuf,
}

/// The file in the index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub mode: String,
    pub id: String,
}

/// What git knows about a file.
#[derive(Clone, Debug)]
pub struct Loaded {
    pub place: Place,
    /// The branch, or the commit when on none.
    pub head: String,
    /// `None`: not tracked.
    pub entry: Option<Entry>,
    /// Being merged, with conflicts.
    pub conflict: bool,
    /// What is staged, and what is committed.
    pub index: Option<Vec<u8>>,
    pub committed: Option<Vec<u8>>,
}

fn text(out: Vec<u8>) -> String {
    String::from_utf8_lossy(&out).trim_end_matches('\n').into()
}

/// `bytes` as a path; git's are bytes on any system but Windows.
fn path(bytes: &[u8]) -> PathBuf {
    // From git, which got it from the system.
    unsafe { OsStr::from_encoded_bytes_unchecked(bytes) }.into()
}

impl Place {
    /// `None` when `file` isn't in a repository.
    fn find(file: &Path) -> Option<Self> {
        // As git sees it: links lead to the file itself.
        let file = match file.canonicalize() {
            Ok(file) => file,
            Err(_) => file.parent()?.canonicalize().ok()?.join(file.file_name()?),
        };
        let out = git::run(file.parent()?, ["rev-parse", "--show-toplevel", "--absolute-git-dir"]).ok()?;
        let mut lines = out.split(|b| *b == b'\n');
        let (root, git_dir) = (path(lines.next()?), path(lines.next()?));
        let file = file.strip_prefix(&root).ok()?.to_path_buf();
        // Git's own files are nobody's changes.
        (!root.join(&file).starts_with(&git_dir)).then_some(Self { root, git_dir, file })
    }

    /// `rev:file`, as git takes it.
    pub fn at(&self, rev: &str) -> OsString {
        let mut name = OsString::from(format!("{rev}:"));
        name.push(&self.file);
        name
    }

    /// The file in the index, and whether it is in conflict.
    fn entry(&self) -> Result<(Option<Entry>, bool), String> {
        let args = ["ls-files", "--stage", "-z", "--"].map(OsStr::new);
        let out = git::run(&self.root, args.into_iter().chain([self.file.as_os_str()]))?;
        let mut conflict = false;
        let mut entry = None;
        for line in out.split(|b| *b == 0) {
            let line = String::from_utf8_lossy(line);
            let mut words = line.split(['\t', ' ']);
            let (Some(mode), Some(id), Some(stage)) = (words.next(), words.next(), words.next()) else { continue };
            if stage != "0" {
                conflict = true;
            } else if mode.starts_with("100") {
                entry = Some(Entry { mode: mode.into(), id: id.into() });
            }
        }
        Ok((entry, conflict))
    }

    /// The file at `rev` (`""`: as staged).
    pub fn read(&self, rev: &str) -> Result<Vec<u8>, String> {
        git::run(&self.root, [OsStr::new("cat-file"), OsStr::new("blob"), &self.at(rev)])
    }

    /// Whether the index has `known` for the file.
    pub fn is_current(&self, known: Option<&Entry>) -> bool {
        self.entry().is_ok_and(|(entry, conflict)| entry.as_ref() == known && !conflict)
    }

    /// Stage `content` as the file.
    pub fn write(&self, mode: &str, content: &[u8]) -> Result<Entry, String> {
        let id = text(git::run_with(&self.root, ["hash-object", "-w", "--stdin"], Some(content))?);
        let mut info = OsString::from(format!("{mode},{id},"));
        info.push(&self.file);
        git::run(&self.root, [OsStr::new("update-index"), OsStr::new("--cacheinfo"), &info])?;
        Ok(Entry { mode: mode.into(), id })
    }

    /// Stage the file as it is on disk.
    pub fn add(&self) -> Result<(), String> {
        git::run(&self.root, [OsStr::new("add"), OsStr::new("--"), self.file.as_os_str()]).map(drop)
    }

    /// Stage nothing of the file.
    pub fn unstage(&self) -> Result<(), String> {
        git::run(&self.root, ["reset", "-q", "--"].map(OsStr::new).into_iter().chain([self.file.as_os_str()])).map(drop)
    }

    /// `git blame` of the file with `content` in it: of all its lines, or of
    /// one (from 1).
    pub fn blame(&self, content: &[u8], line: Option<usize>) -> Result<Vec<u8>, String> {
        let mut args: Vec<OsString> = ["blame", "--porcelain", "--contents", "-"].map(OsString::from).into();
        if let Some(line) = line {
            args.push(format!("-L{line},{line}").into());
        }
        args.push("--".into());
        args.push(self.file.clone().into());
        git::run_with(&self.root, args, Some(content))
    }
}

/// All there is to know about `file`; `None` when it isn't in a repository.
pub fn load(file: &Path) -> Option<Loaded> {
    let place = Place::find(file)?;
    let branch = git::run(&place.root, ["symbolic-ref", "--short", "-q", "HEAD"]);
    let head = branch.or_else(|_| git::run(&place.root, ["rev-parse", "--short", "HEAD"])).map(text).ok()?;
    let (entry, conflict) = place.entry().ok()?;
    let index = entry.as_ref().and_then(|_| place.read("").ok());
    let committed = place.read("HEAD").ok();
    Some(Loaded { place, head, entry, conflict, index, committed })
}

/// A change `git diff -U0` tells of: the file, the line (from 1), how many
/// lines it takes out and puts in, and what is on the line.
#[derive(Debug, PartialEq, Eq)]
pub struct Listed {
    pub file: PathBuf,
    pub line: usize,
    pub removed: usize,
    pub added: usize,
    pub text: String,
}

/// Every change in the work tree of `root` that isn't staged.
pub fn changes(root: &Path) -> Result<Vec<Listed>, String> {
    let args = [
        "-c",
        "core.quotePath=false",
        "diff",
        "-U0",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--no-prefix",
        "--no-renames",
    ];
    Ok(parse_changes(&git::run(root, args)?))
}

fn parse_changes(out: &[u8]) -> Vec<Listed> {
    let mut found: Vec<Listed> = Vec::new();
    let mut file = PathBuf::new();
    // How many of the lines that follow are text.
    let mut text = 0;
    for line in out.split(|b| *b == b'\n') {
        let shown = String::from_utf8_lossy(line);
        if text > 0 {
            if !line.starts_with(b"\\") {
                text -= 1;
            }
            // The first that is there now, else the first that is gone.
            if let Some(last) = found.last_mut()
                && (last.text.is_empty() || last.text.starts_with('-') && line.starts_with(b"+"))
            {
                last.text = shown.into_owned();
            }
        } else if let Some(name) = line.strip_prefix(b"+++ ").or(line.strip_prefix(b"--- ")) {
            if name != b"/dev/null" {
                // A tab ends a name with spaces.
                file = path(name.strip_suffix(b"\t").unwrap_or(name));
            }
        } else if let Some(at) = shown.strip_prefix("@@ -") {
            let mut sides = at.split(" @@").next().unwrap_or("").split(" +").map(|side| {
                let (start, count) = side.split_once(',').unwrap_or((side, "1"));
                (start.parse().unwrap_or(0), count.parse().unwrap_or(0))
            });
            let ((_, removed), (line, added)) = (sides.next().unwrap_or((0, 0)), sides.next().unwrap_or((0, 0)));
            text = removed + added;
            found.push(Listed { file: file.clone(), line: line.max(1), removed, added, text: String::new() });
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A repository with one commit of `a b.txt`.
    fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for args in
            [&["init", "-q", "-b", "trunk"][..], &["config", "user.name", "T"], &["config", "user.email", "t@t"]]
        {
            git::run(dir.path(), args).unwrap();
        }
        std::fs::write(dir.path().join("a b.txt"), "one\ntwo\nthree\n").unwrap();
        git::run(dir.path(), ["add", "."]).unwrap();
        git::run(dir.path(), ["commit", "-q", "-m", "first"]).unwrap();
        dir
    }

    #[test]
    fn a_file_is_loaded_staged_and_unstaged() {
        let dir = repo();
        let file = dir.path().join("a b.txt");
        let l = load(&file).unwrap();
        assert_eq!((l.head.as_str(), l.conflict), ("trunk", false));
        assert_eq!(l.place.file, Path::new("a b.txt"));
        assert_eq!(l.index.as_deref(), Some(&b"one\ntwo\nthree\n"[..]));
        assert_eq!(l.index, l.committed);
        let entry = l.entry.clone().unwrap();
        assert!(l.place.is_current(Some(&entry)));

        let staged = l.place.write(&entry.mode, b"one\n2\nthree").unwrap();
        assert!(!l.place.is_current(Some(&entry)) && l.place.is_current(Some(&staged)));
        let l = load(&file).unwrap();
        assert_eq!(l.index.as_deref(), Some(&b"one\n2\nthree"[..]));
        // The file itself is as it was.
        assert_eq!(std::fs::read(&file).unwrap(), b"one\ntwo\nthree\n");
        l.place.unstage().unwrap();
        assert!(l.place.is_current(Some(&entry)));

        let out = l.place.blame(b"one\nnew\ntwo\nthree\n", None).unwrap();
        let blame = crate::blame::parse(&out);
        assert_eq!(blame.lines.len(), 4);
        assert!(!blame.commits[blame.lines[1]].exists());
        assert_eq!(blame.commits[blame.lines[2]].summary, "first");
        assert_eq!(crate::blame::parse(&l.place.blame(b"one\ntwo\nthree\n", Some(2)).unwrap()).lines.len(), 1);
    }

    #[test]
    fn files_git_does_not_have() {
        let dir = repo();
        let file = dir.path().join("new");
        std::fs::write(&file, "x\n").unwrap();
        let l = load(&file).unwrap();
        assert!(l.entry.is_none() && l.index.is_none() && l.committed.is_none());
        l.place.add().unwrap();
        let l = load(&file).unwrap();
        assert!(l.index.is_some() && l.committed.is_none());
        l.place.unstage().unwrap();
        assert!(load(&file).unwrap().entry.is_none());
        // One that isn't written yet, one of git's, and one elsewhere.
        assert!(load(&dir.path().join("later")).unwrap().entry.is_none());
        assert!(load(&dir.path().join("no/such/dir")).is_none());
        assert!(load(&dir.path().join(".git/config")).is_none());
        let elsewhere = tempfile::tempdir().unwrap();
        assert!(load(&elsewhere.path().join("x")).is_none());
        // Before the first commit.
        git::run(elsewhere.path(), ["init", "-q", "-b", "empty"]).unwrap();
        assert_eq!(load(&elsewhere.path().join("x")).unwrap().head, "empty");
    }

    #[cfg(unix)]
    #[test]
    fn links_lead_to_the_file() {
        let dir = repo();
        let elsewhere = tempfile::tempdir().unwrap();
        let link = elsewhere.path().join("link");
        std::os::unix::fs::symlink(dir.path().join("a b.txt"), &link).unwrap();
        assert_eq!(load(&link).unwrap().place.file, Path::new("a b.txt"));
    }

    #[test]
    fn all_changes_are_listed() {
        let dir = repo();
        std::fs::write(dir.path().join("c"), "--- a\nb").unwrap();
        git::run(dir.path(), ["add", "."]).unwrap();
        std::fs::write(dir.path().join("a b.txt"), "zero\none\nthree\n").unwrap();
        std::fs::write(dir.path().join("c"), "+++ b\nb").unwrap();
        let change = |file: &str, line, removed, added, text: &str| Listed {
            file: file.into(),
            line,
            removed,
            added,
            text: text.into(),
        };
        assert_eq!(
            changes(dir.path()).unwrap(),
            [change("a b.txt", 1, 0, 1, "+zero"), change("a b.txt", 2, 1, 0, "-two"), change("c", 1, 1, 1, "++++ b"),]
        );
    }
}
