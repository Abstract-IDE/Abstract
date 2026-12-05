//! The sidebar tree and completions.
//!
//! MQTT has no way to list topics, so the tree shows the topics seen while
//! listening briefly when a node is opened, one level at a time:
//!
//! ```text
//! Topics/              listens on # for 1.5 s
//!   sensors/           listens on sensors/# for 1.5 s
//!     t1               <CR>: sub sensors/t1 --limit 10 --timeout 5s
//! Broker ($SYS)/       the same under $SYS/# (# doesn't match $ topics)
//! ```

use std::{collections::BTreeMap, time::Duration};

use crate::core::{Completion, CompletionKind, Error, Node, NodeKind, Result, Value};

use crate::drivers::mqtt::{args::quote, command::VERBS, driver::MqttDriver, session::Incoming};

/// How long opening a node listens.
const TREE_WINDOW: Duration = Duration::from_millis(1500);
/// How long gathering topic completions listens.
const COMPLETION_WINDOW: Duration = Duration::from_secs(1);
/// The most messages one listen keeps.
const MAX_MESSAGES: usize = 5000;
/// The most nodes listed under one node.
const MAX_CHILDREN: usize = 200;
/// The most topics offered as completions.
const MAX_COMPLETIONS: usize = 500;

/// The children of the node at `path`.
pub async fn children(d: &MqttDriver, path: &[String]) -> Result<Vec<Node>> {
    let base: Vec<String> = match path.split_first() {
        None => {
            return Ok(vec![
                Node::branch("topics", NodeKind::Folder).label("Topics").query("topics"),
                Node::branch("$SYS", NodeKind::Folder).label("Broker ($SYS)").query("sys"),
            ]);
        },
        Some((root, rest)) if root == "topics" => rest.to_vec(),
        Some((root, rest)) if root == "$SYS" => {
            std::iter::once("$SYS".to_owned()).chain(rest.iter().cloned()).collect()
        },
        Some(_) => return Err(Error::other(format!("no such node: {}", path.join("/")))),
    };
    let filter = if base.is_empty() { "#".to_owned() } else { format!("{}/#", base.join("/")) };
    let seen = {
        let _turn = d.turn().await;
        d.listen(&filter, TREE_WINDOW, MAX_MESSAGES).await?
    };
    let levels = next_levels(&base, &seen);
    if levels.is_empty() {
        return Ok(vec![
            Node::leaf("none", NodeKind::Info).label(format!("no messages within {:.1}s", TREE_WINDOW.as_secs_f64())),
        ]);
    }
    let total = levels.len();
    let mut nodes: Vec<Node> =
        levels.into_iter().take(MAX_CHILDREN).map(|(seg, level)| level_node(&base, seg, &level)).collect();
    if total > MAX_CHILDREN {
        nodes.push(
            Node::leaf("…", NodeKind::Info)
                .label(format!("{} more", total - MAX_CHILDREN))
                .query(format!("topics {}", quote(&filter))),
        );
    }
    Ok(nodes)
}

/// What was seen one level below a node.
#[derive(Debug, Default, PartialEq)]
pub struct Level {
    /// The last payload on exactly this topic, if any.
    pub value: Option<Value>,
    pub retained: bool,
    /// Whether deeper topics were seen.
    pub deeper: bool,
}

/// The next level's segments under `base` among the topics `seen`, sorted.
pub fn next_levels(base: &[String], seen: &[Incoming]) -> BTreeMap<String, Level> {
    let mut out: BTreeMap<String, Level> = BTreeMap::new();
    for i in seen {
        let levels: Vec<&str> = i.message.source.split('/').collect();
        if levels.len() <= base.len() || levels[..base.len()].iter().zip(base).any(|(a, b)| a != b) {
            continue;
        }
        let level = out.entry(levels[base.len()].to_owned()).or_default();
        if levels.len() == base.len() + 1 {
            level.value = Some(i.message.payload.clone());
            level.retained |= i.retain;
        } else {
            level.deeper = true;
        }
    }
    out
}

/// The node for segment `seg` under `base`.
fn level_node(base: &[String], seg: String, level: &Level) -> Node {
    let full = base.iter().map(String::as_str).chain([seg.as_str()]).collect::<Vec<_>>().join("/");
    let topic = quote(&full);
    let below = quote(&format!("{full}/#"));
    let label = if seg.is_empty() { "(empty)".to_owned() } else { seg.clone() };
    let mut node = if level.deeper { Node::branch(seg, NodeKind::Topic) } else { Node::leaf(seg, NodeKind::Topic) };
    node = node.label(label);
    if let Some(v) = &level.value {
        let mut cell = v.cell();
        if cell.chars().count() > 40 {
            cell = cell.chars().take(39).chain(['…']).collect();
        }
        node = node.detail(if level.retained { format!("{cell} (retained)") } else { cell });
    }
    let watched = if level.value.is_some() { &topic } else { &below };
    node = node
        .query(format!("sub {watched} --limit 10 --timeout 5s"))
        .action("Follow", format!("sub {watched} --follow"))
        .action("Retained", format!("retained {watched}"));
    if level.deeper && level.value.is_some() {
        node = node.action("Everything below", format!("sub {below} --limit 50 --timeout 5s"));
    }
    node
}

/// The verbs, options and the topics seen in a brief listen on `#`.
pub async fn completions(d: &MqttDriver) -> Result<Vec<Completion>> {
    let mut out: Vec<Completion> = VERBS
        .iter()
        .map(|(verb, usage)| Completion::new(*verb, CompletionKind::Command).detail(*usage))
        .collect();
    for opt in ["--qos", "--retain", "--limit", "--timeout", "--follow", "--header", "--content-type"] {
        out.push(Completion::new(opt, CompletionKind::Keyword));
    }
    let seen = {
        let _turn = d.turn().await;
        d.listen("#", COMPLETION_WINDOW, MAX_MESSAGES).await?
    };
    let mut topics: Vec<&str> = seen.iter().map(|i| i.message.source.as_str()).collect();
    topics.sort_unstable();
    topics.dedup();
    out.extend(topics.into_iter().take(MAX_COMPLETIONS).map(|t| Completion::new(t, CompletionKind::Topic)));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use crate::core::Message;

    use super::*;

    fn inc(topic: &str, payload: &str, retain: bool) -> Incoming {
        Incoming { message: Message::new(topic, payload.as_bytes().to_vec()), retain }
    }

    #[test]
    fn levels() {
        let seen = [
            inc("a/b", "1", true),
            inc("a/b/c", "2", false),
            inc("a/d", "3", false),
            inc("a", "top", false),
            inc("x/y", "", false),
        ];
        let base = vec!["a".to_owned()];
        let lv = next_levels(&base, &seen);
        assert_eq!(lv.keys().collect::<Vec<_>>(), ["b", "d"]);
        assert_eq!(lv["b"], Level { value: Some(Value::text("1")), retained: true, deeper: true });
        assert_eq!(lv["d"], Level { value: Some(Value::text("3")), retained: false, deeper: false });
        let root = next_levels(&[], &seen);
        assert_eq!(root.keys().collect::<Vec<_>>(), ["a", "x"]);
        assert!(root["a"].deeper && root["a"].value.is_some());

        let n = level_node(&base, "b".into(), &lv["b"]);
        assert!(n.expandable);
        assert_eq!(n.detail.as_deref(), Some("1 (retained)"));
        assert_eq!(n.query.as_deref(), Some("sub a/b --limit 10 --timeout 5s"));
        assert!(n.actions.iter().any(|a| a.query == "sub a/b/# --limit 50 --timeout 5s"));
        let n = level_node(&[], "x".into(), &root["x"]);
        assert_eq!(n.query.as_deref(), Some("sub x/# --limit 10 --timeout 5s"));
        let spaced =
            level_node(&["my room".to_owned()], "t".into(), &Level { value: Some(Value::Null), ..Level::default() });
        assert_eq!(spaced.query.as_deref(), Some("sub \"my room/t\" --limit 10 --timeout 5s"));
    }
}
