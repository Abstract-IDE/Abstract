//! The sidebar tree and completions, from the management API.
//!
//! ```text
//! Queues/        each queue (detail: messages)   <CR>: peek 20, requeued
//! Exchanges/     each exchange (detail: type)    <CR>: its bindings
//! Bindings       <CR>: every binding in the vhost
//! ```
//!
//! Every query a node offers leaves the broker as it was (peeks requeue).
//! Without the management API, the tree is one node saying why.

use crate::core::{Completion, CompletionKind, Error, Node, NodeKind, Result};
use serde_json::Value as Json;

use crate::drivers::amqp::{args::quote, command::VERBS, driver::AmqpDriver};

/// The children of the node at `path`.
pub async fn children(d: &AmqpDriver, path: &[String]) -> Result<Vec<Node>> {
    let path: Vec<&str> = path.iter().map(String::as_str).collect();
    let Some(m) = d.management.as_ref() else {
        return Ok(match path.as_slice() {
            [] => vec![Node::leaf("no-management", NodeKind::Info).label("management API off (?management=off)")],
            _ => Vec::new(),
        });
    };
    match path.as_slice() {
        [] => {
            let (queues, exchanges) = match tokio::try_join!(m.queues(), m.exchanges()) {
                Ok(both) => both,
                Err(e) => {
                    return Ok(vec![
                        Node::leaf("no-management", NodeKind::Info)
                            .label(format!("no listings: management API at {} unavailable", m.base()))
                            .detail(e.to_string()),
                    ]);
                },
            };
            Ok(vec![
                Node::branch("queues", NodeKind::Folder)
                    .label("Queues")
                    .detail(queues.len().to_string())
                    .query("queues"),
                Node::branch("exchanges", NodeKind::Folder)
                    .label("Exchanges")
                    .detail(exchanges.len().to_string())
                    .query("exchanges"),
                Node::leaf("bindings", NodeKind::Folder).label("Bindings").query("bindings"),
            ])
        },
        ["queues"] => Ok(m.queues().await?.iter().map(queue_node).collect()),
        ["exchanges"] => Ok(m
            .exchanges()
            .await?
            .iter()
            .filter_map(|e| {
                let name = e.get("name").and_then(Json::as_str).filter(|n| !n.is_empty())?;
                let kind = e.get("type").and_then(Json::as_str).unwrap_or_default();
                Some(
                    Node::leaf(name, NodeKind::Exchange)
                        .detail(kind)
                        .query(format!("bindings --exchange {}", quote(name))),
                )
            })
            .collect()),
        _ => Err(Error::other(format!("no such node: {}", path.join("/")))),
    }
}

/// A queue node: peek on `<CR>`, nothing destructive in its actions.
fn queue_node(q: &Json) -> Node {
    let name = q.get("name").and_then(Json::as_str).unwrap_or_default();
    let n = quote(name);
    let messages = q.get("messages").and_then(Json::as_u64).unwrap_or(0);
    Node::leaf(name, NodeKind::Queue)
        .detail(format!("{messages} msgs"))
        .query(format!("consume {n} --limit 20"))
        .action("Get one (requeued)", format!("get {n}"))
        .action("Bindings", format!("bindings {n}"))
        .action("Follow (requeued when stopped)", format!("consume {n} --follow"))
}

/// The verbs, and the queue and exchange names when the management API
/// answers.
pub async fn completions(d: &AmqpDriver) -> Result<Vec<Completion>> {
    let mut out: Vec<Completion> = VERBS
        .iter()
        .map(|(verb, usage)| Completion::new(*verb, CompletionKind::Command).detail(*usage))
        .collect();
    for word in ["queue", "exchange", "direct", "fanout", "topic", "headers"] {
        out.push(Completion::new(word, CompletionKind::Keyword));
    }
    for opt in [
        "--limit",
        "--timeout",
        "--follow",
        "--ack",
        "--requeue",
        "--header",
        "--content-type",
        "--persistent",
        "--durable",
        "--arg",
    ] {
        out.push(Completion::new(opt, CompletionKind::Keyword));
    }
    if let Some(m) = d.management.as_ref()
        && let Ok((queues, exchanges)) = tokio::try_join!(m.queues(), m.exchanges())
    {
        for q in &queues {
            if let Some(name) = q.get("name").and_then(Json::as_str) {
                out.push(Completion::new(name, CompletionKind::Queue));
            }
        }
        for e in &exchanges {
            if let Some(name) = e.get("name").and_then(Json::as_str).filter(|n| !n.is_empty()) {
                out.push(Completion::new(name, CompletionKind::Topic).detail("exchange"));
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn queue_nodes_are_safe() {
        let n = queue_node(&json!({"name": "my jobs", "messages": 4}));
        assert_eq!(n.detail.as_deref(), Some("4 msgs"));
        assert_eq!(n.query.as_deref(), Some("consume \"my jobs\" --limit 20"));
        for a in &n.actions {
            assert!(!a.query.contains("--ack") && !a.query.starts_with("purge") && !a.query.starts_with("delete"));
        }
    }
}
