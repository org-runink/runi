<!-- SPDX-License-Identifier: BSD-3-Clause -->
<!-- SPDX-FileCopyrightText: 2026 Runink -->

# runi in Rust

Each Go package of this repository has a Rust counterpart that keeps its observable behaviour:
the same inputs give the same outputs, the same error texts and the same on-disk formats. The
Rust crates are developed alongside these packages. **They are not published to crates.io yet**,
and nothing on this page is a promise of a release date or a version.

| Go package | Rust crate | What it is | Tests (Go / Rust) |
|---|---|---|---|
| `arimax`, `season` | `runi-forecast` | ARIMAX fitting and forecasting, seasonal decomposition | 142 / 156 |
| `avro` | `runi-avro` | Apache Avro binary encoding and object container files | 74 / 87 |
| `barn` | `runi-barn` | append-only versioned key/value tables on an object store | 102 / 131 |
| `bm25` | `runi-bm25` | BM25 document ranking | 41 / 49 |
| `budget` | `runi-budget` | one deadline split between the phases of a piece of work | 24 / 27 |
| `chain` | `runi-chain` | tamper-evident hash chains | 17 / 20 |
| `drift` | `runi-drift` | streaming regime-change detection | 42 / 47 |
| `ingress` | `runi-ingress` | defensive evidence about who connected through a TLS-terminating proxy | 13 / 24 |
| `lazy` | `runi-lazy` | deferred values computed at most once | 21 / 25 |
| `memo` | `runi-memo` | in-process memoization: LRU, TTL and single-flight | 44 / 65 |
| `rate` | `runi-rate` | per-interval rates from cumulative counters | 26 / 30 |
| `salvage` | `runi-salvage` | typed JSON out of a language model's reply | 36 / 44 |
| `stats` | `runi-stats` | describe, split, scale and test a column | 97 / 104 |
| `sustain` | `runi-sustain` | anti-flap decisions on noisy series | 32 / 39 |
| `throttle` | `runi-throttle` | rate caps: GCRA bucket, quota, cooldown, backoff, circuit breaker | 44 / 63 |
| `toml` | `runi-toml` | TOML v1.0.0 | 26 / 16 |
| `toon` | `runi-toon` | the token-frugal table format models write | 95 / 92 |

Test counts are the number of test functions, counted on 2026-12-04. They show how much of each
package's test suite exists on the Rust side; they do not prove equivalence, and a lower Rust count
(`toml`, `toon`) means more of the cases live in shared data files, or have not been ported yet.

## Licence

The code is BSD-3-Clause, like the Go packages. The name, marks and artwork are not covered by it:
see [TRADEMARKS.md](TRADEMARKS.md).
