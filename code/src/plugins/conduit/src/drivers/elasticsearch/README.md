# Conduit: Elasticsearch / OpenSearch driver

Conduit's Elasticsearch and OpenSearch driver, over the REST API (`reqwest`,
TLS through rustls with the ring provider; no OpenSSL).

## URLs

```
elasticsearch://user:password@host:9200        plain HTTP
es://host:9200?tls=true                        HTTPS
es+https://elastic:changeme@host               HTTPS (+http: never TLS)
opensearch+https://admin:admin@h1,h2:9201/proxy?tls_insecure=true
es+https://host?api_key=<id:key or the encoded key>
```

Schemes: `elasticsearch`, `es`, `opensearch`, each also with `+http` or
`+https`.

| Parameter | Meaning | Default |
| --------- | ------- | ------- |
| `tls` (`ssl`) | HTTPS (without a `+http`/`+https` variant) | `false` |
| `api_key` (`apikey`) | `Authorization: ApiKey …`; an `id:key` pair is encoded | |
| `tls_insecure` | skip certificate verification | `false` |
| `ca` | trust the CA certificates of this PEM file instead of the Mozilla roots | |
| `timeout` | seconds per request | 30 |

User and password from the URL are sent as basic auth. A path prefixes every
request (a cluster behind a proxy). With several hosts, connecting takes
the first that answers `GET /`.

## Input

Kibana Dev Tools console requests, separated by blank lines:

```
GET /logs-*/_search
{
  "query": { "match": { "message": "timeout" } },
  "aggs": { "by_host": { "terms": { "field": "host.keyword" } } }
}

POST _bulk
{"index": {"_index": "logs", "_id": "1"}}
{"message": "hello"}

GET _cat/indices?s=index
```

The first line is `METHOD /path?query` (`GET`, `POST`, `PUT`, `DELETE`,
`HEAD`, `PATCH`; the leading `/` is optional, a path alone means `GET`). The
body follows on the next lines: one JSON document, or several JSON values
(any formatting) for `_bulk` and `_msearch`, sent as NDJSON. Kibana's
`"""…"""` strings work.

## Results

| Response | Shows |
| -------- | ----- |
| search (`hits.hits`) | a notice (`120 hits, 10 shown, took 3 ms`), the hits as a table (`_index`, `_id`, `_score`, then the `_source` and `fields` keys in document order; nested values as JSON), aggregations as JSON |
| `_msearch` | the same for each search (`search 2: …`), failed searches as notices |
| `_cat/*` | a table (`format=json` is added unless the request sets a format) |
| `_bulk` | `bulk: 3 items, 1 failed, took 5 ms`, and the failed items as a table |
| document writes | `created logs/1 (version 1)` |
| `{"acknowledged": true}` | `acknowledged` |
| `HEAD` | `200 OK (exists)` or `404 Not Found` |
| anything else | the response as JSON (plain text when it isn't JSON) |

The row limit cuts the hits table (marked truncated); the request's own
`size` decides what the server sends. Errors with an `error` object become
`404 index_not_found_exception: no such index [x]` (with the root cause or
`caused_by` when they say more); a 404 without one (a missing document) is
shown with a `404 Not Found` notice. 401 is a connection error.

## Sidebar

```
logs                      index · 1200 docs · 1.2mb · green
├─ Fields
│  └─ host.keyword        keyword
└─ Aliases
   └─ logs-current        → logs
Aliases                   every alias, → its indices
Data streams              when the cluster has any
System                    dot-prefixed indices, same levels
```

| Node | `<CR>` | Actions |
| ---- | ------ | ------- |
| index, alias, data stream | `GET /<name>/_search` with `{"size": 50, "query": {"match_all": {}}}` | Count; Mapping, Settings, Stats (indices); Stats (data streams) |

Fields come from `_mapping`, flattened to dotted paths, multi-fields
included (`title.keyword`), 2000 at most.

## Completions

Methods, common endpoints (`_search`, `_cat/indices`, `_cluster/health`…),
query DSL words, index and alias names, and the field paths of the user
indices' mappings; 5000 at most.

Tested against OpenSearch (Elasticsearch is unfree in nixpkgs); both speak
the same API for everything above.
