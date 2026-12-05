# AMQP driver (RabbitMQ)

Conduit's driver for RabbitMQ and other AMQP 0-9-1 brokers, over
[lapin](https://docs.rs/lapin), with listings from RabbitMQ's management
HTTP API (AMQP itself can't list queues or exchanges). Query buffers have
the filetype `amqp`; one command per line. Cargo feature `amqp`.

## Connecting

```
amqp://user:pass@localhost:5672/%2f       vhost "/" (also: no path, or "/")
amqp://user:pass@host/prod                vhost "prod"
amqps://host                              TLS, port 5671 by default
```

| Parameter | |
|---|---|
| `management=<url>` | the management API (default `http://<host>:15672`, `https://<host>:15671` for `amqps`); `off` turns it off |
| `heartbeat=<s>` | heartbeat interval |
| `connect_timeout=10s` | (also `connection_timeout=<ms>`, lapin's own) |

User and password default to `guest`/`guest`; the management API uses the
same ones and the URL's vhost. TLS uses rustls on ring with the system's
roots. lapin's TLS connector takes the process-default rustls provider if
one is installed, and otherwise installs ring as the default; the
management client gets an explicit ring config.

Each command uses a channel of its own (a broker error closes only that
channel; the connection stays up), closed when the command ends.

## Commands

Payloads are the rest of the line; quote with `"…"` or `'…'`. JSON
payloads are shown as JSON. A message shows the routing key as its key,
the delivery tag as its offset, the AMQP timestamp, and its properties
(exchange, content type, message id, correlation id, reply-to, expiration,
type, app id, user id, delivery mode, priority, redelivered) and headers.

### Messages

| Command | |
|---|---|
| `publish <exchange\|""> <routing_key> [payload…] [--header k=v]… [--content-type <type>] [--persistent] [--priority N] [--expiration <ms>] [--message-id <id>] [--correlation-id <id>] [--reply-to <queue>]` | publish (also `pub`, `produce`) with publisher confirms and `mandatory`: an unroutable message is reported (`NO_ROUTE`), a nack is an error; `""` is the default exchange (routing key = queue name); the timestamp is set |
| `consume <queue> [--limit N] [--timeout <dur>] [--follow] [--ack\|--requeue]` | read (also `sub`, `subscribe`) |
| `get <queue> [--ack]` | one message |

**`consume` peeks by default.** Messages read stay unacknowledged while the
command runs and all go back to the queue at the end (nack with requeue,
or the channel closing if the command is stopped). This can reorder them,
marks them `redelivered`, and hides them from other consumers while the
command runs. `--ack` removes the messages that were shown (acknowledged as
each batch is shown; anything read but not shown is requeued); `--requeue`
is the default, spelled out.

Without `--follow`, `consume` takes up to `--limit` messages (default 100,
at most the result row limit) with `basic.get` and returns as soon as the
queue is empty; with `--timeout`, an empty queue is polled until nothing
arrives for that long. `--follow` consumes new deliveries until stopped
(or an explicit `--limit`/`--timeout`): when peeking, every message stays
unacknowledged until then (no prefetch limit); with `--ack`, prefetch is
500.

### Topology (explicit commands; may be destructive)

| Command | |
|---|---|
| `declare queue <name> [--durable] [--auto-delete] [--arg k=v]…` | shows the message and consumer counts; RabbitMQ 4 refuses non-durable queues by default (and closes the connection): add `--durable` |
| `declare exchange <name> direct\|fanout\|topic\|headers\|<type> [--durable] [--auto-delete] [--internal] [--arg k=v]…` | |
| `bind <queue> <exchange> [routing_key] [--arg k=v]…` | |
| `unbind <queue> <exchange> [routing_key] [--arg k=v]…` | |
| `purge <queue>` | shows how many were purged |
| `delete queue\|exchange <name> [--if-empty] [--if-unused]` | |

`--arg` values: integers and `true`/`false` are typed, the rest strings
(`--arg x-queue-type=quorum --arg x-max-length=1000`).

### Listings (management API)

| Command | |
|---|---|
| `queues` | name, vhost, messages, ready, unacked, consumers, state, type, durable |
| `exchanges` | name (`(default)` for `""`), type, durable, auto delete, internal |
| `bindings [queue] [--exchange <exchange>]` | all of the vhost's, a queue's, or those from an exchange |
| `connections` | the vhost's connections |
| `overview` | the broker overview (JSON) |

When the API can't be reached, these fail with a message naming its URL
and the `management=` parameter; everything else still works.

## Sidebar

```
Queues        N        <CR>: queues
  jobs   12 msgs       <CR>: consume jobs --limit 20 (a peek)
Exchanges     N        <CR>: exchanges
  amq.topic   topic    <CR>: bindings --exchange amq.topic
Bindings               <CR>: bindings
```

Queue actions: Get one (requeued), Bindings, Follow (requeued when
stopped); none of them remove anything. Without the management API the
tree is one node saying why.

Completions: the verbs (with their syntax), keywords, options, and the
queue and exchange names (when the management API answers).

## Errors

Connecting, or the connection breaking, is a connection error; broker
refusals (`NOT_FOUND - no queue …`, `PRECONDITION_FAILED`, access refused)
and an unreachable management API are query errors; bad syntax is a parse
error showing the command's usage.
