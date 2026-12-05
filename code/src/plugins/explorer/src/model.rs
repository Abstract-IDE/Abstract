//! The tree as rows: what each source shows, flattened in display order
//! (no Neovim calls, so it is unit-tested).

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use crate::fs::{self, Entry};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The root directory.
    Root,
    Dir {
        open: bool,
        empty: bool,
    },
    File,
}

/// One row of the tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub path: PathBuf,
    pub name: String,
    pub kind: Kind,
    /// Nesting level (the root's children: 1 when the root is shown, else 0).
    pub depth: usize,
    /// For each level down to this row: whether the item at that level is
    /// the last of its siblings (the indent guides end there).
    pub last: Vec<bool>,
    pub link: bool,
    /// Shown only because hidden files are (drawn dimmed).
    pub hidden: bool,
    /// Shown dimmed after the name (a flat list's parent directory).
    pub detail: Option<String>,
}

impl Row {
    pub fn is_dir(&self) -> bool {
        matches!(self.kind, Kind::Dir { .. } | Kind::Root)
    }
}

/// A visible child of a directory, and whether it is a hidden one.
pub type Child = (Entry, bool);

/// The filesystem below `root`: the directories in `expanded` open, their
/// visible children from `children` (sorted).
pub fn filesystem(
    root: &Path,
    show_root: bool,
    expanded: &HashSet<PathBuf>,
    children: &mut dyn FnMut(&Path) -> Vec<Child>,
) -> Vec<Row> {
    let mut rows = Vec::new();
    if show_root {
        rows.push(root_row(root));
    }
    let depth = usize::from(show_root);
    walk_dir(root, depth, &[], expanded, children, &mut rows);
    rows
}

fn root_row(root: &Path) -> Row {
    Row {
        path: root.to_path_buf(),
        name: fs::display(root),
        kind: Kind::Root,
        depth: 0,
        last: Vec::new(),
        link: false,
        hidden: false,
        detail: None,
    }
}

fn walk_dir(
    dir: &Path,
    depth: usize,
    last: &[bool],
    expanded: &HashSet<PathBuf>,
    children: &mut dyn FnMut(&Path) -> Vec<Child>,
    rows: &mut Vec<Row>,
) {
    let kids = children(dir);
    let n = kids.len();
    for (i, (entry, hidden)) in kids.into_iter().enumerate() {
        let mut chain = last.to_vec();
        chain.push(i + 1 == n);
        let open = entry.is_dir && expanded.contains(&entry.path);
        let kind = if entry.is_dir { Kind::Dir { open, empty: false } } else { Kind::File };
        let at = rows.len();
        rows.push(Row {
            path: entry.path.clone(),
            name: entry.name.clone(),
            kind,
            depth,
            last: chain.clone(),
            link: entry.is_link,
            hidden,
            detail: None,
        });
        if open {
            let before = rows.len();
            walk_dir(&entry.path, depth + 1, &chain, expanded, children, rows);
            if rows.len() == before {
                rows[at].kind = Kind::Dir { open: true, empty: true };
            }
        }
    }
}

/// A tree of `paths` (files): their directories below `root` (or, outside
/// it, their own directory as a top-level group), all open but those in
/// `collapsed`.
pub fn from_paths(
    root: &Path,
    show_root: bool,
    paths: &[PathBuf],
    collapsed: &HashSet<PathBuf>,
    dirs_first: bool,
) -> Vec<Row> {
    #[derive(Default)]
    struct Node {
        dirs: BTreeMap<String, (PathBuf, Node)>,
        files: Vec<(String, PathBuf)>,
    }
    let mut top = Node::default();
    for path in paths {
        let (base, rel) = match path.strip_prefix(root) {
            Ok(rel) => (root.to_path_buf(), rel.to_path_buf()),
            // Outside the root: grouped by their own directory.
            Err(_) => match path.parent() {
                Some(parent) => {
                    let key = fs::display(parent);
                    let group = top.dirs.entry(key).or_insert_with(|| (parent.to_path_buf(), Node::default()));
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    group.1.files.push((name, path.clone()));
                    continue;
                },
                None => continue,
            },
        };
        let mut node = &mut top;
        let mut at = base;
        let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
        let Some((file, dirs)) = parts.split_last() else { continue };
        for d in dirs {
            at = at.join(d);
            node = &mut node.dirs.entry(d.clone()).or_insert_with(|| (at.clone(), Node::default())).1;
        }
        node.files.push((file.clone(), path.clone()));
    }

    fn emit(
        node: &Node,
        depth: usize,
        last: &[bool],
        collapsed: &HashSet<PathBuf>,
        dirs_first: bool,
        rows: &mut Vec<Row>,
    ) {
        let mut items: Vec<(String, PathBuf, Option<&Node>)> =
            node.dirs.iter().map(|(name, (path, n))| (name.clone(), path.clone(), Some(n))).collect();
        items.extend(node.files.iter().map(|(name, path)| (name.clone(), path.clone(), None)));
        items.sort_by(|a, b| {
            let kind = if dirs_first { b.2.is_some().cmp(&a.2.is_some()) } else { std::cmp::Ordering::Equal };
            kind.then_with(|| fs::natural(&a.0, &b.0))
        });
        let n = items.len();
        for (i, (name, path, dir)) in items.into_iter().enumerate() {
            let mut chain = last.to_vec();
            chain.push(i + 1 == n);
            let kind = match dir {
                Some(_) => Kind::Dir { open: !collapsed.contains(&path), empty: false },
                None => Kind::File,
            };
            rows.push(Row {
                path: path.clone(),
                name,
                kind,
                depth,
                last: chain.clone(),
                link: false,
                hidden: false,
                detail: None,
            });
            if let (Some(sub), Kind::Dir { open: true, .. }) = (dir, kind) {
                emit(sub, depth + 1, &chain, collapsed, dirs_first, rows);
            }
        }
    }

    let mut rows = Vec::new();
    if show_root {
        rows.push(root_row(root));
    }
    emit(&top, usize::from(show_root), &[], collapsed, dirs_first, &mut rows);
    rows
}

/// `paths` (files) as a flat list, in their order: each by its name, with
/// its directory (relative to `root`) beside it when another has that name.
pub fn flat(root: &Path, paths: &[PathBuf]) -> Vec<Row> {
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    paths
        .iter()
        .map(|path| {
            let n = name(path);
            let shared = paths.iter().filter(|p| name(p) == n).count() > 1;
            let detail = shared.then(|| {
                let dir = path.parent().map(|d| fs::relative(d, root)).unwrap_or_default();
                let dir = dir.to_string_lossy();
                if dir.is_empty() { ".".to_string() } else { dir.into_owned() }
            });
            Row {
                path: path.clone(),
                name: n,
                kind: Kind::File,
                depth: 0,
                last: Vec::new(),
                link: false,
                hidden: false,
                detail,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(rows: &[Row]) -> Vec<String> {
        rows.iter().map(|r| format!("{}{}", "  ".repeat(r.depth), r.name)).collect()
    }

    #[test]
    fn filesystem_opens_expanded_directories_only() {
        let root = PathBuf::from("/r");
        let entry = |p: &str, d: bool| Entry {
            path: root.join(p),
            name: p.rsplit('/').next().unwrap().into(),
            is_dir: d,
            is_link: false,
        };
        let mut children = |dir: &Path| -> Vec<Child> {
            match dir.to_str().unwrap() {
                "/r" => vec![(entry("src", true), false), (entry("empty", true), false), (entry("a.rs", false), false)],
                "/r/src" => vec![(entry("src/lib.rs", false), false)],
                _ => vec![],
            }
        };
        let expanded: HashSet<PathBuf> = [root.join("src"), root.join("empty")].into();
        let rows = filesystem(&root, true, &expanded, &mut children);
        assert_eq!(names(&rows), ["/r", "  src", "    lib.rs", "  empty", "  a.rs"]);
        assert_eq!(rows[1].kind, Kind::Dir { open: true, empty: false });
        assert_eq!(rows[3].kind, Kind::Dir { open: true, empty: true });
        assert_eq!(rows[2].last, vec![false, true]);
        assert_eq!(rows[4].last, vec![true]);
    }

    #[test]
    fn a_flat_list_tells_same_names_apart() {
        let root = PathBuf::from("/r");
        let paths = [PathBuf::from("/r/a/mod.rs"), PathBuf::from("/r/b.rs"), PathBuf::from("/r/c/mod.rs")];
        let rows = flat(&root, &paths);
        let shown: Vec<(String, Option<String>)> = rows.iter().map(|r| (r.name.clone(), r.detail.clone())).collect();
        assert_eq!(
            shown,
            [("mod.rs".into(), Some("a".into())), ("b.rs".into(), None), ("mod.rs".into(), Some("c".into()))]
        );
    }

    #[test]
    fn paths_become_a_tree_with_outsiders_grouped() {
        let root = PathBuf::from("/r");
        let paths = [PathBuf::from("/r/src/b.rs"), PathBuf::from("/r/a.rs"), PathBuf::from("/tmp/x.txt")];
        let rows = from_paths(&root, false, &paths, &HashSet::new(), true);
        assert_eq!(names(&rows), ["/tmp", "  x.txt", "src", "  b.rs", "a.rs"]);
        let collapsed: HashSet<PathBuf> = [PathBuf::from("/r/src")].into();
        let rows = from_paths(&root, false, &paths, &collapsed, true);
        assert_eq!(names(&rows), ["/tmp", "  x.txt", "src", "a.rs"]);
    }
}
