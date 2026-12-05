//! Names offered for completion in query buffers: commands, options, topic
//! names and consumer group ids.

use crate::core::{Completion, CompletionKind, Result};

use crate::drivers::kafka::{
    admin,
    client::Client,
    command::{COMMANDS, syntax},
};

/// Options and keywords offered for completion.
const KEYWORDS: &[&str] = &[
    "--from",
    "--partition",
    "--limit",
    "--follow",
    "--timeout",
    "--key",
    "--header",
    "--partitions",
    "--replication",
    "--config",
    "--to",
    "--broker",
    "beginning",
    "end",
    "topic",
    "group",
];

/// Commands, options, topic names and consumer group ids.
pub(crate) async fn completions(client: &Client) -> Result<Vec<Completion>> {
    let mut out: Vec<Completion> = COMMANDS
        .iter()
        .map(|(verb, syntax, _)| Completion::new(*verb, CompletionKind::Command).detail(*syntax))
        .collect();
    for (alias, verb) in [
        ("subscribe", "consume"),
        ("sub", "consume"),
        ("publish", "produce"),
        ("pub", "produce"),
        ("partitions", "describe"),
        ("cluster", "brokers"),
    ] {
        out.push(Completion::new(alias, CompletionKind::Command).detail(syntax(verb)));
    }
    out.extend(KEYWORDS.iter().map(|k| Completion::new(*k, CompletionKind::Keyword)));
    let topology = client.topology(None).await?;
    for (name, t) in admin::sorted_topics(&topology) {
        out.push(Completion::new(name, CompletionKind::Topic).detail(format!("{} partitions", t.partitions.len())));
    }
    // Groups need every broker; completions still work without them.
    if let Ok((groups, _)) = admin::list_groups(client).await {
        out.extend(groups.into_iter().map(|g| Completion::new(g.id, CompletionKind::Key).detail("consumer group")));
    }
    Ok(out)
}
