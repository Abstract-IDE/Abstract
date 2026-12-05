//! The sidebar tree and completions.
//!
//! ```text
//! server                      the server's INFO
//! Streams/                    (KV and object store streams left out)
//!   ORDERS/                   <CR>: the last 50 messages
//!     Consumers/  → each consumer
//!     Subjects/   → each subject (at most 200)   <CR>: its last 20 messages
//! KV buckets/
//!   config/                   <CR>: its keys
//!     some.key                <CR>: its value
//! Object stores/  → each store
//! ```
//!
//! Without JetStream, the tree is the server node and an info node saying so.

use crate::core::{Completion, CompletionKind, Error, Node, NodeKind, Result};
use serde_json::{Value as Json, json};

use crate::drivers::nats::{
    args::quote,
    command::VERBS,
    driver::NatsDriver,
    jetstream::{self as api, StreamRole},
};

/// The most subjects or keys listed under one node.
const MAX_CHILDREN: usize = 200;

/// The children of the node at `path`.
pub async fn children(d: &NatsDriver, path: &[String]) -> Result<Vec<Node>> {
    let path: Vec<&str> = path.iter().map(String::as_str).collect();
    match path.as_slice() {
        [] => roots(d).await,
        ["streams"] => {
            let streams = d.jetstream_streams().await?.unwrap_or_default();
            Ok(streams.iter().filter(|s| api::role(api::name(s)) == StreamRole::Plain).map(stream_node).collect())
        },
        ["streams", stream] => {
            let info = api::api(&d.js, &format!("STREAM.INFO.{stream}"), &Json::Null).await?;
            let s = quote(stream);
            Ok(vec![
                Node::branch("consumers", NodeKind::Folder)
                    .label("Consumers")
                    .detail(api::num(&info, "/state/consumer_count").to_string())
                    .query(format!("consumers {s}")),
                Node::branch("subjects", NodeKind::Folder)
                    .label("Subjects")
                    .detail(api::num(&info, "/state/num_subjects").to_string())
                    .query(format!("subjects {s}")),
            ])
        },
        ["streams", stream, "consumers"] => {
            let list = api::list_all(&d.js, &format!("CONSUMER.LIST.{stream}"), "consumers").await?;
            let s = quote(stream);
            Ok(list
                .iter()
                .map(|c| {
                    let name = c.get("name").and_then(Json::as_str).unwrap_or_default();
                    Node::leaf(name, NodeKind::ConsumerGroup)
                        .detail(format!("{} pending", api::num(c, "/num_pending")))
                        .query(format!("consumers {s}"))
                })
                .collect())
        },
        ["streams", stream, "subjects"] => {
            let info = api::api(&d.js, &format!("STREAM.INFO.{stream}"), &json!({"subjects_filter": ">"})).await?;
            let mut subjects = api::subject_counts(&info);
            subjects.sort();
            let s = quote(stream);
            let mut nodes: Vec<Node> = subjects
                .iter()
                .take(MAX_CHILDREN)
                .map(|(subject, n)| {
                    let q = quote(subject);
                    Node::leaf(subject.as_str(), NodeKind::Subject)
                        .detail(format!("{n} msgs"))
                        .query(format!("get {s} last --subject {q}"))
                        .action("Last 20 messages", format!("consume {s} --subject {q} --from -20 --limit 20"))
                        .action("Subscribe (follow)", format!("sub {q} --follow"))
                })
                .collect();
            if subjects.len() > MAX_CHILDREN {
                nodes.push(more(subjects.len() - MAX_CHILDREN, &format!("subjects {s}")));
            }
            Ok(nodes)
        },
        ["kv"] => {
            let streams = d.jetstream_streams().await?.unwrap_or_default();
            Ok(streams
                .iter()
                .filter_map(|info| match api::role(api::name(info)) {
                    StreamRole::Kv(bucket) => {
                        let b = quote(bucket);
                        Some(
                            Node::branch(bucket, NodeKind::Bucket)
                                .detail(format!("{} values", api::num(info, "/state/messages")))
                                .query(format!("kv keys {b}"))
                                .action("Info", format!("kv info {b}")),
                        )
                    },
                    _ => None,
                })
                .collect())
        },
        ["kv", bucket] => {
            let (keys, truncated) = d.keys(bucket, MAX_CHILDREN).await?;
            let b = quote(bucket);
            let mut nodes: Vec<Node> = keys
                .iter()
                .map(|k| {
                    let k_ = quote(k);
                    Node::leaf(k.as_str(), NodeKind::Key)
                        .query(format!("kv get {b} {k_}"))
                        .action("History", format!("kv history {b} {k_}"))
                })
                .collect();
            if truncated {
                nodes.push(
                    Node::leaf("…", NodeKind::Info)
                        .label(format!("more than {MAX_CHILDREN} keys"))
                        .query(format!("kv keys {b}")),
                );
            }
            Ok(nodes)
        },
        ["objects"] => {
            let streams = d.jetstream_streams().await?.unwrap_or_default();
            Ok(streams
                .iter()
                .filter_map(|info| match api::role(api::name(info)) {
                    StreamRole::Object(store) => Some(
                        Node::leaf(store, NodeKind::Bucket)
                            .detail(format!("{} bytes", api::num(info, "/state/bytes")))
                            .query(format!("stream {}", quote(api::name(info)))),
                    ),
                    _ => None,
                })
                .collect())
        },
        _ => Err(Error::other(format!("no such node: {}", path.join("/")))),
    }
}

/// The top level: the server, and JetStream's folders (or a note that it is
/// off).
async fn roots(d: &NatsDriver) -> Result<Vec<Node>> {
    let info = d.client.server_info();
    let server_label = if info.server_name.is_empty() { "server".to_owned() } else { info.server_name.clone() };
    let mut nodes = vec![
        Node::leaf("server", NodeKind::Server)
            .label(server_label)
            .detail(format!("NATS {}", info.version))
            .query("server")
            .action("JetStream account", "account"),
    ];
    let Some(streams) = d.jetstream_streams().await? else {
        nodes.push(Node::leaf("no-jetstream", NodeKind::Info).label("JetStream is not enabled"));
        return Ok(nodes);
    };
    let count = |want: fn(StreamRole<'_>) -> bool| streams.iter().filter(|s| want(api::role(api::name(s)))).count();
    nodes.push(
        Node::branch("streams", NodeKind::Folder)
            .label("Streams")
            .detail(count(|r| r == StreamRole::Plain).to_string())
            .query("streams"),
    );
    nodes.push(
        Node::branch("kv", NodeKind::Folder)
            .label("KV buckets")
            .detail(count(|r| matches!(r, StreamRole::Kv(_))).to_string())
            .query("kv"),
    );
    let objects = count(|r| matches!(r, StreamRole::Object(_)));
    if objects > 0 {
        nodes.push(Node::branch("objects", NodeKind::Folder).label("Object stores").detail(objects.to_string()));
    }
    Ok(nodes)
}

/// A stream under "Streams".
fn stream_node(info: &Json) -> Node {
    let name = api::name(info);
    let s = quote(name);
    Node::branch(name, NodeKind::Stream)
        .detail(format!("{} msgs", api::num(info, "/state/messages")))
        .query(format!("consume {s} --from -50 --limit 50"))
        .action("Info", format!("stream {s}"))
        .action("First 50 messages", format!("consume {s} --limit 50"))
        .action("Follow new messages", format!("consume {s} --from new --follow"))
        .action("Consumers", format!("consumers {s}"))
        .action("Subjects", format!("subjects {s}"))
        .action("Last message", format!("get {s} last"))
}

/// A node standing for `n` more items, running `query` on `<CR>`.
fn more(n: usize, query: &str) -> Node {
    Node::leaf("…", NodeKind::Info).label(format!("{n} more")).query(query)
}

/// The verbs, stream names and KV bucket names.
pub async fn completions(d: &NatsDriver) -> Result<Vec<Completion>> {
    let mut out: Vec<Completion> = VERBS
        .iter()
        .map(|(verb, usage)| Completion::new(*verb, CompletionKind::Command).detail(*usage))
        .collect();
    for sub in ["get", "put", "del", "keys", "history", "info"] {
        out.push(Completion::new(sub, CompletionKind::Keyword).detail("kv subcommand"));
    }
    for opt in ["--limit", "--timeout", "--follow", "--header", "--from", "--subject", "--queue", "--reply", "--js"] {
        out.push(Completion::new(opt, CompletionKind::Keyword));
    }
    if let Some(streams) = d.jetstream_streams().await? {
        for info in &streams {
            let name = api::name(info);
            out.push(match api::role(name) {
                StreamRole::Plain => Completion::new(name, CompletionKind::Topic).detail("stream"),
                StreamRole::Kv(b) => Completion::new(b, CompletionKind::Collection).detail("KV bucket"),
                StreamRole::Object(o) => Completion::new(o, CompletionKind::Collection).detail("object store"),
            });
        }
    }
    Ok(out)
}
