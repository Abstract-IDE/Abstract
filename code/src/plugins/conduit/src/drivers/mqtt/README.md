# MQTT driver

Conduit's driver for MQTT brokers (Mosquitto, EMQX, HiveMQ…), MQTT 3.1.1
or 5, over [rumqttc](https://docs.rs/rumqttc). Query buffers have the
filetype `mqtt`; one command per line. Cargo feature `mqtt`.

## Connecting

```
mqtt://user:pass@localhost:1883
mqtts://broker.example.com          TLS, port 8883 by default
mqtt://host?protocol=5              MQTT 5 (default 3.1.1)
```

| Parameter | |
|---|---|
| `protocol=3.1.1\|5` (or `version=`) | protocol version |
| `client_id=` | a fixed client id (see below) |
| `tls=true` | TLS on `mqtt://` |
| `tls_ca=`, `tls_cert=`, `tls_key=` | extra roots; client certificate and key (PEM) |
| `keep_alive=30s`, `connect_timeout=10s` | |

One broker host per URL. TLS uses rustls on ring with the system's roots
plus `tls_ca`. No `ws://`/`wss://` (rumqttc's websocket transport brings
its own rustls setup).

Each command opens its own connection (clean session), drives it while the
command runs and disconnects at the end; stopping a command drops its
connection. Client ids must be unique per broker, so each connection gets a
fresh `conduit-<random>` id. With `client_id=`, that exact id is used and
commands take turns (a follow blocks the next command, and the sidebar,
until it is stopped). Connecting checks the URL once (connect, then
disconnect).

## Commands

Payloads are the rest of the line; quote with `"…"` or `'…'` to keep
spacing. JSON payloads are shown as JSON. Each message shows its QoS, the
retain flag, and (MQTT 5) its content type and user properties as headers.

Reads stop at `--limit` (default 100, at most the result row limit) or
after `--timeout` without a message (default 5 s); `--follow` reads until
stopped (or an explicit `--limit`/`--timeout`).

| Command | |
|---|---|
| `pub <topic> [payload…] [--qos 0\|1\|2] [--retain] [--header k=v]… [--content-type <type>]` | publish (also `publish`, `produce`); at QoS 1/2 it waits for the broker's ack, and an MQTT 5 refusal (not authorized…) is an error; `--header` (user properties) and `--content-type` need MQTT 5; an empty retained publish clears the topic's retained message |
| `sub <filter>… [--qos 0\|1\|2] [--limit N] [--timeout <dur>] [--follow]` | subscribe (also `subscribe`, `consume`); wildcards `+` and `#`; a refused filter (SUBACK failure) is an error |
| `retained <filter>… [--limit N] [--timeout <dur>]` | only the retained messages; stops 1 s after the last one by default |
| `topics [filter] [--timeout <dur>]` | the topics seen on `filter` (default `#`) within 2 s: message count, retained, last payload |
| `sys [--timeout <dur>]` | the broker's `$SYS` topics seen within 2 s, with their last value |

Brokers may grant a subscription their ACL doesn't let you read and then
deliver nothing (Mosquitto does): such a read just times out.

## Sidebar

MQTT can't list topics, so opening a node listens briefly (1.5 s) and shows
the next level of the topics seen:

```
Topics              listens on #           <CR>: topics
  sensors           listens on sensors/#
    t1   21.5 (retained)                   <CR>: sub sensors/t1 --limit 10 --timeout 5s
Broker ($SYS)       listens on $SYS/#      <CR>: sys
```

A node with deeper topics expands; its detail is the last payload on that
exact topic (cut to 40 characters, "(retained)" when it was). `<CR>` reads
the topic (or `<topic>/#` when only deeper topics were seen); actions:
Follow, Retained, and "Everything below". At most 200 nodes per level.

Completions: the verbs (with their syntax), options and the topics seen in
1 s on `#` (at most 500).

## Errors

Connecting or a broken connection is a connection error (a refused CONNACK
shows its reason: bad credentials, not authorized…); refused subscriptions
and publishes are query errors; bad syntax (and invalid filters, publishing
to a wildcard) is a parse error showing the command's usage.
