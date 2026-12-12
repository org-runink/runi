# Measured results (data)

Raw measurements of `runi-barn` and the SQL gateway over it. Data files, not documentation; each is
dated and names its host. Numbers describe one short run on one machine and nothing more.

## Files

| file | what | how it was produced |
|---|---|---|
| `2026-12-12-latency.tsv` | per-operation latency (p50, p95, p99, max) and throughput, 5 runs, two stores | `cargo bench -p runi-barn --bench latency -- 5` (`benches/latency.rs`) |
| `2026-12-12-barn-bench.tsv` | mean ns per op of the existing `benches/barn.rs`, 5 runs | `cargo bench -p runi-barn --bench barn`, five times |
| `2026-12-12-barnsql-smoke.txt` | the 47 checks of `tidde-barnsql smoke` against an in-process local gateway, with timings | tidde `tests/smoke.rs`, run in release, output captured |

## Host

rnk-evo: AMD RYZEN AI MAX+ 395 (32 logical CPUs), 62.4 GiB RAM, Linux 7.2.7-zen1-2-runink.
`FileStore` ran in `/tmp`, which on that host is **tmpfs**. Jobs run `nice 15`, under a 24 GiB virtual
memory cap, on a shared validation box: other load is possible and not measured. Run 1 of
`barn.rs` read slowest (cold caches, first run after the build); 2 to 5 agree within about 20%.

## Data

`barn.rs` and `latency.rs`: 10,000 rows in 100 commits of 100, key `kNNNNNN`, JSON payload of about
30 bytes, every object sealed (AES-256-GCM through `runi-seal`) and the sealing included in the
timings. Point reads hit a table of 100 data files. The put series write 200 commits of 100 rows
and 300 commits of one row (30 and 20 on the file store, which is ten times fewer samples; its
p99 and max are therefore a single sample).

## What these numbers are not

- Not a sustained soak: seconds per series, a few hundred to twenty thousand operations.
- Not multi-tenant: one table, one tenant scope, one process (the smoke fixture has two tenants, read once).
- Not the production NVMe: the memory store has no I/O, the `FileStore` series ran on tmpfs, so
  its fsyncs cost no device time. Expect real disks to be slower on commits.
- Not replicated: a single node, one copy, no quorum.
- No network: in-process calls; the smoke test talks to the gateway over loopback with TLS off.
- Not a cold-start or recovery measurement, and no memory or CPU profile.
- The 32-thread `get` on `FileStore` is limited by file opens in one process, not by the table.
- The smoke timings are whole milliseconds on a 17,500-row synthetic set; they show the gateway
  answers its own acceptance checks, not how it behaves under client load.
