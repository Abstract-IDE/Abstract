//! What a list shows: things in things, some of them folded, as rows of
//! text. No Neovim here.

use std::collections::{HashMap, HashSet};

use wp_ui::text::{Line, Span};
use wp_ui::theme::groups;

const OPEN: &str = "\u{f47c} ";
const CLOSED: &str = "\u{f460} ";
const THROUGH: &str = "│ ";
const MIDDLE: &str = "├╴";
const LAST: &str = "╰╴";
const NOTHING: &str = "  ";
/// Between the keys of an id.
const IN: char = '\u{1f}';

/// One thing, and those in it.
#[derive(Clone, Debug)]
pub struct Node<T> {
    /// What it is known by when the list is made again: the same thing has
    /// the same one, among those beside it.
    pub key: String,
    /// Its text; most have one line.
    pub lines: Vec<Line>,
    /// Say how many items are in it.
    pub counted: bool,
    pub item: Option<T>,
    pub children: Vec<Node<T>>,
}

impl<T> Node<T> {
    pub fn new(key: impl Into<String>, lines: Vec<Line>, item: Option<T>) -> Self {
        Self { key: key.into(), lines, counted: false, item, children: Vec::new() }
    }

    /// One that only holds others together.
    pub fn group(key: impl Into<String>, line: Line, children: Vec<Self>) -> Self {
        Self { counted: true, children, ..Self::new(key, vec![line], None) }
    }

    /// The items in it, its own not included.
    pub fn count(&self) -> usize {
        count(&self.children)
    }
}

/// All the items.
pub fn count<T>(nodes: &[Node<T>]) -> usize {
    nodes.iter().map(|n| usize::from(n.item.is_some()) + n.count()).sum()
}

/// A line of the list.
#[derive(Clone, Debug)]
pub struct Row {
    /// The keys down to its node.
    pub id: String,
    /// The indices down to it.
    pub way: Vec<usize>,
    /// The first line of its node.
    pub first: bool,
    pub line: Line,
}

/// Each node of `nodes` with its id, the ones it is in before it.
fn ids<'a, T>(nodes: &'a [Node<T>], parent: &str) -> Vec<(String, &'a Node<T>)> {
    let mut seen: HashMap<&str, usize> = HashMap::new();
    let id = |node: &'a Node<T>| {
        let n = seen.entry(&node.key).or_default();
        *n += 1;
        let again = if *n > 1 { format!("#{n}") } else { String::new() };
        (format!("{parent}{}{again}{IN}", node.key), node)
    };
    nodes.iter().map(id).collect()
}

/// The rows, without what is in the `closed` nodes.
pub fn rows<T>(nodes: &[Node<T>], closed: &HashSet<String>) -> Vec<Row> {
    let mut out = Vec::new();
    add(nodes, closed, "", &mut Vec::new(), "", &mut out);
    out
}

fn add<T>(
    nodes: &[Node<T>],
    closed: &HashSet<String>,
    parent: &str,
    way: &mut Vec<usize>,
    guides: &str,
    out: &mut Vec<Row>,
) {
    let top = way.is_empty();
    for (i, (id, node)) in ids(nodes, parent).into_iter().enumerate() {
        way.push(i);
        let last = i + 1 == nodes.len();
        let is_closed = closed.contains(&id);
        let own = if top {
            ""
        } else if last {
            LAST
        } else {
            MIDDLE
        };
        let below = if top {
            ""
        } else if last {
            NOTHING
        } else {
            THROUGH
        };
        let below = format!("{guides}{below}");
        for (n, line) in node.lines.iter().enumerate() {
            let mut spans = Vec::with_capacity(line.spans.len() + 3);
            let before = if n == 0 { format!(" {guides}{own}") } else { format!(" {below}") };
            spans.push(Span::hl(before, groups::MUTED));
            if !node.children.is_empty() {
                let icon = if n > 0 {
                    NOTHING
                } else if is_closed {
                    CLOSED
                } else {
                    OPEN
                };
                spans.push(Span::hl(icon, groups::MUTED));
            }
            spans.extend(line.spans.iter().cloned());
            if n == 0 && node.counted {
                spans.push(Span::hl(format!(" {}", node.count()), groups::ACCENT));
            }
            out.push(Row { id: id.clone(), way: way.clone(), first: n == 0, line: Line { spans } });
        }
        if !is_closed {
            add(&node.children, closed, &id, way, &below, out);
        }
        way.pop();
    }
}

/// The node at the end of `way`.
pub fn get<'a, T>(nodes: &'a [Node<T>], way: &[usize]) -> Option<&'a Node<T>> {
    let (&i, rest) = way.split_first()?;
    let node = nodes.get(i)?;
    if rest.is_empty() { Some(node) } else { get(&node.children, rest) }
}

/// The nodes that have others in them, and how deep each is.
pub fn parents<T>(nodes: &[Node<T>]) -> Vec<(String, usize)> {
    fn walk<T>(nodes: &[Node<T>], parent: &str, depth: usize, out: &mut Vec<(String, usize)>) {
        for (id, node) in ids(nodes, parent) {
            if !node.children.is_empty() {
                walk(&node.children, &id, depth + 1, out);
                out.push((id, depth));
            }
        }
    }
    let mut out = Vec::new();
    walk(nodes, "", 0, &mut out);
    out
}

/// The id of what `id` is in.
pub fn parent(id: &str) -> Option<&str> {
    let end = id.trim_end_matches(IN).rfind(IN)?;
    Some(&id[..=end])
}

/// The row of `id`, or of the closed node it is in.
pub fn find(rows: &[Row], id: &str) -> Option<usize> {
    let mut id = Some(id);
    while let Some(wanted) = id {
        if let Some(row) = rows.iter().position(|r| r.id == wanted) {
            return Some(row);
        }
        id = parent(wanted);
    }
    None
}

/// The items `keep` wants, and what they are in.
pub fn filter<T: Clone>(nodes: &[Node<T>], keep: &dyn Fn(&T) -> bool) -> Vec<Node<T>> {
    let one = |node: &Node<T>| {
        let children = filter(&node.children, keep);
        let wanted = node.item.as_ref().is_some_and(keep) || !children.is_empty();
        wanted.then(|| Node {
            key: node.key.clone(),
            lines: node.lines.clone(),
            counted: node.counted,
            item: node.item.clone(),
            children,
        })
    };
    nodes.iter().filter_map(one).collect()
}

/// The best of the items by `rank` (the lowest; `None`: not at all), by its
/// id. Of equal ones the innermost, then the first.
pub fn best<T, R: Ord>(nodes: &[Node<T>], rank: &dyn Fn(&T) -> Option<R>) -> Option<String> {
    fn walk<T, R: Ord>(
        nodes: &[Node<T>],
        parent: &str,
        rank: &dyn Fn(&T) -> Option<R>,
        found: &mut Option<(R, String)>,
    ) {
        for (id, node) in ids(nodes, parent) {
            walk(&node.children, &id, rank, found);
            if let Some(r) = node.item.as_ref().and_then(rank)
                && found.as_ref().is_none_or(|(best, _)| r < *best)
            {
                *found = Some((r, id));
            }
        }
    }
    let mut found = None;
    walk(nodes, "", rank, &mut found);
    found.map(|(_, id)| id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(key: &str, children: Vec<Node<u32>>) -> Node<u32> {
        Node { children, ..Node::new(key, vec![Line::raw(key)], key.len().try_into().ok()) }
    }

    fn sample() -> Vec<Node<u32>> {
        vec![
            Node::group("a", Line::raw("a"), vec![node("bb", vec![node("ccc", vec![])]), node("bb", vec![])]),
            node("d", vec![]),
        ]
    }

    fn text(rows: &[Row]) -> Vec<String> {
        rows.iter().map(|r| r.line.text()).collect()
    }

    #[test]
    fn rows_have_guides() {
        let all = rows(&sample(), &HashSet::new());
        assert_eq!(
            text(&all),
            [format!(" {OPEN}a 3"), format!(" ├╴{OPEN}bb"), " │ ╰╴ccc".into(), " ╰╴bb".into(), " d".into()]
        );
        assert_eq!(all[2].way, [0, 0, 0]);
        assert_eq!(get(&sample(), &all[2].way).unwrap().key, "ccc");
        // The same key twice isn't the same thing.
        assert_ne!(all[1].id, all[3].id);
    }

    #[test]
    fn a_text_of_more_lines_goes_on_below() {
        let more = |key: &str| Node::new(key, vec![Line::raw("one"), Line::raw("two")], Some(1));
        let nodes = vec![Node::group("a", Line::raw("a"), vec![more("x"), more("y")])];
        let all = rows(&nodes, &HashSet::new());
        assert_eq!(text(&all)[1..], [" ├╴one", " │ two", " ╰╴one", "   two"]);
        assert_eq!((all[1].first, all[2].first), (true, false));
        assert_eq!(all[1].id, all[2].id);
    }

    #[test]
    fn what_is_closed_is_not_shown() {
        let nodes = sample();
        let all = rows(&nodes, &HashSet::new());
        let closed = HashSet::from([all[0].id.clone()]);
        let less = rows(&nodes, &closed);
        assert_eq!(text(&less), [format!(" {CLOSED}a 3"), " d".into()]);
        // What is in it is found at it.
        assert_eq!(find(&less, &all[2].id), Some(0));
        assert_eq!(find(&less, &all[4].id), Some(1));
        assert_eq!(find(&less, "gone\u{1f}"), None);
    }

    #[test]
    fn parents_and_their_depth() {
        let nodes = sample();
        let all = rows(&nodes, &HashSet::new());
        assert_eq!(parents(&nodes), [(all[1].id.clone(), 1), (all[0].id.clone(), 0)]);
        assert_eq!(parent(&all[1].id), Some(all[0].id.as_str()));
        assert_eq!(parent(&all[0].id), None);
    }

    #[test]
    fn filtered_items_keep_what_they_are_in() {
        let found = filter(&sample(), &|n| *n == 3);
        assert_eq!(
            text(&rows(&found, &HashSet::new())),
            [format!(" {OPEN}a 2"), format!(" ╰╴{OPEN}bb"), "   ╰╴ccc".into()]
        );
        assert!(filter(&sample(), &|_| false).is_empty());
        assert_eq!(count(&sample()), 4);
    }

    #[test]
    fn the_best_is_the_innermost_of_equals() {
        let nodes = sample();
        let all = rows(&nodes, &HashSet::new());
        assert_eq!(best(&nodes, &|_| Some(0)), Some(all[2].id.clone()));
        assert_eq!(best(&nodes, &|n| (*n < 3).then_some(*n)), Some(all[4].id.clone()));
        assert_eq!(best(&nodes, &|_| None::<u32>), None);
    }
}
