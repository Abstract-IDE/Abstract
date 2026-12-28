//! The tags of one place, in order. No Neovim here.

/// A tagged file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    pub path: String,
    /// Where the cursor was last: 1-based row, 0-based byte column.
    pub cursor: (usize, usize),
}

/// Tag `path`, or remove its tag. Whether it is tagged now.
pub fn toggle(tags: &mut Vec<Tag>, path: &str, cursor: (usize, usize)) -> bool {
    match position(tags, path) {
        Some(i) => {
            tags.remove(i);
            false
        },
        None => {
            tags.push(Tag { path: path.into(), cursor });
            true
        },
    }
}

pub fn position(tags: &[Tag], path: &str) -> Option<usize> {
    tags.iter().position(|t| t.path == path)
}

/// The tag after the one `current` is on, or before it; from a file with
/// none, the first, or the last.
pub fn next(count: usize, current: Option<usize>, forward: bool) -> Option<usize> {
    let last = count.checked_sub(1)?;
    Some(match (current, forward) {
        (Some(i), true) => (i + 1) % count,
        (Some(i), false) => i.checked_sub(1).unwrap_or(last),
        (None, true) => 0,
        (None, false) => last,
    })
}

/// `icon 1 [2] 3`: the number of each, the current one's in brackets.
/// Nothing when there are none.
pub fn summary(tags: &[Tag], path: &str) -> String {
    if tags.is_empty() {
        return String::new();
    }
    let numbers = tags.iter().enumerate().map(|(i, t)| {
        let n = i + 1;
        if t.path == path { format!("[{n}]") } else { format!(" {n} ") }
    });
    format!("\u{f06e2} {}", numbers.collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(paths: &[&str]) -> Vec<Tag> {
        paths.iter().map(|p| Tag { path: p.to_string(), cursor: (1, 0) }).collect()
    }

    #[test]
    fn toggled() {
        let mut t = tags(&["a"]);
        assert!(toggle(&mut t, "b", (2, 3)));
        assert_eq!(t[1], Tag { path: "b".into(), cursor: (2, 3) });
        assert!(!toggle(&mut t, "a", (1, 0)));
        assert_eq!(position(&t, "b"), Some(0));
    }

    #[test]
    fn around() {
        assert_eq!(next(0, None, true), None);
        assert_eq!([next(3, Some(2), true), next(3, Some(0), false)], [Some(0), Some(2)]);
        assert_eq!([next(3, None, true), next(3, None, false)], [Some(0), Some(2)]);
    }

    #[test]
    fn at_a_glance() {
        assert_eq!(summary(&tags(&["a", "b", "c"]), "b"), "\u{f06e2}  1 [2] 3 ");
        assert_eq!(summary(&[], "b"), "");
    }
}
