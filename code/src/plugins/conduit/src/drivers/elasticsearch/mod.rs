//! Conduit's driver for Elasticsearch and OpenSearch.
//!
//! Talks to the REST API over HTTP(S) and runs Kibana Dev Tools console
//! requests (`GET /logs/_search` and a JSON body). Search hits and `_cat`
//! listings come back as tables, everything else as JSON.

mod client;
mod config;
mod console;
mod info;
mod ordered;
mod render;
mod tls;
mod tree;

pub use info::DRIVER;
