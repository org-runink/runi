# Changelog

All notable changes to runi-barn are recorded here. This project follows Semantic Versioning
(0.x: a minor release may change the public API; see the notes per release).

## Unreleased

Performance, no behaviour change. Same API and same bytes on disk (additions only: `Options::read_cache_bytes`).

- Reads keep the decoded rows of each data file (bounded, default 64 MiB per table handle, `Options::read_cache_bytes(0)` turns it off). The store is still asked for the object on every read and a kept file is used only when the sealed bytes are identical, so a changed, removed or unreadable object surfaces exactly as before.
- A point read is a binary search in the file's sorted order; a scan merges sorted runs (concatenating files whose key ranges do not touch) instead of hashing every row.
- A handle that already holds the head checks the next log object instead of listing the whole log (a newer commit, any store error, and every 4096th read fall back to the full listing). A cached head no longer re-reads the checkpoint hint.
- A commit that holds the only reference to the handle's head extends it in place; `put` encodes straight from the caller's rows.
- `MemStore` is split over 16 ordered maps (list is still sorted and complete).
- Measured on rnk-evo with `benches/latency.rs`, medians of 10 runs, same host and run, before then after: memory-store point get p50 20.4 to 1.1 us, scan of 10k rows 1650 to 813 us, 100-row commit 43.8 to 24.6 us, one-row commit 22.2 to 6.0 us, 32-thread get 376k to 4.45M ops/s; directory store on tmpfs: get 33.3 to 3.2 us, scan 1914 to 851 us, 100-row commit 49.6 to 40.3 us. See `benches/results/README.md`.

## 0.2.0

New: multi-table atomic commit.

- `Group`, `Tx`, `Committed`, `Audit`, `AuditRecord`, `TableFault`, `GroupSnapshot`, `GroupMaintainResult`, `IDEM_WINDOW`: a named set of tables in one scope that share one commit stream, `groups/<scope>/<group>/_tx/%020d.json`. One `put_if_absent` of `_tx/<seq>` is the commit point for every table in the transaction. Replay is deterministic; a record that loses a rule (stale `base_version`, reused idempotency key, removed file no longer live) is void and kept as audit.
- `Group::adopt(ctx, tables, writers_upgraded)` brings existing tables under a group (one-way). It writes a tombstone log entry as a fence and refuses without `writers_upgraded = true` (`BARN-MT-017`): every writer of those tables must be marker-aware first. A writer that ignores the marker forks the table log; that is detected and reported (`BARN-MT-006`, `Group::faults`), not prevented.
- `Tx::expect_version(table, v)`: read-modify-write at table granularity (`BARN-MT-008` on a stale expectation, nothing becomes visible). `Tx::idempotency_key`: a retried commit applies once.
- Crash safety: a failure at any step leaves all or none of the transaction visible; calling `commit` again resolves an ambiguous outcome. `Group::maintain` rolls forward member logs, writes a group checkpoint (cache) and sweeps orphaned data files.
- Plain `Table` reads of a member table are served from the group view. Grouped tables refuse `Table::compact`/`vacuum` (use `Group::maintain`).
- Internal (not public API): structured JSON-line events on stderr, filtered by the `BARN_LOG` environment variable (for example `info,barn.group=debug`). The event and metric names are not covered by semver.
- Fix: a commit whose `put_if_absent` of `_log/<n>` returned an unknown outcome is read back; data files are never deleted after the store reported `Exists`.
- Docs: `MULTITABLE.md` (format, limits, rolling-deploy rule) and `ERRORS.md` (`BARN-MT-nnn` codes).

Compatibility: no breaking change to 0.1.0 callers. New objects are additive (`_tx/`, group checkpoints, `_head` hint, `_group` marker); single-table tables read and write exactly as before. The `scope` naming of the table API is already in 0.1.0. Public error enums and structs are unchanged; `lib.rs` gains the group types above (the observability module is private).

Not in this release: compaction through a group transaction (member tables are not compacted in v1), per-key expectations, a head cache (every commit lists `_tx/` and replays from the newest checkpoint).

## 0.1.0

- First public release.
- The table "scope" naming is "scope": `Table::open(store, kek, scope, table, opts)` and `Table::scope()`; keys live under `tables/<scope>/<table>/`.
- Minimum supported Rust version: 1.88 (checked with `cargo +1.88.0 check --all-targets`).
