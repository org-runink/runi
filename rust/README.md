# BARN connectors for Rust

Two crates that depend on the published [`runi-barn`](https://crates.io/crates/runi-barn)
engine (0.2) and nothing else of ours:

| Crate | What it does |
|---|---|
| [`runi-barn-opensearch`](crates/runi-barn-opensearch) | Indexes a table's change feed into OpenSearch through the `_bulk` API: idempotent replays (external versions), partial-failure reports, retry with backoff. The bundled blocking HTTP client (`ureq`, rustls) is a default feature; turn it off to bring your own `HttpClient`. |
| [`runi-barn-otel`](crates/runi-barn-otel) | OpenTelemetry traces and metrics: a `Store` wrapper that counts and times every object-store call and every commit race that was lost, plus spans around table operations. Uses the `opentelemetry` API only. |

```toml
[dependencies]
runi-barn-opensearch = "0.1"
runi-barn-otel = "0.1"
```

The Go connectors in the runi repository do the same job with a similar shape, but
**the metric and attribute names are not yet identical**. The Rust crate says
`barn.result`, `barn.object.kind`, `barn.store.duration` and
`barn.store.bytes` (with a direction), where the Go module says `barn.outcome`,
`barn.object.class`, `barn.store.request.duration` and `barn.store.written`.
Aligning them before 1.0 is an open task; until then, a mixed Go and Rust fleet
needs a mapping in its dashboards.

## Building

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
```

The crates declare `rust-version = "1.88"` (edition 2024). That floor has not
been tested on a 1.88 toolchain yet; CI should pin it before 1.0. They were
tested on current stable.

## What is and is not tested

The tests run each connector against a fake OpenSearch `_bulk` endpoint and the
OpenTelemetry SDK's in-memory exporters, with an in-memory object store. They
have **not** been run against a real OpenSearch cluster or an OpenTelemetry
Collector. There is no SigV4 request signing (the `HttpClient` trait is the
place to add it) and no index or mapping creation in the Rust indexer.
