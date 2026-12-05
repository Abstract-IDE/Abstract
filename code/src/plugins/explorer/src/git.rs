//! Git status for the tree: `git status` runs on a thread, its answer is
//! picked up on the main loop (see `explorer::poll_git`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};

/// The kind of change, most important first (a directory shows its
/// children's most important one).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Change {
    Conflict,
    Deleted,
    Added,
    Renamed,
    Modified,
    Untracked,
    Ignored,
}

/// One path's status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    pub change: Change,
    /// In the index.
    pub staged: bool,
    /// In the work tree, not staged.
    pub unstaged: bool,
}

/// What `git status` said about a repository.
#[derive(Debug, Default)]
pub struct Repo {
    pub root: PathBuf,
    /// Files (and untracked / ignored directories, which git reports whole).
    files: HashMap<PathBuf, Status>,
    /// Untracked and ignored directories: everything below takes their status.
    dirs: Vec<(PathBuf, Status)>,
    /// Each directory holding changes: its children's most important one.
    rollup: HashMap<PathBuf, Change>,
    /// Lines added and removed per changed file, against HEAD (an untracked
    /// file: all its lines added). Not for binary files.
    stats: HashMap<PathBuf, (u32, u32)>,
}

impl Repo {
    /// The status of `path` (a file, or a directory git reported whole).
    pub fn status(&self, path: &Path) -> Option<Status> {
        if let Some(s) = self.files.get(path) {
            return Some(*s);
        }
        self.dirs.iter().find(|(d, _)| path.starts_with(d)).map(|(_, s)| *s)
    }

    /// The most important change below directory `path`.
    pub fn below(&self, path: &Path) -> Option<Change> {
        self.rollup.get(path).copied().or_else(|| self.status(path).map(|s| s.change))
    }

    pub fn is_ignored(&self, path: &Path) -> bool {
        self.status(path).is_some_and(|s| s.change == Change::Ignored)
    }

    /// Lines added and removed in `path` since HEAD.
    pub fn stats(&self, path: &Path) -> Option<(u32, u32)> {
        self.stats.get(path).copied()
    }

    /// The changed files (not untracked directories' contents or ignored).
    pub fn changed(&self) -> impl Iterator<Item = (&PathBuf, &Status)> {
        self.files.iter().filter(|(_, s)| s.change != Change::Ignored)
    }
}

/// Run `git status` for the repository `dir` is in, on a thread.
pub fn spawn(dir: PathBuf) -> Receiver<Option<Repo>> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let _ = tx.send(read(&dir));
    });
    rx
}

/// `git -C dir args…`'s output, when it succeeds.
pub fn git(dir: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().ok()?;
    out.status.success().then_some(out.stdout)
}

fn read(dir: &Path) -> Option<Repo> {
    let top = git(dir, &["rev-parse", "--show-toplevel"])?;
    let root = PathBuf::from(String::from_utf8_lossy(&top).trim());
    let out = git(&root, &["status", "--porcelain=v1", "-z", "--ignored=matching", "--untracked-files=normal"])?;
    let mut repo = parse(&root, &out);
    // No HEAD yet (no commit): no counts.
    if let Some(numstat) = git(&root, &["diff", "--numstat", "-z", "HEAD"]) {
        repo.stats = parse_numstat(&root, &numstat);
    }
    let untracked: Vec<PathBuf> = repo
        .files
        .iter()
        .filter(|(p, s)| s.change == Change::Untracked && p.is_file())
        .map(|(p, _)| p.clone())
        .collect();
    for path in untracked {
        if let Some(n) = count_lines(&path) {
            repo.stats.insert(path, (n, 0));
        }
    }
    Some(repo)
}

/// Parse `git diff --numstat -z` run at `root`: `added<TAB>removed<TAB>path`,
/// a rename's paths (`<TAB>` then from, to) as fields of their own; `-` for a
/// binary file.
pub fn parse_numstat(root: &Path, out: &[u8]) -> HashMap<PathBuf, (u32, u32)> {
    let mut stats = HashMap::new();
    let mut fields = out.split(|b| *b == 0);
    while let Some(entry) = fields.next() {
        let entry = String::from_utf8_lossy(entry);
        let mut parts = entry.splitn(3, '\t');
        let (Some(added), Some(removed), Some(path)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let path = if path.is_empty() {
            // A rename: the path it came from, then the one it has.
            fields.next();
            match fields.next() {
                Some(to) => String::from_utf8_lossy(to).into_owned(),
                None => break,
            }
        } else {
            path.to_string()
        };
        if let (Ok(a), Ok(r)) = (added.parse(), removed.parse()) {
            stats.insert(root.join(path), (a, r));
        }
    }
    stats
}

/// The lines in a text file (none for a binary or a large one).
fn count_lines(path: &Path) -> Option<u32> {
    const MAX: u64 = 4 << 20;
    if std::fs::metadata(path).ok()?.len() > MAX {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    if bytes.contains(&0) {
        return None;
    }
    let newlines = bytes.iter().filter(|b| **b == b'\n').count();
    let last = usize::from(bytes.last().is_some_and(|b| *b != b'\n'));
    Some((newlines + last) as u32)
}

/// Parse `git status --porcelain=v1 -z` run at `root`.
pub fn parse(root: &Path, out: &[u8]) -> Repo {
    let mut repo = Repo { root: root.to_path_buf(), ..Default::default() };
    let mut fields = out.split(|b| *b == 0).filter(|f| !f.is_empty());
    while let Some(entry) = fields.next() {
        if entry.len() < 4 {
            continue;
        }
        let (x, y) = (entry[0], entry[1]);
        let rel = String::from_utf8_lossy(&entry[3..]).into_owned();
        // A rename or copy is followed by the path it came from.
        if matches!(x, b'R' | b'C') {
            fields.next();
        }
        let is_dir = rel.ends_with('/');
        let path = root.join(rel.trim_end_matches('/'));
        let status = classify(x, y);
        if is_dir && matches!(status.change, Change::Untracked | Change::Ignored) {
            repo.dirs.push((path.clone(), status));
        }
        repo.files.insert(path, status);
    }
    // Directories show what is below them (not what is ignored).
    for (path, s) in &repo.files {
        if s.change == Change::Ignored {
            continue;
        }
        let mut dir = path.parent();
        while let Some(d) = dir {
            if !d.starts_with(root) {
                break;
            }
            let slot = repo.rollup.entry(d.to_path_buf()).or_insert(s.change);
            *slot = (*slot).min(s.change);
            dir = d.parent();
        }
    }
    repo
}

fn classify(x: u8, y: u8) -> Status {
    let conflict = matches!(
        (x, y),
        (b'D', b'D') | (b'A', b'U') | (b'U', b'D') | (b'U', b'A') | (b'D', b'U') | (b'A', b'A') | (b'U', b'U')
    );
    let change = if conflict {
        Change::Conflict
    } else {
        match (x, y) {
            (b'?', b'?') => Change::Untracked,
            (b'!', b'!') => Change::Ignored,
            _ => match if y != b' ' { y } else { x } {
                b'D' => Change::Deleted,
                b'A' => Change::Added,
                b'R' | b'C' => Change::Renamed,
                _ => Change::Modified,
            },
        }
    };
    let tracked = !matches!(change, Change::Untracked | Change::Ignored | Change::Conflict);
    Status { change, staged: tracked && x != b' ', unstaged: tracked && y != b' ' }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn porcelain_is_parsed_with_directories_rolled_up() {
        let root = Path::new("/r");
        let out = b" M src/a.rs\0A  src/new.rs\0R  b.rs\0old.rs\0?? tmp/\0!! target/\0UU c.rs\0";
        let repo = parse(root, out);
        let s = |p: &str| repo.status(Path::new(p)).unwrap();
        assert_eq!(s("/r/src/a.rs"), Status { change: Change::Modified, staged: false, unstaged: true });
        assert_eq!(s("/r/src/new.rs"), Status { change: Change::Added, staged: true, unstaged: false });
        assert_eq!(s("/r/b.rs").change, Change::Renamed);
        assert!(repo.status(Path::new("/r/old.rs")).is_none());
        assert_eq!(s("/r/tmp/x/y.txt").change, Change::Untracked);
        assert!(repo.is_ignored(Path::new("/r/target/debug/a")));
        assert_eq!(s("/r/c.rs").change, Change::Conflict);
        assert_eq!(repo.below(Path::new("/r/src")), Some(Change::Added));
        assert_eq!(repo.below(Path::new("/r")), Some(Change::Conflict));
        assert_eq!(repo.changed().count(), 5);
    }

    #[test]
    fn numstat_counts_renames_under_their_new_name_and_skips_binaries() {
        let out = b"9\t1\tsrc/a.rs\0-\t-\timg.png\03\t0\t\0old.rs\0new.rs\0";
        let stats = parse_numstat(Path::new("/r"), out);
        assert_eq!(stats.get(Path::new("/r/src/a.rs")), Some(&(9, 1)));
        assert_eq!(stats.get(Path::new("/r/new.rs")), Some(&(3, 0)));
        assert_eq!(stats.len(), 2);
    }
}
