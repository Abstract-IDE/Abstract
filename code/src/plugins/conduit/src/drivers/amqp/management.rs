//! RabbitMQ's management HTTP API: what AMQP itself can't list (queues,
//! exchanges, bindings, connections).

use std::time::Duration;

use crate::core::{Error, Result, Table, Value};
use serde_json::Value as Json;

use crate::drivers::amqp::options::Settings;

/// A client for one vhost's listings.
pub struct Management {
    http: reqwest::Client,
    base: String,
    user: String,
    password: String,
    vhost: String,
}

impl Management {
    /// A client for `settings`' management URL, `None` when it is off.
    pub fn new(settings: &Settings) -> Result<Option<Self>> {
        let Some(base) = &settings.management else { return Ok(None) };
        let http = reqwest::Client::builder()
            .tls_backend_preconfigured(Settings::http_tls_config()?)
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|e| Error::url(format!("management client: {e}")))?;
        Ok(Some(Self {
            http,
            base: base.clone(),
            user: settings.user.clone(),
            password: settings.password.clone(),
            vhost: settings.vhost.clone(),
        }))
    }

    /// The base URL (for messages).
    pub fn base(&self) -> &str {
        &self.base
    }

    /// GET `/api/<path>` as JSON.
    pub async fn get(&self, path: &str) -> Result<Json> {
        let url = format!("{}/api/{path}", self.base);
        let resp = self.http.get(&url).basic_auth(&self.user, Some(&self.password)).send().await.map_err(|e| {
            Error::query(format!(
                "the management API at {} is not reachable ({e}); set ?management=<url>, or ?management=off",
                self.base
            ))
        })?;
        let status = resp.status();
        let body = resp.bytes().await.map_err(|e| Error::query(format!("management API: {e}")))?;
        if !status.is_success() {
            let reason = serde_json::from_slice::<Json>(&body)
                .ok()
                .and_then(|j| j.get("reason").and_then(Json::as_str).map(str::to_owned))
                .unwrap_or_else(|| String::from_utf8_lossy(&body).chars().take(200).collect());
            return Err(Error::query(format!("management API {path}: {status} {reason}")));
        }
        serde_json::from_slice(&body).map_err(|e| Error::query(format!("management API {path}: not JSON ({e})")))
    }

    /// The vhost's queues.
    pub async fn queues(&self) -> Result<Vec<Json>> {
        let cols =
            "name,vhost,messages,messages_ready,messages_unacknowledged,consumers,state,type,durable,auto_delete";
        array(self.get(&format!("queues/{}?columns={cols}", enc(&self.vhost))).await?)
    }

    /// The vhost's exchanges.
    pub async fn exchanges(&self) -> Result<Vec<Json>> {
        array(
            self.get(&format!("exchanges/{}?columns=name,vhost,type,durable,auto_delete,internal", enc(&self.vhost)))
                .await?,
        )
    }

    /// The vhost's bindings, one queue's, or those from one exchange.
    pub async fn bindings(&self, queue: Option<&str>, exchange: Option<&str>) -> Result<Vec<Json>> {
        let path = match (queue, exchange) {
            (Some(q), _) => format!("queues/{}/{}/bindings", enc(&self.vhost), enc(q)),
            (None, Some(e)) => format!("exchanges/{}/{}/bindings/source", enc(&self.vhost), enc(e)),
            (None, None) => format!("bindings/{}", enc(&self.vhost)),
        };
        array(self.get(&path).await?)
    }

    /// The broker's connections (in this vhost).
    pub async fn connections(&self) -> Result<Vec<Json>> {
        array(self.get(&format!("vhosts/{}/connections", enc(&self.vhost))).await?)
    }
}

fn array(j: Json) -> Result<Vec<Json>> {
    match j {
        Json::Array(a) => Ok(a),
        other => Err(Error::query(format!(
            "management API: expected a list, got {}",
            other.to_string().chars().take(100).collect::<String>()
        ))),
    }
}

/// Percent-encode a path segment (vhost `/` is `%2F`).
pub fn enc(segment: &str) -> String {
    let mut out = String::new();
    for b in segment.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A field as a value: numbers and booleans as such, null when missing.
fn field(j: &Json, key: &str) -> Value {
    match j.get(key) {
        None | Some(Json::Null) => Value::Null,
        Some(Json::String(s)) => Value::Text(s.clone()),
        Some(Json::Bool(b)) => Value::Bool(*b),
        Some(Json::Number(n)) => n.as_i64().map(Value::Int).unwrap_or_else(|| Value::Float(n.as_f64().unwrap_or(0.0))),
        Some(other) => Value::Json(other.clone()),
    }
}

/// The `queues` table.
pub fn queues_table(queues: &[Json]) -> Table {
    let cols = ["name", "vhost", "messages", "ready", "unacked", "consumers", "state", "type", "durable"];
    let keys = [
        "name",
        "vhost",
        "messages",
        "messages_ready",
        "messages_unacknowledged",
        "consumers",
        "state",
        "type",
        "durable",
    ];
    let mut t = Table::new(cols).titled("queues");
    for q in queues {
        t.push(keys.iter().map(|k| field(q, k)).collect());
    }
    t
}

/// The `exchanges` table (the default exchange shown as `(default)`).
pub fn exchanges_table(exchanges: &[Json]) -> Table {
    let mut t = Table::new(["name", "type", "durable", "auto_delete", "internal"]).titled("exchanges");
    for e in exchanges {
        let name = e.get("name").and_then(Json::as_str).unwrap_or_default();
        t.push(vec![
            Value::text(if name.is_empty() { "(default)" } else { name }),
            field(e, "type"),
            field(e, "durable"),
            field(e, "auto_delete"),
            field(e, "internal"),
        ]);
    }
    t
}

/// The `bindings` table.
pub fn bindings_table(bindings: &[Json]) -> Table {
    let mut t =
        Table::new(["source", "destination", "destination_type", "routing_key", "arguments"]).titled("bindings");
    for b in bindings {
        let source = b.get("source").and_then(Json::as_str).unwrap_or_default();
        let args = b.get("arguments").filter(|a| a.as_object().is_some_and(|o| !o.is_empty())).cloned();
        t.push(vec![
            Value::text(if source.is_empty() { "(default)" } else { source }),
            field(b, "destination"),
            field(b, "destination_type"),
            field(b, "routing_key"),
            args.map(Value::Json).unwrap_or_default(),
        ]);
    }
    t
}

/// The `connections` table.
pub fn connections_table(conns: &[Json]) -> Table {
    let mut t = Table::new(["name", "user", "client", "state", "channels", "peer", "protocol"]).titled("connections");
    for c in conns {
        let client =
            c.pointer("/client_properties/connection_name").or_else(|| c.pointer("/client_properties/product"));
        let peer = match (c.get("peer_host").and_then(Json::as_str), c.get("peer_port").and_then(Json::as_u64)) {
            (Some(h), Some(p)) => Value::Text(format!("{h}:{p}")),
            _ => Value::Null,
        };
        t.push(vec![
            field(c, "name"),
            field(c, "user"),
            client.and_then(Json::as_str).map(Value::text).unwrap_or_default(),
            field(c, "state"),
            field(c, "channels"),
            peer,
            field(c, "protocol"),
        ]);
    }
    t
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn encoding() {
        assert_eq!(enc("/"), "%2F");
        assert_eq!(enc("my vhost"), "my%20vhost");
        assert_eq!(enc("a.b-c_d~"), "a.b-c_d~");
    }

    #[test]
    fn tables() {
        let q = queues_table(&[json!({"name": "jobs", "vhost": "/", "messages": 3, "messages_ready": 2,
            "messages_unacknowledged": 1, "consumers": 0, "state": "running", "type": "classic", "durable": true})]);
        assert_eq!(
            q.rows[0],
            vec![
                Value::text("jobs"),
                Value::text("/"),
                Value::Int(3),
                Value::Int(2),
                Value::Int(1),
                Value::Int(0),
                Value::text("running"),
                Value::text("classic"),
                Value::Bool(true),
            ]
        );
        let e = exchanges_table(&[json!({"name": "", "type": "direct", "durable": true})]);
        assert_eq!(e.rows[0][0], Value::text("(default)"));
        assert_eq!(e.rows[0][4], Value::Null);
        let b = bindings_table(&[json!({"source": "ex", "destination": "q", "destination_type": "queue",
            "routing_key": "rk", "arguments": {}})]);
        assert_eq!(
            b.rows[0],
            vec![Value::text("ex"), Value::text("q"), Value::text("queue"), Value::text("rk"), Value::Null]
        );
        let c = connections_table(&[json!({"name": "c", "user": "u", "client_properties": {"product": "lapin"},
            "peer_host": "1.2.3.4", "peer_port": 5, "state": "running", "channels": 1, "protocol": "AMQP 0-9-1"})]);
        assert_eq!(c.rows[0][2], Value::text("lapin"));
        assert_eq!(c.rows[0][5], Value::text("1.2.3.4:5"));
    }
}
