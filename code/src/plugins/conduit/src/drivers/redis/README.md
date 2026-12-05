# Conduit: Redis driver

Conduit's driver for **Redis**, **Redis Cluster** and **Sentinel**, and for the servers that speak the
same protocol (**Valkey**, **KeyDB**). Built on the [`redis`](https://crates.io/crates/redis) crate:
async tokio connections, the async cluster client, TLS through rustls.

## URLs

| Form | |
|---|---|
| `redis://[user][:password]@host[:port][/db]` | one server (port 6379, db 0 by default) |
| `rediss://…` | the same over TLS |
| `redis+cluster://[:password@]h1:7000,h2:7001` | a cluster, from one or more seed nodes |
| `redis+sentinel://[:password@]s1:26379,s2:26379/mymaster[/db]` | the master the Sentinels name `mymaster` (port 26379 by default) |
| `redis+sentinel://s1:26379?service=mymaster&db=2` | the same, master name as a parameter |
| `redis+unix:///path/to/redis.sock[?db=n]` | one server over a Unix socket |

Every scheme also comes as `rediss+…` (TLS) and as `valkey`, `valkeys`, `valkey+cluster`, … .
The URL's user and password authenticate to the server (to every node in a cluster, to the master
behind Sentinels). A user without a password is ignored.

| Parameter | |
|---|---|
| `timeout=10s` | how long connecting may take: seconds, or `500ms`, `2s`, `1m` (default 10 s) |
| `tls=true` | TLS without the `s` scheme |
| `insecure` (or `tls_insecure`, or `#insecure`) | skip certificate verification |
| `tls_ca=/path/ca.pem` | trust this CA instead of the system's roots |
| `tls_cert=/path/cert.pem&tls_key=/path/key.pem` | a client certificate (mutual TLS) |
| `readonly` | cluster: read from replicas; Sentinel: connect to a replica |
| `protocol=resp3` | speak RESP3 (RESP2 by default) |
| `cluster=false` | keep a plain URL on one node even when it is a cluster node |
| `db=n` | the database, when the path can't hold it |
| `delimiter=:` | what separates the levels of the key tree |
| `sentinel_user=`, `sentinel_password=` | the Sentinels' own credentials |

**Cluster auto-detection**: a plain `redis://` URL to a node of a cluster (`INFO cluster` says
`cluster_enabled:1`) connects in cluster mode, seeded by that node. With `cluster=false` it stays on
that node, and a `MOVED` reply says to use `redis+cluster://`.

**TLS** uses rustls with ring. The `redis` crate builds its TLS settings from rustls' process-wide
default provider, so before its first TLS connection the driver installs ring as that default when no
provider is installed yet.

## The console

One line is one command, split like `redis-cli` (`"…"` with `\n`, `\t`, `\xHH` escapes, `'…'`
literal). Any Redis command is sent as typed; the reply is shown by what it is:

- `OK` and simple strings as a status; integers as `(integer) 3`; nil as `(nil)`;
- strings as a one-cell table, as text when they span lines, as pretty JSON when they are a JSON
  object or array; `INFO` (and other reports) as text;
- arrays as a numbered table, with proper columns where the command returns pairs or records:
  `HGETALL` / `HSCAN` (field, value), `CONFIG GET` (parameter, value), `ZRANGE … WITHSCORES`,
  `ZPOPMIN`, `ZSCAN` (member, score), `MGET` / `HMGET` (each key with its value), `LRANGE` (with
  indexes), `XRANGE` / `XREAD` (id, then one column per field, a `stream` column for `XREAD`),
  `XINFO GROUPS`, `SLOWLOG GET`, `CLIENT LIST`, `CLUSTER NODES` / `SLOTS` / `SHARDS` / `INFO`;
  `SCAN`-like replies show the next cursor as a notice;
- a server error as an error that keeps its code (`WRONGTYPE Operation against a key…`); an error
  inside a transaction's reply stays a cell.

Tables keep at most the run's row limit and say when they were cut.

### Driver commands

| Command | |
|---|---|
| `show <key>` | the key's value by its type: `GET` (first MiB), `HGETALL` (or `HSCAN` past the row limit), `LRANGE`, `SSCAN` (sorted), `ZRANGE … WITHSCORES`, `XRANGE`, `JSON.GET`; titled with its length and TTL |
| `find <pattern> [TYPE <type>]` | every matching key: a full `SCAN` (every master in a cluster) up to the row limit |
| `SUBSCRIBE <channel> …` | a live stream of the channels' messages |
| `PSUBSCRIBE <pattern> …` | the same for channel patterns (each message carries a `pattern` header) |
| `SSUBSCRIBE <shardchannel> …` | sharded channels (cluster connections) |
| `MONITOR` | every command the server runs (every master in a cluster), as messages |
| `SELECT <db>` | switch the console's database; later commands run there |
| `@<db> <command>` | one command on another database, without switching |
| `@<host>:<port> <command>` | one command on one cluster node |

A stream starts with a notice once subscribed, then emits messages as they arrive (with the time
they were received; `MONITOR` messages carry the server's timestamp and come from `db client`),
until the run is stopped. Each runs on a connection of its own, closed when it ends.

Blocking commands (`BLPOP`, `BRPOP`, `BLMOVE`, `BRPOPLPUSH`, `BLMPOP`, `BZPOPMIN`, `BZPOPMAX`,
`BZMPOP`, `WAIT`, `WAITAOF`, `XREAD`/`XREADGROUP` with `BLOCK`) also get a connection of their own,
so the sidebar and other runs don't wait behind them.

Refused, because they would break a shared connection: `HELLO` (use `protocol=resp3`), `RESET`,
`QUIT`, `CLIENT REPLY`, `SYNC`, `PSYNC`, `REPLCONF`, and `UNSUBSCRIBE`-like commands outside a
stream.

### Connections

On one server, the console has one connection per database it has used (`SELECT` picks one; it
checks the index by opening it), and the sidebar has its own, so a `MULTI` … `EXEC` typed line by
line in the console only sees the console's commands. Connections reconnect by themselves; a broken
one is reported so the plugin reconnects.

Through Sentinels, the master is looked up when connecting. When a failover turns it into a replica,
a write's `READONLY` reply is reported as a connection error, so reconnecting finds the new master.

### Cluster

Commands are routed by key by the cluster client, which also follows `MOVED`/`ASK` and splits
multi-key commands such as `MGET`, `DEL`, `EXISTS` across slots. The driver itself sends these to
every master and merges the replies:

- `KEYS <pattern>` and `SCAN …` (scanned to the end on every master; the cursor is ignored), with a
  `node` column;
- `DBSIZE` per node, and the total; `INFO [section]` of every master, one after the other; `PING`
  per node.

Only database 0 (`SELECT 0` is accepted), and no `MULTI`/`EXEC`/`WATCH`. Commands the cluster client
fans out itself (`FLUSHDB`, `FLUSHALL`, `RANDOMKEY`…) keep its behavior.

## The sidebar

One server (or the master behind Sentinels):

```
Redis 7.2.4            standalone · 127.0.0.1:6379
db0                    1042 keys
  user                 812 keys
    1                  3 keys
      email            string
      profile          hash · ttl 5m
  session              230 keys
db3                    10 keys
```

- the server's name and version (`<CR>`: `INFO server`);
- the databases that have keys (`INFO keyspace`), plus db0 and the console's database. `<CR>`
  selects it in the console; actions: `DBSIZE`, `INFO keyspace`, `find *`;
- under a database, keys grouped into folders by the delimiter (`:` by default), one level at a
  time: each level `SCAN`s the keys under its prefix, at most 2000 keys (or 500 `SCAN` calls); past
  that, counts show `+` and a note says to refine with `find <pattern>`. A folder's detail is its
  key count and `<CR>` runs `find <prefix>*`; a key's detail is its type and TTL, and `<CR>` runs
  `show <key>`. Key actions (none destructive): `TTL`, `TYPE`, `MEMORY USAGE`, `OBJECT ENCODING`, its
  length (`STRLEN`, `LLEN`, `HLEN`, `SCARD`, `ZCARD`, `XLEN`), `XINFO STREAM`/`GROUPS` for streams,
  `DUMP`. Their queries carry the database (`@3 show user:1`), so they run there whatever the
  console's database is. Keys that aren't UTF-8 are counted, not listed.

A cluster: the server, a `nodes` folder (each node with its role and slots, or the master it
replicates; `<CR>` runs `INFO` on that node, actions `DBSIZE`, `INFO memory`, `CLIENT LIST`,
`SLOWLOG GET`; the folder's actions are `CLUSTER INFO`, `SHARDS`, `SLOTS`), and `db0` with the total
key count, its key tree scanned on every master.

## Completion

Command names from `COMMAND DOCS` with their syntax and summary (subcommands as `CONFIG GET`), else
from `COMMAND`, else a built-in list; the driver commands; and up to 500 keys of the console's
database (every master in a cluster).

## Limits

- Arguments are text: `\xHH` escapes that make invalid UTF-8 are refused by the tokenizer, so binary
  keys and values can be read but not typed.
- `SSUBSCRIBE` needs a cluster connection; on one server it is refused.
- Cluster pub/sub uses a RESP3 connection of its own (Redis 6+).
- Sentinel connections don't take `tls_ca`/client certificates for the Sentinels themselves.
- `AUTH`, `CLIENT SETNAME` and similar typed in the console apply to one pooled connection and are
  lost when it reconnects.

## Tests

```sh
# unit tests; the integration tests (tests/redis_*.rs) skip without servers
cargo test -p abstract-conduit --no-default-features --features redis
CONDUIT_TEST_REDIS_URL=redis://127.0.0.1:6379 \
CONDUIT_TEST_REDIS_CLUSTER_URL=redis+cluster://127.0.0.1:7000,127.0.0.1:7001 \
CONDUIT_TEST_REDIS_SENTINEL_URL=redis+sentinel://127.0.0.1:26379/mymaster \
CONDUIT_TEST_REDIS_TLS_URL='rediss://localhost:6380?tls_ca=/path/ca.crt' \
cargo test -p abstract-conduit --no-default-features --features redis
```

The standalone tests use databases 0, 3 and 9; every test writes keys under a prefix unique to the
run and deletes them.
