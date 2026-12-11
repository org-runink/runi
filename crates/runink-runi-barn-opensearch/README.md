# runi-barn-opensearch

Index a [Barn](https://crates.io/crates/runi-barn) table into OpenSearch.

An `Indexer` reads a table's change feed (`Snapshot::changes_since`) and sends
it through the `_bulk` API. It keeps no state: you hold a cursor (a Barn
version), and each run returns the next one.

```rust
use runi_barn_opensearch::{Auth, Config, Indexer};
use runi_context::Context;

let cfg = Config::new("https://search.internal:9200", "orders")
    .auth(Auth::ApiKey(key));
let indexer = Indexer::with_ureq(cfg)?;
let ctx = Context::background();

let report = indexer.sync(&ctx, &table, "", cursor)?;
if report.is_complete() {
    cursor = report.applied_through; // persist it
}
```

* **Idempotent replays.** Documents carry an OpenSearch external version,
  `(commit version << 32) | ordinal`, so a change sent twice, late or out of
  order is a `409` that is counted, not an error, and an old write cannot undo
  a newer one or a delete.
* **Partial failure is reported, not hidden.** `SyncReport::failed` lists rows
  OpenSearch refused for good; they do not block the rows after them.
  `applied_through` is the version below which everything is applied, so
  resuming from it loses nothing.
* **Retries.** A failed request (429, 5xx, no answer) is retried with
  exponential backoff and jitter, honouring `Retry-After`. A successful
  response that rejected some rows with 429/5xx has only those rows sent again.
  A 401/403 or malformed request stops the run at once.
* **Auth.** None, basic, API key, bearer. `Debug` never prints a secret.
* **Your HTTP client.** The bundled client is `ureq` with TLS through rustls
  (feature `ureq-client`, on by default). Turn it off and implement
  `HttpClient` to use your own client or to sign requests.
* `follow` keeps indexing until a `Context` ends. `with_mapper` changes the
  document shape or skips rows.

## Limits

The change feed is not a log: rows are not merged by key, and after a
compaction an overwritten intermediate row, or a delete whose rows were
compacted away, can be missing. The index converges to the table's current
rows, not to every historical write. This crate creates no index or mapping.
Deletes survive replays only within OpenSearch's `index.gc_deletes` window
(60 seconds by default).

Apache-2.0.
