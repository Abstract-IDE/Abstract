//! What the driver knows about commands: their names (for completion when
//! the server won't say), which ones need a connection of their own, which
//! ones it can't run, and how to write an argument back as input.

/// The commands completed when the server doesn't answer `COMMAND DOCS`
/// (an old server, or an ACL forbidding it): name and syntax.
pub const STATIC: &[(&str, &str)] = &[
    ("APPEND", "key value"),
    ("AUTH", "[username] password"),
    ("BITCOUNT", "key [start end [BYTE|BIT]]"),
    ("BLMOVE", "source destination LEFT|RIGHT LEFT|RIGHT timeout"),
    ("BLPOP", "key [key ...] timeout"),
    ("BRPOP", "key [key ...] timeout"),
    ("BZPOPMAX", "key [key ...] timeout"),
    ("BZPOPMIN", "key [key ...] timeout"),
    ("CLIENT INFO", ""),
    ("CLIENT LIST", "[TYPE NORMAL|MASTER|REPLICA|PUBSUB] [ID id ...]"),
    ("CLUSTER INFO", ""),
    ("CLUSTER NODES", ""),
    ("CLUSTER SHARDS", ""),
    ("CLUSTER SLOTS", ""),
    ("CONFIG GET", "parameter [parameter ...]"),
    ("CONFIG SET", "parameter value [parameter value ...]"),
    ("COPY", "source destination [DB db] [REPLACE]"),
    ("DBSIZE", ""),
    ("DECR", "key"),
    ("DECRBY", "key decrement"),
    ("DEL", "key [key ...]"),
    ("DUMP", "key"),
    ("ECHO", "message"),
    ("EVAL", "script numkeys [key ...] [arg ...]"),
    ("EVALSHA", "sha1 numkeys [key ...] [arg ...]"),
    ("EXISTS", "key [key ...]"),
    ("EXPIRE", "key seconds [NX|XX|GT|LT]"),
    ("EXPIREAT", "key unix-time-seconds [NX|XX|GT|LT]"),
    ("FLUSHALL", "[ASYNC|SYNC]"),
    ("FLUSHDB", "[ASYNC|SYNC]"),
    ("GEOADD", "key [NX|XX] [CH] longitude latitude member [...]"),
    ("GEODIST", "key member1 member2 [M|KM|FT|MI]"),
    ("GEOPOS", "key [member ...]"),
    ("GEOSEARCH", "key FROMMEMBER member|FROMLONLAT lon lat BYRADIUS r unit|BYBOX w h unit [...]"),
    ("GET", "key"),
    ("GETDEL", "key"),
    ("GETEX", "key [EX seconds|PX ms|EXAT t|PXAT t|PERSIST]"),
    ("GETRANGE", "key start end"),
    ("HDEL", "key field [field ...]"),
    ("HEXISTS", "key field"),
    ("HGET", "key field"),
    ("HGETALL", "key"),
    ("HINCRBY", "key field increment"),
    ("HKEYS", "key"),
    ("HLEN", "key"),
    ("HMGET", "key field [field ...]"),
    ("HRANDFIELD", "key [count [WITHVALUES]]"),
    ("HSCAN", "key cursor [MATCH pattern] [COUNT count] [NOVALUES]"),
    ("HSET", "key field value [field value ...]"),
    ("HSETNX", "key field value"),
    ("HSTRLEN", "key field"),
    ("HVALS", "key"),
    ("INCR", "key"),
    ("INCRBY", "key increment"),
    ("INCRBYFLOAT", "key increment"),
    ("INFO", "[section [section ...]]"),
    ("KEYS", "pattern"),
    ("LASTSAVE", ""),
    ("LINDEX", "key index"),
    ("LINSERT", "key BEFORE|AFTER pivot element"),
    ("LLEN", "key"),
    ("LMOVE", "source destination LEFT|RIGHT LEFT|RIGHT"),
    ("LPOP", "key [count]"),
    ("LPOS", "key element [RANK rank] [COUNT n] [MAXLEN len]"),
    ("LPUSH", "key element [element ...]"),
    ("LRANGE", "key start stop"),
    ("LREM", "key count element"),
    ("LSET", "key index element"),
    ("LTRIM", "key start stop"),
    ("MEMORY USAGE", "key [SAMPLES count]"),
    ("MGET", "key [key ...]"),
    ("MONITOR", ""),
    ("MSET", "key value [key value ...]"),
    ("OBJECT ENCODING", "key"),
    ("OBJECT FREQ", "key"),
    ("OBJECT IDLETIME", "key"),
    ("PERSIST", "key"),
    ("PEXPIRE", "key milliseconds [NX|XX|GT|LT]"),
    ("PFADD", "key [element ...]"),
    ("PFCOUNT", "key [key ...]"),
    ("PING", "[message]"),
    ("PSUBSCRIBE", "pattern [pattern ...]"),
    ("PTTL", "key"),
    ("PUBLISH", "channel message"),
    ("PUBSUB CHANNELS", "[pattern]"),
    ("PUBSUB NUMSUB", "[channel ...]"),
    ("RANDOMKEY", ""),
    ("RENAME", "key newkey"),
    ("RPOP", "key [count]"),
    ("RPUSH", "key element [element ...]"),
    ("SADD", "key member [member ...]"),
    ("SCAN", "cursor [MATCH pattern] [COUNT count] [TYPE type]"),
    ("SCARD", "key"),
    ("SDIFF", "key [key ...]"),
    ("SELECT", "index"),
    ("SET", "key value [NX|XX] [GET] [EX seconds|PX ms|EXAT t|PXAT t|KEEPTTL]"),
    ("SETEX", "key seconds value"),
    ("SETNX", "key value"),
    ("SINTER", "key [key ...]"),
    ("SISMEMBER", "key member"),
    ("SLOWLOG GET", "[count]"),
    ("SMEMBERS", "key"),
    ("SMISMEMBER", "key member [member ...]"),
    ("SPOP", "key [count]"),
    ("SPUBLISH", "shardchannel message"),
    ("SRANDMEMBER", "key [count]"),
    ("SREM", "key member [member ...]"),
    ("SSCAN", "key cursor [MATCH pattern] [COUNT count]"),
    ("SSUBSCRIBE", "shardchannel [shardchannel ...]"),
    ("STRLEN", "key"),
    ("SUBSCRIBE", "channel [channel ...]"),
    ("SUNION", "key [key ...]"),
    ("TIME", ""),
    ("TOUCH", "key [key ...]"),
    ("TTL", "key"),
    ("TYPE", "key"),
    ("UNLINK", "key [key ...]"),
    ("XACK", "key group id [id ...]"),
    ("XADD", "key [NOMKSTREAM] [MAXLEN|MINID [=|~] threshold] *|id field value [...]"),
    ("XDEL", "key id [id ...]"),
    ("XGROUP CREATE", "key group id|$ [MKSTREAM]"),
    ("XINFO GROUPS", "key"),
    ("XINFO STREAM", "key [FULL [COUNT count]]"),
    ("XLEN", "key"),
    ("XPENDING", "key group [[IDLE min] start end count [consumer]]"),
    ("XRANGE", "key start end [COUNT count]"),
    ("XREAD", "[COUNT count] [BLOCK ms] STREAMS key [key ...] id [id ...]"),
    ("XREADGROUP", "GROUP group consumer [COUNT count] [BLOCK ms] [NOACK] STREAMS key [...] id [...]"),
    ("XREVRANGE", "key end start [COUNT count]"),
    ("XTRIM", "key MAXLEN|MINID [=|~] threshold [LIMIT count]"),
    ("ZADD", "key [NX|XX] [GT|LT] [CH] [INCR] score member [score member ...]"),
    ("ZCARD", "key"),
    ("ZCOUNT", "key min max"),
    ("ZINCRBY", "key increment member"),
    ("ZPOPMAX", "key [count]"),
    ("ZPOPMIN", "key [count]"),
    ("ZRANGE", "key start stop [BYSCORE|BYLEX] [REV] [LIMIT offset count] [WITHSCORES]"),
    ("ZRANGEBYSCORE", "key min max [WITHSCORES] [LIMIT offset count]"),
    ("ZRANK", "key member [WITHSCORE]"),
    ("ZREM", "key member [member ...]"),
    ("ZREVRANGE", "key start stop [WITHSCORES]"),
    ("ZSCAN", "key cursor [MATCH pattern] [COUNT count]"),
    ("ZSCORE", "key member"),
];

/// The driver's own commands: name, syntax and what they do (completion
/// and `:DB help`).
pub const SPECIAL: &[(&str, &str, &str)] = &[
    ("show", "key", "the key's value, whatever its type (GET, HGETALL, LRANGE, ZRANGE, XRANGE, JSON.GET…)"),
    ("find", "pattern [TYPE type]", "every key matching pattern (a full SCAN, every master in a cluster)"),
    ("SUBSCRIBE", "channel [channel ...]", "stream the channels' messages until stopped"),
    ("PSUBSCRIBE", "pattern [pattern ...]", "stream messages of channels matching the patterns"),
    ("SSUBSCRIBE", "shardchannel [...]", "stream sharded channels' messages (cluster)"),
    ("MONITOR", "", "stream every command the server runs (every master in a cluster)"),
];

/// Command words that take a subcommand (`CONFIG GET`, `CLUSTER NODES`).
const CONTAINERS: &[&str] = &[
    "ACL", "CLIENT", "CLUSTER", "COMMAND", "CONFIG", "FUNCTION", "LATENCY", "MEMORY", "MODULE", "OBJECT", "PUBSUB",
    "SCRIPT", "SLOWLOG", "XGROUP", "XINFO",
];

/// The command's name as Redis documents it, uppercase: `"GET"`,
/// `"CONFIG GET"` for container commands.
pub fn name(words: &[String]) -> String {
    let first = words.first().map(|w| w.to_ascii_uppercase()).unwrap_or_default();
    match words.get(1) {
        Some(sub) if CONTAINERS.contains(&first.as_str()) => format!("{first} {}", sub.to_ascii_uppercase()),
        _ => first,
    }
}

/// Whether the arguments hold `flag` (any case).
pub fn has_flag(words: &[String], flag: &str) -> bool {
    words.iter().skip(1).any(|w| w.eq_ignore_ascii_case(flag))
}

/// Whether the command may block its connection for a while (it then gets a
/// connection of its own, so the sidebar and other runs aren't stuck behind
/// it).
pub fn is_blocking(words: &[String]) -> bool {
    match name(words).as_str() {
        "BLPOP" | "BRPOP" | "BLMOVE" | "BRPOPLPUSH" | "BLMPOP" | "BZPOPMIN" | "BZPOPMAX" | "BZMPOP" | "WAIT"
        | "WAITAOF" => true,
        "XREAD" | "XREADGROUP" => has_flag(words, "BLOCK"),
        _ => false,
    }
}

/// Why the command can't run here, if it can't: it would change the state of
/// a connection other runs share.
pub fn refused(words: &[String]) -> Option<&'static str> {
    Some(match name(words).as_str() {
        "HELLO" => "HELLO would change the shared connection's protocol: use ?protocol=resp3 in the URL",
        "RESET" | "QUIT" => "the connection is shared: reconnect instead",
        "CLIENT REPLY" => "CLIENT REPLY would desynchronize the shared connection",
        "SYNC" | "PSYNC" | "REPLCONF" => "replication commands aren't for a console",
        "UNSUBSCRIBE" | "PUNSUBSCRIBE" | "SUNSUBSCRIBE" => {
            "not subscribed: SUBSCRIBE runs as a live stream, stop the run to unsubscribe"
        },
        _ => return None,
    })
}

/// `arg` written back so [`crate::core::split::words`] reads it unchanged:
/// as is when it is plain, else double-quoted with escapes.
pub fn quote(arg: &str) -> String {
    let plain =
        !arg.is_empty() && !arg.starts_with(['"', '\'']) && !arg.chars().any(|c| c.is_whitespace() || c.is_control());
    if plain {
        return arg.to_owned();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    for c in arg.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `s` with glob characters escaped, for a `MATCH` pattern.
pub fn glob_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '*' | '?' | '[' | ']' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use crate::core::split::words;

    use super::*;

    fn w(s: &str) -> Vec<String> {
        words(s).unwrap()
    }

    #[test]
    fn names_and_flags() {
        assert_eq!(name(&w("config get maxmemory")), "CONFIG GET");
        assert_eq!(name(&w("get config")), "GET");
        assert_eq!(name(&w("cluster")), "CLUSTER");
        assert!(has_flag(&w("zrange k 0 -1 withscores"), "WITHSCORES"));
        assert!(!has_flag(&w("withscores k"), "WITHSCORES"));
        assert!(is_blocking(&w("blpop q 0")));
        assert!(is_blocking(&w("XREAD BLOCK 0 STREAMS s $")));
        assert!(!is_blocking(&w("XREAD STREAMS s 0")));
        assert!(refused(&w("hello 3")).is_some());
        assert!(refused(&w("get k")).is_none());
    }

    #[test]
    fn quoting_round_trips() {
        for arg in
            ["plain", "user:1", "with space", "", "tab\there", "quo\"te", "back\\slash", "'single", "\u{1}x", "é ü"]
        {
            let q = quote(arg);
            assert_eq!(words(&format!("GET {q}")).unwrap(), vec!["GET".to_owned(), arg.to_owned()], "{arg:?} as {q}");
        }
        assert_eq!(quote("user:1"), "user:1");
        assert_eq!(glob_escape("a*b?[c]\\"), "a\\*b\\?\\[c\\]\\\\");
    }
}
