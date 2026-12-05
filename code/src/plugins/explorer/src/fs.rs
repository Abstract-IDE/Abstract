//! Reading directories for the tree.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};

/// One directory entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub is_link: bool,
}

/// The entries of `dir` (unsorted; unreadable: none).
pub fn list(dir: &Path) -> Vec<Entry> {
    let Ok(read) = std::fs::read_dir(dir) else { return Vec::new() };
    read.filter_map(|e| e.ok())
        .map(|e| {
            let path = e.path();
            let is_link = e.file_type().is_ok_and(|t| t.is_symlink());
            // A link to a directory is one.
            let is_dir = path.is_dir();
            Entry { name: e.file_name().to_string_lossy().into_owned(), path, is_dir, is_link }
        })
        .collect()
}

/// Order entries: directories first (with `dirs_first`), then by name,
/// ignoring case, numbers by value (`a2` before `a10`).
pub fn sort(entries: &mut [Entry], dirs_first: bool) {
    entries.sort_by(|a, b| {
        let by_kind = if dirs_first { b.is_dir.cmp(&a.is_dir) } else { Ordering::Equal };
        by_kind.then_with(|| natural(&a.name, &b.name))
    });
}

/// Compare names ignoring case, runs of digits by value.
pub fn natural(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let num = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut s = String::new();
                    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
                        s.push(c);
                        it.next();
                    }
                    s
                };
                let (na, nb) = (num(&mut a), num(&mut b));
                let (ta, tb) = (na.trim_start_matches('0'), nb.trim_start_matches('0'));
                let ord = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                if ord != Ordering::Equal {
                    return ord;
                }
            },
            (Some(x), Some(y)) => {
                let ord = x.to_lowercase().cmp(y.to_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
                a.next();
                b.next();
            },
        }
    }
}

/// `path` relative to `root` when it is below it, else as it is.
pub fn relative(path: &Path, root: &Path) -> PathBuf {
    path.strip_prefix(root).map(Path::to_path_buf).unwrap_or_else(|_| path.to_path_buf())
}

/// A directory shown with `~` for the home directory.
pub fn display(path: &Path) -> String {
    let s = path.to_string_lossy().into_owned();
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && s.starts_with(&home) => format!("~{}", &s[home.len()..]),
        _ => s,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(name: &str, is_dir: bool) -> Entry {
        Entry { path: PathBuf::from(name), name: name.into(), is_dir, is_link: false }
    }

    #[test]
    fn directories_first_then_natural_order() {
        let mut v = vec![e("b10.rs", false), e("src", true), e("B2.rs", false), e("a.rs", false), e("Docs", true)];
        sort(&mut v, true);
        let names: Vec<&str> = v.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["Docs", "src", "a.rs", "B2.rs", "b10.rs"]);
        sort(&mut v, false);
        assert_eq!(v[0].name, "a.rs");
    }
}
