//! Conduit's driver for MongoDB.
//!
//! Connects with the official driver (`mongodb://`, `mongodb+srv://`) and
//! runs a mongosh-like subset parsed here, without a JavaScript engine:
//! `show dbs`, `use <db>`, `db.<coll>.find(…).sort(…).limit(…)`,
//! `aggregate([…])`, the CRUD and index methods, `db.runCommand({…})`.
//! Documents come back as tables (one column per top-level field), single
//! documents and command replies as relaxed Extended JSON.

mod client;
mod command;
mod convert;
mod error;
mod fields;
mod info;
mod run;
mod syntax;
mod tree;

pub use info::DRIVER;
