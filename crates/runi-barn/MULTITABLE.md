<!-- SPDX-FileCopyrightText: 2026 Daniel Paes -->
<!-- SPDX-License-Identifier: Apache-2.0 -->

# Multi-table atomic commit (runi-barn)

This file records what is built and how it behaves at its limits.

## Use

```rust
let g = Group::open(store, kek, "acme", "shop", Options::default())?;
g.adopt(&ctx, &["orders", "stock"], true)?;   // one-way; `true` = every writer is marker-aware (see below)
let mut tx = g.begin()?;
tx.idempotency_key("req-8841");
tx.put("orders", &[Row::new("o1", bytes)])?;
tx.put("stock", &[Row::new("sku-9", bytes)])?;
let c = tx.commit(&ctx)?;                   // c.seq, c.versions
let snap = g.snapshot(&ctx, c.seq)?;        // one consistent cut of every member table
```

## Format delta (forward-only)

New objects, all sealed with the existing key ring and context rule (`runi-barn\0` + full key):

| Object | Content |
|---|---|
| `groups/<scope>/<group>/_tx/%020d.json` | the commit record (`fmt:"mt1"`: seq, txid, parent_seq, ts, writer, idem, trace, participants[table, op append/compact/adopt, base_version, files_add, files_remove]) |
| `groups/<scope>/<group>/_checkpoint/%020d.json` | every member table's file set at seq N plus the idempotency window (cache; JSON, not Avro) |
| `tables/<scope>/<table>/_group` | marker: the table belongs to the group named inside; direct commits are refused |

Unchanged: `tables/.../_log/<v>.json`, `data/*.avro`, `_checkpoint/*.avro`. For a member table `_log/<v>` is written (byte-identical, idempotent) from valid records by the committer or any reader; old readers read members as plain tables. It is a cache, never the commit point. Data files stay in the table's own `data/` (this keeps old readers working and reuses vacuum). Old logs and single-table tables read exactly as before. Old software must not WRITE a member table (it would fork its log); the marker stops this software, BARN-MT-006 detects the rest.

## Design choices

- Group checkpoint is JSON, not Avro (simpler, and a cache).
- Void rule beyond base_version: a record whose idempotency key committed within `IDEM_WINDOW` (10,000) seqs earlier is void. Deterministic, so a checkpoint replay and a full replay agree.
- `compact` validity uses file liveness (as single-table compaction does), not base_version equality, so a compaction is not starved by appends. `Tx` offers put/delete only in this release; compact records replay correctly but no API builds one yet.
- Every table must be adopted before use (no implicit creation).
- Orphan sweep reuses `Table::vacuum` per member after a roll-forward (`Group::maintain`).

## Reading the logs

See `ERRORS.md` for codes. Events (component `barn.group`): `tx_committed`, `tx_idempotent_replay`, `tx_lost_race` (debug), `tx_void`, `tx_failed`, `tables_adopted`, `group_roll_forward`, `group_checkpoint_written`, `checkpoint_skipped`, `checkpoint_failed`, `roll_forward_failed`, `group_maintain`. Every event of one transaction carries the same `trace_id` (also stored in the record). Internal counters and histograms (not exposed in 0.2) use the `barn_mt_*` names. Events go to stderr, filtered by `BARN_LOG`; they are diagnostics, not a stable API.

| Symptom | Look at | Action |
|---|---|---|
| commits fail, `BARN-MT-011` | `tx_failed.cause` | store problem; call `commit` again |
| a reader shows a table without a new write | `roll_forward_failed` | read through the group; `Group::maintain` |
| `BARN-MT-006` | the event `cause` names table and version | a writer outside the group; stop it |
| many `tx_lost_race` | `barn_mt_lost_race_total` | split the group |

## What is unproven

Throughput is bounded by `put_if_absent` latency, and each commit re-reads the group head (a LIST) and replays from the newest checkpoint: no numbers are claimed. The kill matrix runs against `MemStore` with a fault wrapper, not S3/GCS or a real crash.

## Fencing, faults and explicit v1 limits

- Adopt fence: `adopt` writes an `adopt` tombstone `_log/<head+1>` (op `adopt`, empty add/remove) with `put_if_absent`, so a racing or older writer cannot take that slot; it consumes one table version (the adoption base is the tombstone's version). Writers in this crate re-check the marker on every commit attempt. An old writer that never checks the marker can still fork the log at a LATER slot: that is detected, not prevented.
- Roll-forward treats a forked member log as a typed per-table fault (BARN-MT-006): that table stops rolling, other tables and records continue, `Group::maintain` returns `faulted_tables` instead of erroring, and no checkpoint is written while any exists.
- `Tx::expect_version(table, v)` gives key-checked (read-modify-write) commits at TABLE granularity: stale expectation fails with `Conflict` (BARN-MT-008) and nothing becomes visible. Per-key expectations are not built.
- Plain `Table` readers (`latest`, `snapshot`, `version`, so `get`/`scan`) catch the member table up to the group head first; cost for a plain read of an ungrouped table is one failed GET, for a grouped one a group replay.
- Idempotency-window arithmetic saturates.

Limits, stated: grouped tables refuse `Table::compact`/`vacuum` (use `Group::maintain`; compaction through a group transaction is not built, so member tables are not compacted in v1). Every commit LISTs `_tx/` and replays from the newest checkpoint (no head cache): cost grows with the checkpoint interval and store LIST latency, unmeasured.

## Second review round: rolling-deploy rule, reads, exact semantics

- Rolling deploy (one-way): ALL writers of the member tables must be marker-aware (this release or later) BEFORE `Group::adopt(.., writers_upgraded = true)`. `adopt` refuses without the acknowledgement (BARN-MT-017). One tombstone cannot stop an older writer that never reads the marker: it keeps appending dense `_log` slots after the fence. That fork is not prevented; it is detected and reported: `Group::faults()`, `Group::audit().faults`, `GroupMaintainResult::faulted_tables`, event `table_fault_reported`/`table_log_forked` with BARN-MT-006. Group readers keep serving the group's truth; the forked write is reported, never merged or ignored silently. There is no un-adopt.
- Plain `Table` reads of a member are served from the group view. Repairing the member's `_log` is best effort: a read-only credential skips the write and still reads. Cost, measured by `plain_read_store_call_counts_cold_and_warm` (MemStore call counts): cold = 14 GET, 8 LIST, 6 write calls (replay plus roll-forward and a hint write); warm and unchanged = 4 GET (marker, `_head` hint, probe `_tx/<seq+1>`, and the table's one data file), 0 LIST, 0 writes. The hint is a new advisory object `groups/<scope>/<group>/_head` (blind PUT after a commit); it is never trusted alone: the probe of `_tx/<seq+1>` makes the check exact. Each group commit now also costs that one extra PUT.
- `expect_version` is opt-in. It asserts only tables the transaction WRITES; a read-only dependency (read `a`, write `b`) cannot be asserted, so write skew remains possible. A blind writer (no expectation) after a read-modify-write overwrites it: only transactions that all use `expect_version` exclude each other.
