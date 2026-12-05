//! How Conduit knows this driver: [`DRIVER`].

use crate::core::{DriverInfo, Kind, StatementStyle};

use crate::drivers::elasticsearch::client;

/// Elasticsearch and OpenSearch over their REST API.
pub const DRIVER: DriverInfo = DriverInfo {
    name: "Elasticsearch / OpenSearch",
    schemes: &[
        "elasticsearch",
        "elasticsearch+http",
        "elasticsearch+https",
        "es",
        "es+http",
        "es+https",
        "opensearch",
        "opensearch+http",
        "opensearch+https",
    ],
    kind: Kind::Document,
    filetype: "json",
    statements: StatementStyle::Paragraph,
    example: "es+https://elastic:changeme@localhost:9200",
    help: HELP,
    connect: client::connect,
};

const HELP: &str = "\
Elasticsearch / OpenSearch: Kibana Dev Tools console requests, separated by blank lines.
METHOD /path?query                         GET, POST, PUT, DELETE, HEAD or PATCH; the leading / is optional; a path alone means GET
METHOD /path + JSON body                   the body on the following lines (\"\"\"…\"\"\" strings span lines, as in Kibana)
POST /_bulk + NDJSON                       several JSON values, one per line (_bulk, _msearch); multi-line values are fine
GET /<index>/_search {\"query\": …}          hits as a table (_index, _id, _score, then the _source fields); totals as a notice; aggregations as JSON
GET /_msearch + NDJSON                     one table per search
GET /_cat/<api>                            a table (format=json is added unless the request gives a format)
HEAD /<index>                              whether it exists
PUT /<index>/_doc/<id> {…}                 document writes show their result (created t/1)
POST /_bulk                                a status line, and the failed items as a table
anything else                              the response as JSON
Errors (4xx/5xx with an `error`) show the status, error type and reason; a 404 without one (a missing document) is shown as is.
URL: elasticsearch://user:pass@host:9200 (also es://, opensearch://) is plain HTTP unless ?tls=true; the +https variants use TLS,
  +http never; ?api_key=<id:key or encoded> sends Authorization: ApiKey; ?tls_insecure=true skips certificate checks; ?ca=<pem file> trusts those CAs;
  ?timeout=<seconds> (default 30); a path (es+https://h/proxy) prefixes every request; several hosts are tried in order.";
