//! The connection: an HTTP client for one cluster node.

use crate::core::{Completion, ConnUrl, ConnectFuture, Driver, Error, Exec, Node, Result, async_trait};
use reqwest::{
    Method,
    header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue},
};
use serde_json::Value as Json;

use crate::drivers::elasticsearch::{
    config::Config,
    console::{self, Body, Request},
    render, tls,
};

/// A connection to an Elasticsearch or OpenSearch cluster.
pub(crate) struct Search {
    http: reqwest::Client,
    /// The node it talks to (`http://h:9200`).
    base: String,
    basic: Option<(String, String)>,
    /// `"Elasticsearch 8.15.0"`, `"OpenSearch 2.17.1"`.
    pub(crate) version: String,
}

/// Connect to `url`: the first of its hosts that answers `GET /`.
pub(crate) fn connect(url: ConnUrl) -> ConnectFuture {
    Box::pin(async move {
        let driver: Box<dyn Driver> = Box::new(Search::connect(&url).await?);
        Ok(driver)
    })
}

impl Search {
    async fn connect(url: &ConnUrl) -> Result<Self> {
        let config = Config::from_url(url)?;
        let mut headers = HeaderMap::new();
        if let Some(key) = &config.api_key {
            let value = HeaderValue::from_str(&format!("ApiKey {key}")).map_err(|_| Error::url("bad api_key"))?;
            headers.insert(AUTHORIZATION, value);
        }
        let http = reqwest::Client::builder()
            .default_headers(headers)
            .timeout(config.timeout)
            .tls_backend_preconfigured(tls::client_config(&config)?)
            .user_agent("conduit")
            .build()
            .map_err(|e| Error::connection(chain(&e)))?;
        let mut last = Error::url("no host");
        for base in &config.bases {
            let mut conn =
                Self { http: http.clone(), base: base.clone(), basic: config.basic.clone(), version: String::new() };
            match conn.get_json("/").await {
                Ok(info) => {
                    let v = &info["version"];
                    let product = match v["distribution"].as_str() {
                        Some("opensearch") => "OpenSearch",
                        _ => "Elasticsearch",
                    };
                    conn.version = format!("{product} {}", v["number"].as_str().unwrap_or("?"));
                    return Ok(conn);
                },
                Err(Error::Query(m)) => last = Error::Connection(m),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    /// Send `method target` with `body`; the status and the response text.
    pub(crate) async fn send(&self, method: &str, target: &str, body: Option<(String, &str)>) -> Result<(u16, String)> {
        let method = Method::from_bytes(method.as_bytes()).map_err(|_| Error::parse(format!("bad method {method}")))?;
        let mut req = self.http.request(method, format!("{}{target}", self.base));
        if let Some((user, pass)) = &self.basic {
            req = req.basic_auth(user, Some(pass));
        }
        if let Some((text, content_type)) = body {
            req = req.header(CONTENT_TYPE, content_type).body(text);
        }
        let resp = req.send().await.map_err(|e| {
            if e.is_timeout() {
                Error::query(format!("timed out: {}", chain(&e)))
            } else {
                Error::connection(chain(&e))
            }
        })?;
        let status = resp.status().as_u16();
        let text = resp.text().await.map_err(|e| Error::connection(chain(&e)))?;
        if status == 401 {
            return Err(Error::connection(format!("401 Unauthorized: {}", text.trim())));
        }
        Ok((status, text))
    }

    /// `GET target` as JSON; a failed status as a query error.
    pub(crate) async fn get_json(&self, target: &str) -> Result<Json> {
        let (status, text) = self.send("GET", target, None).await?;
        if status >= 400 {
            return Err(render::error(status, &text));
        }
        serde_json::from_str(&text).map_err(|e| Error::query(format!("GET {target}: not JSON: {e}")))
    }
}

/// An error with its sources (`error sending request: … connection refused`).
fn chain(e: &dyn std::error::Error) -> String {
    let mut text = e.to_string();
    let mut source = e.source();
    while let Some(s) = source {
        let s_text = s.to_string();
        if !text.contains(&s_text) {
            text.push_str(": ");
            text.push_str(&s_text);
        }
        source = s.source();
    }
    text
}

#[async_trait]
impl Driver for Search {
    async fn execute(&self, statement: &str, exec: &Exec) -> Result<()> {
        let mut req: Request = console::parse(statement)?;
        // `_cat` APIs answer tables as JSON when asked.
        let cat = req.is_cat() && req.param("format").is_none() && req.param("help").is_none();
        if cat {
            req.query.push(("format".into(), "json".into()));
        }
        if req.method == "GET" && matches!(req.body, Body::NdJson(_)) {
            // `GET _msearch` with a body: proxies drop GET bodies.
            req.method = "POST".into();
        }
        let (status, text) = self.send(&req.method, &req.target(), req.body_bytes()).await?;
        if render::is_error(status, &text) {
            return Err(render::error(status, &text));
        }
        if req.method == "HEAD" {
            exec.sink.emit(crate::core::Output::status(if status == 200 {
                "200 OK (exists)"
            } else {
                "404 Not Found"
            }));
            return Ok(());
        }
        for out in render::response(status, &text, cat, exec.max_rows) {
            if !exec.sink.emit(out) {
                break;
            }
        }
        Ok(())
    }

    async fn children(&self, path: &[String]) -> Result<Vec<Node>> {
        self.tree(path).await
    }

    async fn completions(&self) -> Result<Vec<Completion>> {
        self.complete().await
    }
}
