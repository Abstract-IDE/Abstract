//! Whether a statement changes data: what a production connection asks
//! about before running (DBeaver's "confirm SQL execution"). A best guess
//! from the statement's first words, per kind of server; reads are never
//! asked about.

use crate::core::Kind;

/// SQL statements that write (`WITH … DELETE` included).
const SQL: &[&str] = &[
    "INSERT", "UPDATE", "DELETE", "MERGE", "UPSERT", "REPLACE", "DROP", "ALTER", "TRUNCATE", "CREATE", "RENAME",
    "GRANT", "REVOKE", "COPY", "CALL", "EXEC", "EXECUTE", "DO", "LOAD", "IMPORT", "VACUUM", "REINDEX", "CLUSTER",
    "COMMENT", "SECURITY", "REFRESH", "BATCH", "APPLY",
];

/// Redis commands that write.
const REDIS: &[&str] = &[
    "SET",
    "SETEX",
    "PSETEX",
    "SETNX",
    "SETRANGE",
    "MSET",
    "MSETNX",
    "GETSET",
    "GETDEL",
    "GETEX",
    "DEL",
    "UNLINK",
    "EXPIRE",
    "PEXPIRE",
    "EXPIREAT",
    "PEXPIREAT",
    "PERSIST",
    "RENAME",
    "RENAMENX",
    "MOVE",
    "COPY",
    "RESTORE",
    "MIGRATE",
    "APPEND",
    "INCR",
    "INCRBY",
    "INCRBYFLOAT",
    "DECR",
    "DECRBY",
    "HSET",
    "HSETNX",
    "HMSET",
    "HDEL",
    "HINCRBY",
    "HINCRBYFLOAT",
    "LPUSH",
    "LPUSHX",
    "RPUSH",
    "RPUSHX",
    "LPOP",
    "RPOP",
    "LREM",
    "LSET",
    "LTRIM",
    "LINSERT",
    "LMOVE",
    "BLMOVE",
    "RPOPLPUSH",
    "BLPOP",
    "BRPOP",
    "SADD",
    "SREM",
    "SPOP",
    "SMOVE",
    "SINTERSTORE",
    "SUNIONSTORE",
    "SDIFFSTORE",
    "ZADD",
    "ZREM",
    "ZINCRBY",
    "ZPOPMIN",
    "ZPOPMAX",
    "ZREMRANGEBYRANK",
    "ZREMRANGEBYSCORE",
    "ZREMRANGEBYLEX",
    "ZUNIONSTORE",
    "ZINTERSTORE",
    "XADD",
    "XDEL",
    "XTRIM",
    "XGROUP",
    "XACK",
    "XCLAIM",
    "XAUTOCLAIM",
    "PFADD",
    "PFMERGE",
    "GEOADD",
    "SETBIT",
    "BITOP",
    "FLUSHDB",
    "FLUSHALL",
    "PUBLISH",
    "SPUBLISH",
    "EVAL",
    "EVALSHA",
    "FCALL",
    "FUNCTION",
    "SCRIPT",
    "CONFIG",
    "JSON.SET",
    "JSON.DEL",
    "SWAPDB",
    "SHUTDOWN",
    "DEBUG",
    "CLUSTER",
    "REPLICAOF",
    "SLAVEOF",
];

/// MongoDB methods that write.
const MONGO: &[&str] = &[
    "insert",
    "update",
    "replace",
    "delete",
    "remove",
    "drop",
    "createindex",
    "dropindex",
    "renamecollection",
    "findoneandupdate",
    "findoneanddelete",
    "findoneandreplace",
    "bulkwrite",
    "createcollection",
    "dropdatabase",
    "runcommand",
];

/// Broker commands that write.
const BROKER: &[&str] = &[
    "produce", "publish", "pub", "create", "delete", "purge", "declare", "bind", "unbind", "commit", "put", "del",
    "js", "retain",
];

/// Whether `statement`, sent to a server of `kind`, likely changes data.
pub fn changes_data(kind: Kind, statement: &str) -> bool {
    let words: Vec<&str> = statement
        .split(|c: char| c.is_whitespace() || matches!(c, '(' | ';' | ','))
        .filter(|w| !w.is_empty())
        .collect();
    let Some(first) = words.first() else { return false };
    match kind {
        Kind::Sql | Kind::WideColumn => {
            let up = first.to_ascii_uppercase();
            if up == "WITH" {
                // A CTE that writes: its final statement.
                return words
                    .iter()
                    .any(|w| matches!(w.to_ascii_uppercase().as_str(), "INSERT" | "UPDATE" | "DELETE" | "MERGE"));
            }
            SQL.contains(&up.as_str())
        },
        Kind::KeyValue => {
            // `@<db> CMD` / `@host:port CMD`: the command after the prefix.
            let cmd = if first.starts_with('@') { words.get(1).copied().unwrap_or("") } else { first };
            REDIS.contains(&cmd.to_ascii_uppercase().as_str())
        },
        Kind::Document => {
            let lower = statement.to_ascii_lowercase();
            // Elasticsearch's console: anything but GET/HEAD, and reads sent as POST.
            if let Some(method) = ["put ", "post ", "delete "].iter().find(|m| lower.trim_start().starts_with(**m)) {
                let reads = ["_search", "_count", "_msearch", "_mget", "_explain", "_validate", "_field_caps", "_sql"];
                return *method != "post " || !reads.iter().any(|r| lower.contains(r));
            }
            // MongoDB: a writing method anywhere in the call chain.
            lower.split(['.', '(']).any(|part| MONGO.iter().any(|m| part.trim().starts_with(m)))
        },
        Kind::Broker => words.iter().take(2).any(|w| BROKER.contains(&w.to_ascii_lowercase().as_str())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_are_told_from_reads() {
        assert!(changes_data(Kind::Sql, "update users set a = 1"));
        assert!(changes_data(Kind::Sql, "WITH x AS (SELECT 1) DELETE FROM t"));
        assert!(!changes_data(Kind::Sql, "select * from users"));
        assert!(!changes_data(Kind::Sql, "WITH x AS (SELECT 1) SELECT * FROM x"));
        assert!(changes_data(Kind::KeyValue, "set k v"));
        assert!(changes_data(Kind::KeyValue, "@2 DEL k"));
        assert!(!changes_data(Kind::KeyValue, "HGETALL k"));
        assert!(changes_data(Kind::Document, "db.users.insertOne({a: 1})"));
        assert!(changes_data(Kind::Document, "DELETE /logs"));
        assert!(!changes_data(Kind::Document, "POST /logs/_search\n{}"));
        assert!(!changes_data(Kind::Document, "db.users.find({}).limit(5)"));
        assert!(changes_data(Kind::Broker, "produce orders {\"a\":1}"));
        assert!(changes_data(Kind::Broker, "kv put b k v"));
        assert!(!changes_data(Kind::Broker, "consume orders --from -5"));
    }
}
