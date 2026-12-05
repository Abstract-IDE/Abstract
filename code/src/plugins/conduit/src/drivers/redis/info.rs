//! How the driver describes itself to the plugin.

use crate::core::{ConnUrl, ConnectFuture, Driver, DriverInfo, Kind, StatementStyle};

use crate::drivers::redis::driver::RedisDriver;

/// Redis, Valkey and KeyDB: one server, a cluster, or a master found through
/// Sentinels.
pub const DRIVER: DriverInfo = DriverInfo {
    name: "Redis",
    schemes: &[
        "redis",
        "rediss",
        "redis+cluster",
        "rediss+cluster",
        "redis+sentinel",
        "rediss+sentinel",
        "redis+unix",
        "valkey",
        "valkeys",
        "valkey+cluster",
        "valkeys+cluster",
        "valkey+sentinel",
        "valkeys+sentinel",
        "valkey+unix",
    ],
    kind: Kind::KeyValue,
    filetype: "redis",
    statements: StatementStyle::Line,
    example: "redis://:password@localhost:6379/0",
    help: HELP,
    connect,
};

fn connect(url: ConnUrl) -> ConnectFuture {
    Box::pin(async move { RedisDriver::connect(url).await.map(|d| Box::new(d) as Box<dyn Driver>) })
}

const HELP: &str = "\
Redis: one command per line, quoted like redis-cli (\"a b\\n\", 'it\\'s'). Any Redis command works;
replies show as statuses, tables (hashes, sorted sets, streams, scans, CONFIG GET, CLIENT LIST,
CLUSTER NODES/SLOTS/SHARDS/INFO…), text (INFO) or pretty JSON.

Driver commands
  show <key>                       the key's value by its type: GET, HGETALL, LRANGE, SMEMBERS (SSCAN),
                                   ZRANGE WITHSCORES, XRANGE, JSON.GET; with its length and TTL
  find <pattern> [TYPE <type>]     every matching key (a full SCAN; every master in a cluster)
  SUBSCRIBE <channel> [...]        stream the channels' messages until the run is stopped
  PSUBSCRIBE <pattern> [...]       stream messages of channels matching the patterns
  SSUBSCRIBE <shardchannel> [...]  stream sharded channels' messages (cluster)
  MONITOR                          stream every command the server runs (every master in a cluster)
  SELECT <db>                      switch the console's database (kept for the next commands)
  @<db> <command>                  run one command on database <db> without switching
  @<host>:<port> <command>         run one command on one cluster node

Cluster
  Commands are routed by key (MOVED/ASK handled). KEYS, SCAN (scanned to the end, the cursor is
  ignored), DBSIZE, INFO and PING run on every master and show which node answered. Only database 0;
  no MULTI/EXEC.

Blocking commands (BLPOP, BRPOP, BLMOVE, BZPOPMIN, XREAD … BLOCK, WAIT…) get a connection of their own.
Not allowed (they would break the shared connection): HELLO, RESET, QUIT, CLIENT REPLY, SYNC, PSYNC.

URLs
  redis://[user][:password]@host[:port][/db]        rediss:// for TLS; valkey://, valkeys:// too
  redis+cluster://[:password@]h1:7000,h2:7001        cluster seeds
  redis+sentinel://[:password@]s1:26379,s2/master[/db]   or ?service=master
  redis+unix:///path/to/redis.sock[?db=n]
Parameters
  timeout=10s  insecure (skip certificate checks)  tls_ca=<pem>  tls_cert=<pem>&tls_key=<pem>
  readonly (cluster: read from replicas; sentinel: connect to a replica)  protocol=resp3
  cluster=false (don't switch a plain URL to cluster mode on a cluster node)  delimiter=:  db=<n>
  sentinel_user=, sentinel_password= (the sentinels' own credentials)";
