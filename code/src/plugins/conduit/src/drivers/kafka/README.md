# Conduit: Kafka driver

Conduit's driver for **Apache Kafka** and **Redpanda** (and anything else that speaks
the Kafka protocol). It talks to the brokers itself: pure Rust, TLS through rustls
(ring), no librdkafka, no OpenSSL. The message types come from
[`kafka-protocol`](https://crates.io/crates/kafka-protocol); connections, routing to
partition leaders and group coordinators, SASL and record decoding are this crate's.

## Connecting

```
kafka://broker1:9092,broker2:9092
kafka+ssl://user:password@broker:9093?sasl_mechanism=SCRAM-SHA-512
redpanda://localhost:9092
```

| Scheme | Transport |
| --- | --- |
| `kafka`, `redpanda` | plain TCP (PLAINTEXT, or SASL_PLAINTEXT with a user) |
| `kafkas`, `kafka+ssl`, `kafka+tls`, `redpanda+ssl`, `redpanda+tls` | TLS (SSL, or SASL_SSL with a user) |

Hosts are bootstrap brokers, tried in order; the port defaults to 9092. After the
first metadata request the driver connects to each broker at the address it
advertises.

| Parameter | Meaning |
| --- | --- |
| user and password (`user:password@`) | SASL authentication (percent-encode `@`, `:` and `/` in them) |
| `sasl_mechanism` | `PLAIN` (default), `SCRAM-SHA-256` or `SCRAM-SHA-512` |
| `tls=true` | TLS on a `kafka://` URL |
| `tls_insecure` | accept any server certificate and name |
| `tls_ca=/path/ca.pem` | trust these CA certificates too (besides the Mozilla roots) |
| `tls_cert=/path/cert.pem`, `tls_key=/path/key.pem` | client certificate for mutual TLS |
| `client_id` | sent with every request (default `conduit`) |
| `timeout` | for connecting and for each request: seconds or a duration (`10s`, `500ms`); default 30s |

Supported security setups: PLAINTEXT, SSL (with or without a client certificate),
SASL_PLAINTEXT and SASL_SSL with PLAIN, SCRAM-SHA-256 or SCRAM-SHA-512. Not supported:
GSSAPI (Kerberos), OAUTHBEARER, AWS IAM.

## Commands

One command per line; blank lines and lines starting with `#` or `//` are skipped, a
line ending in `\` continues on the next. Quote words with spaces with `'...'` or
`"..."` (double quotes take `\n`, `\t`, `\"`, `\xHH` escapes). Options take
`--flag value` or `--flag=value`; `--` ends the options. Short forms: `-n` (`--limit`),
`-f` (`--follow`), `-p` (`--partition`), `-k` (`--key`), `-H` (`--header`).

| Command | Result |
| --- | --- |
| `topics` | table: topic, partitions, replication, internal (user topics first) |
| `describe <topic>` (alias `partitions`) | table: partition, leader, replicas, isr, offline, low, high, messages |
| `consume <topic> [options]` (aliases `subscribe`, `sub`) | messages |
| `produce <topic> <payload> [options]` (aliases `publish`, `pub`) | status: partition and offset |
| `brokers` (alias `cluster`) | table: id, host, port, rack, controller |
| `groups` | table: group, state, protocol, assignor, members |
| `group <id>` | table: topic, partition, committed, end, lag, member; the title has the state, member count and total lag |
| `config <topic>` / `config --broker <id>` | table: name, value, source, read_only, sensitive |
| `create topic <name> [--partitions N] [--replication R] [--config k=v]...` | status |
| `delete topic <name>` / `delete group <id>` | status |
| `commit <group> <topic> --to <position> [--partition P]` | table: topic, partition, offset committed |
| `help` | the command reference |

### consume

```
consume orders                          # the newest 50 messages across partitions
consume orders --from beginning --limit 10
consume orders --from -5 --partition 2
consume orders --from 2024-05-01T12:00:00Z
consume orders --from 15m --follow      # the last 15 minutes, then new ones as they come
consume orders --follow                 # only new messages
```

- `--from` (where each partition starts):
  - `beginning` / `earliest`, `end` / `latest`;
  - an offset (in every partition read; clamped to what the partition holds);
  - `-N`: the newest N messages across the partitions read (by timestamp);
  - a time: RFC 3339 (`2024-05-01T12:00:00Z`, `…+02:00`), `2024-05-01 12:00` or
    `2024-05-01T12:00:00` (UTC), `2024-05-01` (midnight UTC), `@<epoch millis>`, or a
    duration ago (`30s`, `15m`, `2h`, `1d`).

  Default: `-N` with N the limit; with `--follow`, `end`.
- `--partition P`: read only that partition.
- `--limit N`: stop after N messages. Default 50; never more than the result row limit.
  With `--follow` there is no limit unless one is given.
- `--follow`: after reading up to the end, keep long-polling the partition leaders
  (500 ms waits) and show new messages as they arrive, until the run is stopped.
- `--timeout D`: stop after D (seconds or a duration).

A bounded read stops at the high watermarks as they were when it started, and shows
messages in batches as they are fetched (`-N` shows them all at once, oldest first).
When it stops at `--limit` with more left, a notice says so. Transaction markers are
skipped; uncommitted transactional messages are shown (read_uncommitted).

Each message has its topic, partition, offset, timestamp, key, headers and payload. A
payload that is a JSON object or array is kept as JSON (pretty-printed when viewed);
anything else is text, or bytes when it isn't UTF-8. A tombstone's payload is NULL.
Compressed batches (gzip, snappy, lz4, zstd) are decoded.

### produce

```
produce orders '{"id": 1, "total": 9.5}' --key customer-7 --header source=conduit
pub orders hello --partition 0
```

The payload is one word: quote it. Without `--partition`, a keyed message goes to the
partition Kafka's default partitioner (murmur2) picks for its key, so it lands with
the same key's messages from other clients; an unkeyed one goes round-robin. The
message is acknowledged by all in-sync replicas (`acks=all`); `--timeout` bounds that
wait. Messages are sent uncompressed, one per request.

### Consumer groups

`groups` asks every broker for the groups it coordinates. `group <id>` shows, for
each partition the group has committed offsets in or has assigned to a member, the
committed offset, the partition's end offset and the lag (end − committed; NULL
without a commit), and which member (client id and host) reads it.

`commit` sets committed offsets the way `kafka-consumer-groups --reset-offsets` does
(`--to` takes the same positions as `--from`; `-N` is N before the end of each
partition). Kafka only accepts it while the group has no active members.
`delete group` likewise needs an empty group.

## Sidebar

```
Topics (count)
  <topic> (N partitions)          <CR>: consume <topic> --from -50
    partition 0 (offsets 0..120 (120 messages), leader 1)
  Internal topics                 __consumer_offsets and other internal topics
Consumer groups (count)
  <group> (state, N members)      <CR>: group <group>
Brokers (count)
  1  host:9092 (controller)       <CR>: config --broker 1
```

Topic actions: Describe, Tail (`--from -10 --follow`), From beginning, Config.
Partition actions: Tail, From beginning. Group action: Lag. Broker actions: Config,
Brokers.

Completions: every command (with its syntax), the options, topic names and consumer
group ids.

## Limits

- Fetch and produce use protocol versions that name topics (Fetch ≤ 12, Produce ≤ 11);
  the broker must support Kafka 0.11+ record batches. Brokers too old for the needed
  API versions get an "unsupported" error naming the API.
- Duplicate header keys in one message collapse to the last one.
- Consumer groups on the classic protocol are described with DescribeGroups, those on
  the KIP-848 consumer protocol (Kafka 4) with ConsumerGroupDescribe; other group
  types (share, streams) show without members.
- No transactions, no idempotent producer, no ACL or quota commands, no topic or
  config alteration besides create and delete.
- A broken connection (a broker restarting) ends the command with a connection error;
  the plugin reconnects on the next run.

## Tests

```
cargo test -p abstract-conduit --no-default-features --features kafka        # unit tests
CONDUIT_TEST_KAFKA_URL=kafka://127.0.0.1:9092 cargo test -p abstract-conduit --no-default-features --features kafka
```

The integration tests need a broker that allows creating and deleting topics;
`CONDUIT_TEST_KAFKA_AUTH_URLS` (space-separated SASL/TLS URLs) and
`CONDUIT_TEST_KAFKA_BAD_AUTH_URL` (a wrong password) cover authentication.
