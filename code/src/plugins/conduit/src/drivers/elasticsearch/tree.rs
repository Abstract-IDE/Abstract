//! The sidebar tree (indices → Fields / Aliases; Aliases, Data streams and
//! System folders) and completion items.

use std::collections::BTreeMap;

use crate::core::{Completion, CompletionKind, Node, NodeKind, Result};
use serde_json::Value as Json;

use crate::drivers::elasticsearch::client::Search;

/// The folder of dot-prefixed (system and hidden) indices.
const SYSTEM: &str = "System";
/// The cluster-wide aliases folder.
const ALIASES: &str = "Aliases";
const DATA_STREAMS: &str = "Data streams";
/// An index's folders.
const FIELDS: &str = "Fields";
/// The most fields an index's folder lists.
const MAX_FIELDS: usize = 2000;
/// The most completion items.
const MAX_COMPLETIONS: usize = 5000;

/// Common endpoints, for completion.
const ENDPOINTS: &[&str] = &[
    "_search",
    "_count",
    "_mapping",
    "_settings",
    "_stats",
    "_doc",
    "_create",
    "_update",
    "_bulk",
    "_msearch",
    "_delete_by_query",
    "_update_by_query",
    "_reindex",
    "_refresh",
    "_flush",
    "_forcemerge",
    "_analyze",
    "_explain",
    "_validate/query",
    "_field_caps",
    "_alias",
    "_aliases",
    "_cat/indices",
    "_cat/health",
    "_cat/nodes",
    "_cat/shards",
    "_cat/aliases",
    "_cat/count",
    "_cat/allocation",
    "_cat/templates",
    "_cat/thread_pool",
    "_cluster/health",
    "_cluster/state",
    "_cluster/settings",
    "_cluster/stats",
    "_nodes",
    "_nodes/stats",
    "_index_template",
    "_data_stream",
    "_tasks",
    "_snapshot",
    "_ingest/pipeline",
    "_sql",
    "_plugins/_sql",
];

/// Query DSL words, for completion.
const DSL: &[&str] = &[
    "query",
    "match_all",
    "match",
    "match_phrase",
    "multi_match",
    "term",
    "terms",
    "range",
    "exists",
    "prefix",
    "wildcard",
    "regexp",
    "bool",
    "must",
    "must_not",
    "should",
    "filter",
    "minimum_should_match",
    "query_string",
    "simple_query_string",
    "nested",
    "aggs",
    "aggregations",
    "size",
    "from",
    "sort",
    "_source",
    "fields",
    "highlight",
    "track_total_hits",
    "search_after",
    "date_histogram",
    "histogram",
    "avg",
    "sum",
    "min",
    "max",
    "cardinality",
    "value_count",
    "top_hits",
    "script",
    "mappings",
    "properties",
    "type",
    "settings",
    "number_of_shards",
    "number_of_replicas",
];

/// `GET /<index>/_search` for the first 50 documents.
fn search_query(index: &str) -> String {
    format!("GET /{index}/_search\n{{\n  \"size\": 50,\n  \"query\": {{ \"match_all\": {{}} }}\n}}")
}

impl Search {
    pub(crate) async fn tree(&self, path: &[String]) -> Result<Vec<Node>> {
        // Under System, the same levels as at the top.
        let path = match path {
            [first, rest @ ..] if first == SYSTEM && !rest.is_empty() => rest,
            _ => path,
        };
        match path {
            [] => self.roots().await,
            [folder] if folder == SYSTEM => self.indices(true).await,
            [folder] if folder == ALIASES => self.aliases(None).await,
            [folder] if folder == DATA_STREAMS => self.data_streams().await,
            [index] => Ok(vec![
                Node::branch(FIELDS, NodeKind::Folder).query(format!("GET /{index}/_mapping")),
                Node::branch(ALIASES, NodeKind::Folder).query(format!("GET /{index}/_alias")),
            ]),
            [index, folder] if folder == FIELDS => self.fields(index).await,
            [index, folder] if folder == ALIASES => self.aliases(Some(index)).await,
            _ => Ok(Vec::new()),
        }
    }

    async fn roots(&self) -> Result<Vec<Node>> {
        let mut nodes = self.indices(false).await?;
        nodes.push(Node::branch(ALIASES, NodeKind::Folder).query("GET /_cat/aliases?v"));
        // Data streams: Elasticsearch 7.9+, OpenSearch.
        if self
            .get_json("/_data_stream")
            .await
            .is_ok_and(|j| j["data_streams"].as_array().is_some_and(|a| !a.is_empty()))
        {
            nodes.push(Node::branch(DATA_STREAMS, NodeKind::Folder).query("GET /_data_stream"));
        }
        nodes.push(Node::branch(SYSTEM, NodeKind::Folder).detail("dot-prefixed indices"));
        Ok(nodes)
    }

    /// The indices, user ones or (with `system`) the dot-prefixed ones.
    async fn indices(&self, system: bool) -> Result<Vec<Node>> {
        let target =
            "/_cat/indices?format=json&h=index,health,status,docs.count,store.size&s=index&expand_wildcards=all";
        let rows = self.get_json(target).await?;
        Ok(rows
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| {
                let name = r["index"].as_str()?;
                if name.starts_with('.') != system {
                    return None;
                }
                let s = |k: &str| r[k].as_str().unwrap_or("");
                let mut detail = format!("{} docs", if s("docs.count").is_empty() { "?" } else { s("docs.count") });
                for part in [s("store.size"), s("health")] {
                    if !part.is_empty() {
                        detail.push_str(" · ");
                        detail.push_str(part);
                    }
                }
                if s("status") == "close" {
                    detail.push_str(" · closed");
                }
                Some(
                    Node::branch(name, NodeKind::Collection)
                        .detail(detail)
                        .query(search_query(name))
                        .action("Count", format!("GET /{name}/_count"))
                        .action("Mapping", format!("GET /{name}/_mapping"))
                        .action("Settings", format!("GET /{name}/_settings"))
                        .action("Stats", format!("GET /{name}/_stats")),
                )
            })
            .collect())
    }

    /// Aliases: every one (with its indices), or `index`'s.
    async fn aliases(&self, index: Option<&str>) -> Result<Vec<Node>> {
        // `_cat/aliases` has no index filter: every alias, filtered here.
        let rows = self.get_json("/_cat/aliases?format=json&h=alias,index&s=alias").await?;
        let mut by_alias: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for r in rows.as_array().into_iter().flatten() {
            if let (Some(a), Some(i)) = (r["alias"].as_str(), r["index"].as_str())
                && index.is_none_or(|want| want == i)
            {
                by_alias.entry(a.to_owned()).or_default().push(i.to_owned());
            }
        }
        Ok(by_alias
            .into_iter()
            .map(|(alias, indices)| {
                Node::leaf(&alias, NodeKind::View)
                    .detail(format!("→ {}", indices.join(", ")))
                    .query(search_query(&alias))
                    .action("Count", format!("GET /{alias}/_count"))
            })
            .collect())
    }

    async fn data_streams(&self) -> Result<Vec<Node>> {
        let j = self.get_json("/_data_stream").await?;
        Ok(j["data_streams"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|ds| {
                let name = ds["name"].as_str()?;
                let detail = format!(
                    "{} backing indices · {}",
                    ds["indices"].as_array().map_or(0, Vec::len),
                    ds["status"].as_str().unwrap_or("?").to_lowercase()
                );
                Some(
                    Node::leaf(name, NodeKind::Stream)
                        .detail(detail)
                        .query(search_query(name))
                        .action("Count", format!("GET /{name}/_count"))
                        .action("Stats", format!("GET /_data_stream/{name}/_stats")),
                )
            })
            .collect())
    }

    async fn fields(&self, index: &str) -> Result<Vec<Node>> {
        let mapping = self.get_json(&format!("/{index}/_mapping")).await?;
        let mut fields = Vec::new();
        for (_, m) in mapping.as_object().into_iter().flatten() {
            flatten(properties(&m["mappings"]), "", &mut fields);
        }
        fields.dedup_by(|a, b| a.0 == b.0);
        fields.truncate(MAX_FIELDS);
        Ok(fields.into_iter().map(|(path, ty)| Node::leaf(path, NodeKind::Column).detail(ty)).collect())
    }

    pub(crate) async fn complete(&self) -> Result<Vec<Completion>> {
        let mut out: Vec<Completion> = Vec::new();
        for m in crate::drivers::elasticsearch::console::METHODS {
            out.push(Completion::new(*m, CompletionKind::Keyword));
        }
        for e in ENDPOINTS {
            out.push(Completion::new(*e, CompletionKind::Command));
        }
        for w in DSL {
            out.push(Completion::new(*w, CompletionKind::Keyword));
        }
        let rows = self.get_json("/_cat/indices?format=json&h=index&s=index").await?;
        for r in rows.as_array().into_iter().flatten() {
            if let Some(i) = r["index"].as_str() {
                out.push(Completion::new(i, CompletionKind::Collection));
            }
        }
        if let Ok(rows) = self.get_json("/_cat/aliases?format=json&h=alias,index").await {
            for r in rows.as_array().into_iter().flatten() {
                if let Some(a) = r["alias"].as_str() {
                    out.push(Completion::new(a, CompletionKind::View).detail(r["index"].as_str().unwrap_or("")));
                }
            }
        }
        // Field names of the user indices.
        if let Ok(mapping) = self.get_json("/_mapping").await {
            let mut seen = std::collections::HashSet::new();
            for (index, m) in mapping.as_object().into_iter().flatten() {
                if index.starts_with('.') {
                    continue;
                }
                let mut fields = Vec::new();
                flatten(properties(&m["mappings"]), "", &mut fields);
                for (path, ty) in fields {
                    if out.len() >= MAX_COMPLETIONS {
                        return Ok(out);
                    }
                    if seen.insert(path.clone()) {
                        out.push(Completion::new(path, CompletionKind::Column).detail(ty));
                    }
                }
            }
        }
        out.truncate(MAX_COMPLETIONS);
        Ok(out)
    }
}

/// A mapping's `properties` (also under a pre-7 type name).
fn properties(mappings: &Json) -> &Json {
    if mappings.get("properties").is_some() {
        return &mappings["properties"];
    }
    match mappings.as_object().map(|o| o.values().collect::<Vec<_>>()).as_deref() {
        Some([only]) if only.get("properties").is_some() => &only["properties"],
        _ => &Json::Null,
    }
}

/// A mapping's fields as dotted paths with their types (objects and
/// multi-fields included: `name.keyword`).
pub(crate) fn flatten(props: &Json, prefix: &str, out: &mut Vec<(String, String)>) {
    for (name, def) in props.as_object().into_iter().flatten() {
        if out.len() >= MAX_COMPLETIONS {
            return;
        }
        let path = if prefix.is_empty() { name.clone() } else { format!("{prefix}.{name}") };
        let ty = def["type"].as_str().unwrap_or(if def.get("properties").is_some() { "object" } else { "?" });
        out.push((path.clone(), ty.to_owned()));
        if let Some(sub) = def.get("properties") {
            flatten(sub, &path, out);
        }
        if let Some(multi) = def.get("fields") {
            flatten(multi, &path, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn flattens_mappings() {
        let m = json!({"properties": {
            "title": {"type": "text", "fields": {"keyword": {"type": "keyword"}}},
            "author": {"properties": {"name": {"type": "keyword"}}},
            "tags": {"type": "nested", "properties": {"k": {"type": "long"}}},
        }});
        let mut out = Vec::new();
        flatten(properties(&m), "", &mut out);
        let got: Vec<(&str, &str)> = out.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
        assert_eq!(
            got,
            [
                ("author", "object"),
                ("author.name", "keyword"),
                ("tags", "nested"),
                ("tags.k", "long"),
                ("title", "text"),
                ("title.keyword", "keyword"),
            ]
        );
        // Elasticsearch 6: one type level.
        let old = json!({"_doc": {"properties": {"a": {"type": "long"}}}});
        let mut out = Vec::new();
        flatten(properties(&old), "", &mut out);
        assert_eq!(out, [("a".to_owned(), "long".to_owned())]);
    }

    #[test]
    fn index_query_is_a_console_request() {
        let r = crate::drivers::elasticsearch::console::parse(&search_query("logs")).unwrap();
        assert_eq!(r.path, "/logs/_search");
        assert_eq!(
            r.body,
            crate::drivers::elasticsearch::console::Body::Json(json!({"size": 50, "query": {"match_all": {}}}))
        );
    }
}
