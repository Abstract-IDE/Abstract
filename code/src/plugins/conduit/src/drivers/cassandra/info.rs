//! How Conduit knows this driver: [`DRIVER`].

use crate::core::{DriverInfo, Kind, StatementStyle};

use crate::drivers::cassandra::client;

/// Apache Cassandra and ScyllaDB over the CQL native protocol.
pub const DRIVER: DriverInfo = DriverInfo {
    name: "Cassandra / ScyllaDB",
    schemes: &["cassandra", "scylla", "scylladb", "cql"],
    kind: Kind::WideColumn,
    filetype: "sql",
    statements: StatementStyle::Sql,
    example: "cassandra://cassandra:cassandra@localhost:9042/my_keyspace",
    help: HELP,
    connect: client::connect,
};

const HELP: &str = "\
Cassandra / ScyllaDB: CQL statements separated by `;`.
SELECT … FROM ks.t WHERE …                 rows as a table, fetched page by page up to the row limit
INSERT / UPDATE / DELETE / BATCH           a status line (lightweight transactions show their [applied] row)
CREATE / ALTER / DROP …                    a status line
USE <keyspace>                             the keyspace for later statements on this connection
DESCRIBE KEYSPACES                         keyspace names
DESCRIBE TABLES                            the tables of the current keyspace (all user keyspaces when none)
DESCRIBE KEYSPACE [ks]                     the CQL that recreates a keyspace: types, tables, indexes, views
DESCRIBE TABLE [ks.]t   (or DESCRIBE t)    CREATE TABLE with its key, clustering order, main options and indexes
DESCRIBE TYPE [ks.]t                       CREATE TYPE
Values: integers as numbers (varint too when it fits), decimal exact, timestamps/dates/times ISO-8601, uuid/inet as text,
  blob as bytes, list/set/tuple as arrays, map and UDT as maps.
URL: cassandra://user:pass@h1:9042,h2:9042/keyspace (also scylla://); ?consistency=local_quorum, ?local_dc=dc1
  (or datacenter=), ?timeout=<seconds> (default 30); ?tls=true (web roots), ?ca=<pem file>, ?tls_insecure=true.";
