# runi-barn-otel

OpenTelemetry traces and metrics for [Barn](https://crates.io/crates/runi-barn).
Barn's core crate carries no telemetry dependency; this crate adds it from
outside.

```rust
use runi_barn_otel::Telemetry;

let telemetry = Telemetry::global();           // or Telemetry::with_tracer(..)
let store = telemetry.wrap_store(my_store);    // every object-store call
let table = Table::open(store, sealer, "acme", "events", Options::default())?;

telemetry.put(&table, &ctx, &rows)?;           // a span around a table call
telemetry.compact(&table, &ctx)?;              // records compaction results
```

`OtelStore` wraps any `Store`. It records one span and the metrics below for
every call, and counts **lost commit races**: a `put_if_absent` on a `_log/`
object that finds the key taken is one commit conflict, and each makes the
table re-read the head and retry. That count is the observable form of Barn's
internal commit retries.

| Instrument | Kind | Attributes |
|---|---|---|
| `barn.store.requests` | counter | operation, object kind, result (`ok`, `exists`, `not_found`, `error`) |
| `barn.store.duration` | histogram (s) | same |
| `barn.store.bytes` | counter (By) | operation, object kind, direction (`out`, `in`) |
| `barn.commit.conflicts` | counter | object kind (`log`, `tx`) |
| `barn.table.operations` | counter | operation, result (`ok` or the error kind) |
| `barn.table.duration` | histogram (s) | same |
| `barn.compaction.files_removed`, `.files_added`, `.rows` | counters | none |
| `barn.vacuum.deleted` | counter | none |

**Never recorded:** row keys, payloads, object keys, error messages. An object
key contains the tenant scope and table name, so by default those are not
attributes either (`include_table_names(true)` turns them on). Spans carry the
error kind only.

**Limits.** Table calls read data files on worker threads; store spans started
there have no parent unless the caller's OpenTelemetry context reaches them.
Store spans on the calling thread nest under the table span.

Apache-2.0.
