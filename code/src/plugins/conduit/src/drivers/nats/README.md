# NATS driver

Conduit's driver for NATS: core NATS (publish, subscribe, request/reply)
and JetStream (streams, consumers, stored messages, KV buckets), over
[async-nats](https://docs.rs/async-nats). Query buffers have the filetype
`nats`; one command per line. Cargo feature `nats`.

## Connecting

```
nats://user:pass@localhost:4222
nats://h1:4222,h2:4222               several servers (a cluster)
tls://host:4222   nats+tls://host    TLS required
ws://host:8080    wss://host         over websockets
nats://token@host                    a token as the user (NATS's convention)
```

| Parameter | |
|---|---|
| `token=` | auth token |
| `creds=/path/user.creds` | JWT + NKey credentials file (`~/` expanded) |
| `nkey=SU…` or `nkey=/path/seed.nk` | NKey seed, or a file holding it |
| `tls=true` | require TLS on `nats://` |
| `tls_first=true` | TLS before the server's INFO (`handshake_first` servers) |
| `tls_ca=`, `tls_cert=`, `tls_key=` | extra roots; client certificate and key (PEM) |
| `name=` | the connection name the server shows (default `conduit`) |
| `timeout=10s` | default for `req` and JetStream API calls |
| `connect_timeout=10s` | |

Auth is taken in this order: `creds`, `nkey`, `token`, user and password,
user alone (token). TLS uses rustls on ring with the system's roots plus
`tls_ca`; it is set up for every connection, so a `nats://` server that
demands TLS gets it too.

## Commands

Payloads are the rest of the line (`pub s hello world`); quote with `"…"`
(escapes `\n \t \xNN`) or `'…'` to keep spacing. JSON payloads are shown as
JSON. Durations: `500ms`, `5s`, `2m`, `1h`, `1m30s`.

Reads (`sub`, `consume`) stop at `--limit` (default 100, at most the result
row limit) or after `--timeout` without a message (default 5 s).
`--follow` reads until stopped (or an explicit `--limit`/`--timeout`).
Messages are shown in batches as they arrive.

### Core NATS

| Command | |
|---|---|
| `pub <subject> [payload…] [--header k=v]… [--reply <subject>] [--js]` | publish (also `publish`, `produce`); flushed, and a permission violation is reported; `--js` waits for the JetStream ack |
| `sub <subject> [--queue <group>] [--limit N] [--timeout <dur>] [--follow]` | subscribe (also `subscribe`); wildcards `*` and `>`; unsubscribed when the read ends or is stopped |
| `req <subject> [payload…] [--header k=v]… [--timeout <dur>]` | request/reply (also `request`); "no responders" and timeouts are errors |
| `server` | the server's INFO (also `info`) |

### JetStream

| Command | |
|---|---|
| `account` | account info: limits, usage (JSON) |
| `streams` | name, subjects, messages, bytes, consumers, first/last sequence, last time, storage, retention |
| `stream <name>` | the stream's info (JSON) |
| `subjects <stream> [filter]` | its subjects and their message counts |
| `consumers <stream>` | name, durable, filter, policies, pending, ack pending, redelivered, waiting, last delivered sequence |
| `consume <stream> [--from …] [--subject <filter>] [--limit N] [--timeout <dur>] [--follow]` | read stored messages (sequence as the offset, stored time as the timestamp) |
| `get <stream> <seq>\|last [--subject <subject>]` | one stored message; with `--subject`, the next one on it from `<seq>`, or its last |
| `js pub <subject> [payload…] [--header k=v]…` | same as `pub --js`: shows the stream and sequence |

`consume --from`: `first` (default), `last`, `new`, `last-per-subject`, a
sequence (`42`), the last N (`-50`), an RFC 3339 time
(`2024-05-01T12:00:00Z`), or a duration ago (`10m`). `-N` counts back over
the whole stream even with `--subject`.

`consume` reads through an ephemeral ordered consumer (no acks, memory
storage) that is deleted when the read ends, or in the background when it is
stopped half-way: nothing durable is left behind.

### KV

| Command | |
|---|---|
| `kv` | buckets: values, bytes, history, TTL, storage (also `kv ls`) |
| `kv get <bucket> <key> [--revision N]` | the value (revision as the offset); a deleted key is not found unless a revision is given |
| `kv put <bucket> <key> <value…>` | shows the new revision |
| `kv del <bucket> <key>` | |
| `kv keys <bucket>` | sorted, at most the row limit |
| `kv history <bucket> <key>` | every kept revision, with its operation |
| `kv info <bucket>` | the bucket's stream info (JSON) |

## Sidebar

```
<server name>        NATS <version>      <CR>: server; action: JetStream account
Streams              (KV and object store streams are left out)
  ORDERS             N msgs              <CR>: consume ORDERS --from -50 --limit 50
    Consumers        → each consumer (pending count)
    Subjects         → each subject (at most 200), <CR>: its last message
KV buckets
  config             N values            <CR>: kv keys config
    app.key                              <CR>: kv get config app.key; action: History
Object stores        → each store (shown when there are any)
```

Stream actions: Info, First 50 messages, Follow new messages, Consumers,
Subjects, Last message. Without JetStream the tree shows the server and
"JetStream is not enabled".

Completions: the verbs (with their syntax), options, stream names, KV
bucket and object store names.

## Errors

A broken connection is a connection error (the plugin reconnects);
broker refusals (permission violations, missing streams or buckets, no
responders, timeouts) are query errors; bad syntax is a parse error showing
the command's usage.
