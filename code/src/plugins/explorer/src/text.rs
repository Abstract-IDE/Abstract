//! The lines of a directory that is edited as text: a hidden mark that says
//! which file it is, and its name.
//!
//! The mark is part of the text, so a line keeps its file wherever it goes:
//! sorted, yanked into another directory, brought back by an undo. It is
//! three Braille characters: Vim takes a run of them for a word of its own,
//! so that `ciw` and `b` on a name leave the mark alone.

const FIRST: u32 = 0x2800;
const EACH: usize = 0x100;
const CHARS: usize = 3;
/// How long a mark is.
pub const MARK: usize = CHARS * 3;

fn is_mark(c: char) -> bool {
    (FIRST..FIRST + EACH as u32).contains(&(c as u32))
}

/// The mark of file number `id`.
pub fn mark(id: usize) -> String {
    let digit = |n: usize| char::from_u32(FIRST + (id / EACH.pow(n as u32) % EACH) as u32).unwrap_or(' ');
    (0..CHARS).rev().map(digit).collect()
}

/// Where the mark is in `line`, if there is one, and its number.
pub fn find(line: &str) -> Option<(usize, usize)> {
    let start = line.char_indices().find(|(_, c)| is_mark(*c))?.0;
    let mut id = 0;
    let mut chars = line[start..].chars();
    for _ in 0..CHARS {
        id = id * EACH + (chars.next().filter(|c| is_mark(*c))? as u32 - FIRST) as usize;
    }
    Some((start, id))
}

/// Where the name starts.
pub fn name_start(line: &str) -> usize {
    find(line).map_or(0, |(at, _)| at + MARK)
}

/// Its name, without the mark (or what is left of one), and its number.
pub fn parse(line: &str) -> (Option<usize>, String) {
    match find(line) {
        Some((at, id)) => (Some(id), format!("{}{}", &line[..at], &line[at + MARK..])),
        None => (None, line.chars().filter(|c| !is_mark(*c)).collect()),
    }
}

/// Lines whose mark was deleted along with (part of) the name, `ciW`, `<BS>`
/// at its start: those that were in the same place `before` and whose mark is
/// nowhere now. The rows, and how they are to be.
pub fn heal(before: &[String], now: &[String]) -> Vec<(usize, String)> {
    if before.len() != now.len() {
        return Vec::new();
    }
    let lost: Vec<(usize, usize)> = (0..now.len())
        .filter(|&i| before[i] != now[i] && find(&now[i]).is_none())
        .filter_map(|i| Some((i, find(&before[i])?.1)))
        .collect();
    if lost.is_empty() {
        return Vec::new();
    }
    let there: std::collections::HashSet<usize> = now.iter().filter_map(|l| Some(find(l)?.1)).collect();
    lost.into_iter()
        .filter(|(_, id)| !there.contains(id))
        .map(|(i, id)| (i, format!("{}{}", mark(id), parse(&now[i]).1)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_are_read_back() {
        for id in [0, 1, 255, 256, 70_000, EACH.pow(3) - 1] {
            let line = format!("{}a b.rs", mark(id));
            assert_eq!(mark(id).len(), MARK);
            assert_eq!(parse(&line), (Some(id), "a b.rs".into()));
            assert_eq!(name_start(&line), MARK);
        }
        assert_eq!(parse("new"), (None, "new".into()));
        // `:%s/^/x/`
        assert_eq!(parse(&format!("x{}a", mark(7))), (Some(7), "xa".into()));
        // A name with such characters itself.
        assert_eq!(parse(&format!("{}⠁⠂", mark(7))), (Some(7), "⠁⠂".into()));
    }

    #[test]
    fn lost_marks_come_back() {
        let l = |id: usize, name: &str| format!("{}{name}", mark(id));
        let before = [l(1, "a"), l(2, "b"), "new".into()];
        let half: String = l(1, "a").chars().skip(1).collect();
        assert_eq!(heal(&before, &["x".into(), l(2, "b"), "new2".into()]), [(0, l(1, "x"))]);
        assert_eq!(heal(&before, &[half, l(2, "b"), "new".into()]), [(0, l(1, "a"))]);
        // It is in another line now, or a line is gone: that was meant.
        assert_eq!(heal(&before, &["x".into(), l(1, "a"), "new".into()]), [(1, l(2, "a"))][..0]);
        assert_eq!(heal(&before, &["x".into(), l(2, "b")]), []);
    }
}
