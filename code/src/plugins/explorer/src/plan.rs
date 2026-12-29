//! From the text of directories to what is to be done on the disk, and in
//! which order. Nothing is touched here.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Component, Path, PathBuf};

/// One change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    Create { path: PathBuf, dir: bool },
    Copy { from: PathBuf, to: PathBuf },
    Move { from: PathBuf, to: PathBuf },
    Delete { path: PathBuf },
}

impl Op {
    /// What is there after it, that wasn't.
    fn target(&self) -> Option<&Path> {
        match self {
            Op::Create { path, .. } => Some(path),
            Op::Copy { to, .. } | Op::Move { to, .. } => Some(to),
            Op::Delete { .. } => None,
        }
    }

    /// What is gone after it.
    fn removes(&self) -> Option<&Path> {
        match self {
            Op::Move { from, .. } => Some(from),
            Op::Delete { path } => Some(path),
            _ => None,
        }
    }

    fn source(&self) -> Option<&Path> {
        match self {
            Op::Copy { from, .. } => Some(from),
            _ => self.removes(),
        }
    }
}

/// A line of a directory's text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wanted {
    pub name: String,
    /// The entry it was, and whether that is a directory.
    pub from: Option<(PathBuf, bool)>,
}

/// A directory whose text was changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dir {
    pub path: PathBuf,
    /// What the text was made of.
    pub shown: Vec<PathBuf>,
    pub lines: Vec<Wanted>,
}

/// What is on the disk now.
pub trait Disk {
    /// Something, a broken link too.
    fn exists(&self, path: &Path) -> bool;
    fn is_dir(&self, path: &Path) -> bool;
}

/// The name of an entry, on one line.
pub fn shown_name(path: &Path) -> String {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    name.replace('\n', "␤").replace('\r', "␍")
}

/// `name` in `dir`: it may lead to another directory (`a/b`, `../b`).
fn resolve(dir: &Path, name: &str) -> Result<PathBuf, String> {
    let mut path = dir.to_path_buf();
    for part in Path::new(name).components() {
        match part {
            Component::Normal(name) => path.push(name),
            Component::CurDir => {},
            Component::ParentDir => {
                path.pop();
            },
            Component::RootDir | Component::Prefix(_) => {
                return Err(format!("\"{name}\": a name can't start with /"));
            },
        }
    }
    if path == dir || dir.starts_with(&path) {
        return Err(format!("\"{name}\" is no name"));
    }
    Ok(path)
}

fn inside(path: &Path, dir: &Path) -> bool {
    path != dir && path.starts_with(dir)
}

/// What is different in the texts, checked: all of it can be done.
pub fn changes(dirs: &[Dir], disk: &dyn Disk) -> Result<Vec<Op>, String> {
    let edited: HashSet<&Path> = dirs.iter().flat_map(|d| d.shown.iter().map(PathBuf::as_path)).collect();
    let kept: HashSet<&Path> =
        dirs.iter().flat_map(|d| &d.lines).filter_map(|w| Some(w.from.as_ref()?.0.as_path())).collect();

    // Where each line leads, with what it was.
    let mut targets: HashSet<PathBuf> = HashSet::new();
    let mut creates = Vec::new();
    // In the order they are met.
    let mut order: Vec<&Path> = Vec::new();
    let mut to: HashMap<&Path, Vec<PathBuf>> = HashMap::new();
    let mut retyped: HashSet<PathBuf> = HashSet::new();
    for dir in dirs {
        for wanted in &dir.lines {
            let target = match &wanted.from {
                Some((from, is_dir)) => {
                    let name = if *is_dir { wanted.name.trim_end_matches('/') } else { wanted.name.as_str() };
                    if name.ends_with('/') {
                        return Err(format!("\"{name}\": {} is a file, not a directory", shown_name(from)));
                    }
                    // Not from the text: that may not say all of the name.
                    let target = match from.file_name() {
                        Some(own) if name == shown_name(from) => dir.path.join(own),
                        _ => resolve(&dir.path, name)?,
                    };
                    to.entry(from).or_insert_with(|| {
                        order.push(from);
                        Vec::new()
                    });
                    to.entry(from).or_default().push(target.clone());
                    target
                },
                None => {
                    let name = wanted.name.trim();
                    let target = resolve(&dir.path, name)?;
                    if edited.contains(target.as_path()) && !kept.contains(target.as_path()) {
                        // Its line was written anew: it is the same one.
                        retyped.insert(target.clone());
                    } else {
                        creates.push(Op::Create { path: target.clone(), dir: name.ends_with('/') });
                    }
                    target
                },
            };
            if let Some(again) = targets.replace(target) {
                return Err(format!("There would be two of {}", again.display()));
            }
        }
    }

    let mut ops = Vec::new();
    for from in order {
        let mut to = to.remove(from).unwrap_or_default();
        if to.iter().any(|t| t == from) || !edited.contains(from) {
            to.retain(|t| t != from);
        } else {
            let to = to.remove(0);
            ops.push(Op::Move { from: from.to_path_buf(), to });
        }
        ops.extend(to.into_iter().map(|to| Op::Copy { from: from.to_path_buf(), to }));
    }
    ops.extend(creates);
    let gone = dirs.iter().flat_map(|d| &d.shown).filter(|p| !kept.contains(p.as_path()) && !retyped.contains(*p));
    ops.extend(gone.map(|p| Op::Delete { path: p.clone() }));
    check(&ops, disk)?;
    Ok(ops)
}

fn check(ops: &[Op], disk: &dyn Disk) -> Result<(), String> {
    let removed: HashSet<&Path> = ops.iter().filter_map(Op::removes).collect();
    let deleted: HashSet<&Path> = ops
        .iter()
        .filter_map(|op| if let Op::Delete { path } = op { Some(path.as_path()) } else { None })
        .collect();
    for op in ops {
        if let Some(from) = op.source()
            && !disk.exists(from)
        {
            return Err(format!("{} is no longer there: read the directory again", from.display()));
        }
        let Some(to) = op.target() else { continue };
        if let Some(from) = op.source()
            && inside(to, from)
        {
            return Err(format!("{} can't go into itself", from.display()));
        }
        if disk.exists(to) && !removed.contains(to) {
            return Err(format!("{} already exists", to.display()));
        }
        for above in to.ancestors().skip(1) {
            if deleted.contains(above) {
                return Err(format!("{} is to be deleted, but {} would be in it", above.display(), to.display()));
            }
            if disk.exists(above) {
                if !disk.is_dir(above) && !removed.contains(above) {
                    return Err(format!("{} is a file: nothing can be in it", above.display()));
                }
                break;
            }
        }
    }
    Ok(())
}

/// `ops` in an order in which each can be done. Where they go round in a
/// circle (two names swapped), one makes way: it is moved to what `aside`
/// gives for it first.
pub fn steps(ops: &[Op], aside: &dyn Fn(&Path) -> PathBuf) -> Result<Vec<Op>, String> {
    let mut ops = ops.to_vec();
    let mut removers: HashMap<PathBuf, usize> = HashMap::new();
    let mut makers: HashMap<PathBuf, usize> = HashMap::new();
    for (i, op) in ops.iter().enumerate() {
        removers.extend(op.removes().map(|p| (p.to_path_buf(), i)));
        makers.extend(op.target().map(|p| (p.to_path_buf(), i)));
    }
    // What comes after each, and whether only because its place gets free.
    let mut after: Vec<Vec<(usize, bool)>> = vec![Vec::new(); ops.len()];
    // How many of each kind each waits for.
    let mut waits = vec![(0usize, 0usize); ops.len()];
    let mut edge = |first: usize, then: usize, frees: bool| {
        if first != then {
            after[first].push((then, frees));
            let n = &mut waits[then];
            if frees { n.1 += 1 } else { n.0 += 1 }
        }
    };
    for (i, op) in ops.iter().enumerate() {
        if let Some(to) = op.target() {
            if let Some(&r) = removers.get(to) {
                edge(r, i, true);
            }
            for above in to.ancestors().skip(1) {
                // In a directory that goes: while it is still there. In one
                // that comes: once it is.
                if let Some(&r) = removers.get(above) {
                    edge(i, r, false);
                } else if let Some(&m) = makers.get(above) {
                    edge(m, i, false);
                }
            }
        }
        if let Some(from) = op.source() {
            if let Some(&r) = removers.get(from) {
                edge(i, r, false);
            }
            for above in from.ancestors().skip(1) {
                if let Some(&r) = removers.get(above) {
                    edge(i, r, false);
                }
            }
        }
    }

    let mut out = Vec::with_capacity(ops.len());
    let mut done = vec![false; ops.len()];
    let mut moved_aside = vec![false; ops.len()];
    let mut ready: VecDeque<usize> = (0..ops.len()).filter(|&i| waits[i] == (0, 0)).collect();
    // One more for each that is moved aside.
    let mut all = ops.len();
    while out.len() < all {
        if let Some(i) = ready.pop_front() {
            done[i] = true;
            out.push(ops[i].clone());
            for &(then, frees) in &after[i] {
                // Its place is free already.
                if frees && moved_aside[i] {
                    continue;
                }
                let n = &mut waits[then];
                if frees {
                    n.1 -= 1
                } else {
                    n.0 -= 1
                }
                if *n == (0, 0) {
                    ready.push_back(then);
                }
            }
            continue;
        }
        // All wait for another: one that only waits for its place.
        let is_move = |i: &usize| matches!(ops[*i], Op::Move { .. }) && !done[*i] && !moved_aside[*i];
        let Some(i) = (0..ops.len()).filter(is_move).find(|&i| waits[i].0 == 0) else {
            return Err("These changes depend on each other: save them in parts".into());
        };
        if let Op::Move { from, .. } = &mut ops[i] {
            let to = aside(from);
            out.push(Op::Move { from: std::mem::replace(from, to.clone()), to });
        }
        moved_aside[i] = true;
        all += 1;
        for &(then, _) in after[i].iter().filter(|(_, frees)| *frees) {
            waits[then].1 -= 1;
            if waits[then] == (0, 0) {
                ready.push_back(then);
            }
        }
    }
    Ok(out)
}

/// Where things are after some changes.
pub struct Follow<'a> {
    done: &'a [Op],
    /// Which of them take a path away, in their order.
    by_path: HashMap<&'a Path, Vec<usize>>,
}

impl<'a> Follow<'a> {
    pub fn new(done: &'a [Op]) -> Self {
        let mut by_path: HashMap<&Path, Vec<usize>> = HashMap::new();
        for (i, op) in done.iter().enumerate() {
            if let Some(path) = op.removes() {
                by_path.entry(path).or_default().push(i);
            }
        }
        Self { done, by_path }
    }

    /// Where `path` is; `None`: deleted.
    pub fn of(&self, path: &Path) -> Option<PathBuf> {
        let mut path = path.to_path_buf();
        let mut next = 0;
        loop {
            // The first from there on that takes it, or what it is in.
            let of = |p: &Path| self.by_path.get(p)?.iter().copied().find(|&i| i >= next);
            let Some(i) = path.ancestors().filter_map(of).min() else { return Some(path) };
            let Op::Move { from, to } = &self.done[i] else { return None };
            let rest = path.strip_prefix(from).unwrap_or(Path::new("")).to_path_buf();
            path = if rest.as_os_str().is_empty() { to.clone() } else { to.join(rest) };
            next = i + 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Files; those that end with `/` are directories.
    struct Fake(Vec<&'static str>);

    impl Disk for Fake {
        fn exists(&self, path: &Path) -> bool {
            self.is_dir(path) || self.0.iter().any(|p| Path::new(p) == path)
        }

        fn is_dir(&self, path: &Path) -> bool {
            self.0.iter().any(|p| p.ends_with('/') && Path::new(p) == path || inside(Path::new(p), path))
        }
    }

    const DISK: [&str; 5] = ["/r/a", "/r/b", "/r/c", "/r/d/x", "/r/.hidden"];

    /// `/r` with `lines`: `was>name`, or only a name for a new one.
    fn dir(path: &str, shown: &[&str], lines: &[&str]) -> Dir {
        let line = |l: &&str| match l.split_once('>') {
            Some((was, name)) => {
                Wanted { name: name.into(), from: Some((PathBuf::from(was.trim_end_matches('/')), was.ends_with('/'))) }
            },
            None => Wanted { name: (*l).into(), from: None },
        };
        Dir {
            path: path.into(),
            shown: shown.iter().map(PathBuf::from).collect(),
            lines: lines.iter().map(line).collect(),
        }
    }

    fn root(lines: &[&str]) -> Dir {
        dir("/r", &["/r/a", "/r/b", "/r/c", "/r/d"], lines)
    }

    fn say(ops: &[Op]) -> Vec<String> {
        let one = |op: &Op| match op {
            Op::Create { path, dir } => format!("+{}{}", path.display(), if *dir { "/" } else { "" }),
            Op::Copy { from, to } => format!("{}={}", from.display(), to.display()),
            Op::Move { from, to } => format!("{}>{}", from.display(), to.display()),
            Op::Delete { path } => format!("-{}", path.display()),
        };
        ops.iter().map(one).collect()
    }

    fn all(dirs: &[Dir]) -> Result<Vec<String>, String> {
        let ops = changes(dirs, &Fake(DISK.to_vec()))?;
        Ok(say(&steps(&ops, &|p| p.with_file_name("aside"))?))
    }

    const SAME: [&str; 4] = ["/r/a>a", "/r/b>b", "/r/c>c", "/r/d/>d/"];

    #[test]
    fn the_same_text_changes_nothing() {
        assert_eq!(all(&[root(&SAME)]), Ok(vec![]));
        assert_eq!(all(&[root(&["/r/d/>d", "/r/c>c", "/r/a>a", "/r/b>b"])]), Ok(vec![]));
    }

    #[test]
    fn one_of_each() {
        let ops = all(&[root(&["/r/a>a", "/r/a>a2", "/r/b>b2", "/r/d/>d/", "new", " sub/dir/ "])]).unwrap();
        assert_eq!(ops, ["/r/a=/r/a2", "/r/b>/r/b2", "+/r/new", "+/r/sub/dir/", "-/r/c"]);
    }

    #[test]
    fn a_line_written_anew_is_the_same_file() {
        assert_eq!(all(&[root(&["a", "/r/b>b", "/r/c>c", "d/"])]), Ok(vec![]));
    }

    #[test]
    fn names_go_on_and_swap() {
        let chain = all(&[root(&["/r/a>b", "/r/b>c", "/r/c>e", "/r/d/>d/"])]).unwrap();
        assert_eq!(chain, ["/r/c>/r/e", "/r/b>/r/c", "/r/a>/r/b"]);
        let swap = all(&[root(&["/r/a>b", "/r/b>a", "/r/c>c", "/r/d/>d/"])]).unwrap();
        assert_eq!(swap, ["/r/a>/r/aside", "/r/b>/r/a", "/r/aside>/r/b"]);
        let over = all(&[root(&["/r/a>b", "/r/c>c", "/r/d/>d/"])]).unwrap();
        assert_eq!(over, ["-/r/b", "/r/a>/r/b"]);
        // A copy, before what it is of goes.
        let copied = all(&[root(&["/r/b>x", "/r/b>y", "/r/a>b", "/r/c>c", "/r/d/>d/"])]).unwrap();
        assert_eq!(copied, ["/r/b=/r/y", "/r/b>/r/x", "/r/a>/r/b"]);
    }

    #[test]
    fn between_directories() {
        let sub = |lines: &[&str]| dir("/r/d", &["/r/d/x"], lines);
        // From one to the other, and that one is renamed.
        let ops = all(&[root(&["/r/b>b", "/r/c>c", "/r/d/>e/"]), sub(&["/r/d/x>y", "/r/a>a"])]).unwrap();
        assert_eq!(ops, ["/r/d/x>/r/d/y", "/r/a>/r/d/a", "/r/d>/r/e"]);
        // Out of one that is deleted.
        let ops = all(&[root(&["/r/a>a", "/r/b>b", "/r/c>c", "/r/d/x>x"]), sub(&[])]).unwrap();
        assert_eq!(ops, ["/r/d/x>/r/x", "-/r/d"]);
        // The other text wasn't changed: it is still there, too.
        let mut lines = SAME.to_vec();
        lines.push("/r/d/x>x");
        assert_eq!(all(&[root(&lines)]).unwrap(), ["/r/d/x=/r/x"]);
        // Into another by its name, and a new one.
        let ops = all(&[root(&["/r/a>d/a", "/r/b>n/b", "/r/c>../c", "/r/d/>d/"])]).unwrap();
        assert_eq!(ops, ["/r/a>/r/d/a", "/r/b>/r/n/b", "/r/c>/c"]);
    }

    #[test]
    fn what_cannot_be() {
        let error = |lines: &[&str]| all(&[root(lines)]).unwrap_err();
        assert!(error(&["/r/a>b", "/r/b>b", "/r/c>c", "/r/d/>d/"]).contains("two of /r/b"));
        assert!(error(&["/r/a>.hidden", "/r/b>b", "/r/c>c", "/r/d/>d/"]).contains("already exists"));
        assert!(error(&["/r/a>a", "/r/b>b", "/r/c>c", "/r/d/>d/d"]).contains("into itself"));
        assert!(error(&["/r/a>a", "/r/b>b", "/r/c>c", "d/new"]).contains("to be deleted"));
        assert!(error(&["/r/a>a/", "/r/b>b", "/r/c>c", "/r/d/>d/"]).contains("is a file"));
        assert!(error(&["/r/a>a", "/r/b>a/b", "/r/c>c", "/r/d/>d/"]).contains("nothing can be in it"));
        assert!(error(&["/etc", "/r/b>b"]).contains("start with /"));
        assert!(error(&["..", "/r/b>b"]).contains("no name"));
        assert!(error(&["/r/gone>x"]).contains("no longer there"));
    }

    #[test]
    fn many_are_ordered_quickly() {
        let n = 20_000;
        let op = |i: usize| Op::Move { from: format!("/r/{i}").into(), to: format!("/r/{}", (i + 1) % n).into() };
        let ops: Vec<Op> = (0..n).map(op).collect();
        assert_eq!(steps(&ops, &|_| "/r/aside".into()).unwrap().len(), n + 1);
    }

    #[test]
    fn paths_follow() {
        let op = |from: &str, to: &str| Op::Move { from: from.into(), to: to.into() };
        let done = [op("/r/d/x", "/r/d/y"), op("/r/d", "/r/e"), Op::Delete { path: "/r/b".into() }];
        let follow = |p: &str| Follow::new(&done).of(Path::new(p));
        assert_eq!(follow("/r/d/x"), Some("/r/e/y".into()));
        assert_eq!(follow("/r/a"), Some("/r/a".into()));
        assert_eq!(follow("/r/b/c"), None);
        // One that comes to a name later isn't taken along by what left it.
        let swap = [op("/r/a", "/r/t"), op("/r/b", "/r/a"), op("/r/t", "/r/b")];
        let follow = |p: &str| Follow::new(&swap).of(Path::new(p));
        assert_eq!((follow("/r/a"), follow("/r/b")), (Some("/r/b".into()), Some("/r/a".into())));
    }
}
