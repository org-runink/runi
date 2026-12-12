# Measured results (data)

Raw measurements of `runi-barn` and the SQL gateway over it. Data files, not documentation; each is
dated and names its host. Numbers describe one short run on one machine and nothing more.

## Files

| file | what | how it was produced |
|---|---|---|
| `2026-12-12-latency.tsv` | per-operation latency (p50, p95, p99, max) and throughput, 5 runs, two stores | `cargo bench -p runi-barn --bench latency -- 5` (`benches/latency.rs`) |
| `2026-12-12-barn-bench.tsv` | mean ns per op of the existing `benches/barn.rs`, 5 runs | `cargo bench -p runi-barn --bench barn`, five times |
| `2026-12-12-barnsql-smoke.txt` | the 47 checks of `tidde-barnsql smoke` against an in-process local gateway, with timings | tidde `tests/smoke.rs`, run in release, output captured |
| `2026-12-12-latency-baseline-rerun.tsv` | the same harness on the unmodified code (main at 23a7f1a), 10 runs, run in turn with the next file on the same host | `cargo bench -p runi-barn --bench latency -- 5`, twice |
| `2026-12-12-latency-after-optimisation.tsv` | the same harness after the read-path and commit-path optimisations of the `runi-barn-perf-20261212` change, 10 runs | same command, twice |


### Before and after (medians over 10 runs of each run's p50 and p99, same host)

| backend | operation | p50 before | p50 after | change | p99 before | p99 after | ops/s before | ops/s after |
|---|---|---|---|---|---|---|---|---|
| mem | point get, 100 files | 20.4 us | 1.1 us | -94.6% | 20.9 us | 1.4 us | 48,738 | 863,931 |
| mem | 32-thread get | 37.8 us | 3.2 us | -91.5% | 95.6 us | 8.9 us | 376,302 | 4,448,843 |
| mem | scan 10k rows | 1649.5 us | 812.7 us | -50.7% | 3327.8 us | 832.4 us | 554 | 1,225 |
| mem | 100-row commit | 43.8 us | 24.6 us | -43.8% | 146.3 us | 109.0 us | 19,217 | 32,483 |
| mem | one-row commit | 22.2 us | 6.0 us | -73.0% | 152.7 us | 117.6 us | 35,738 | 76,171 |
| file (tmpfs) | point get | 33.3 us | 3.2 us | -90.4% | 39.8 us | 9.4 us | 29,521 | 282,072 |
| file (tmpfs) | 32-thread get | 959.3 us | 44.3 us | -95.4% | 1208.2 us | 61.4 us | 32,941 | 661,432 |
| file (tmpfs) | scan 10k rows | 1914.2 us | 851.2 us | -55.5% | 2871.2 us | 1661.3 us | 480 | 1,037 |
| file (tmpfs) | 100-row commit | 49.6 us | 40.3 us | -18.8% | 149.3 us | 96.5 us | 16,724 | 21,048 |
| file (tmpfs) | one-row commit | 21.0 us | 18.5 us | -11.9% | 59.7 us | 54.7 us | 40,520 | 44,960 |

Floors measured on the same host (a profile, not a target): cloning the 10,000 `Record`s a scan returns takes about 510 us
(two allocations per row), so a scan cannot go below about 0.5 ms with the owned `Vec<Record>` result; deflating a 100-row
data file in `runi-avro` takes 12.4 us (1.6 us with no compression) and the harness builds its 100 `Row`s inside the timed
region (about 10 us); one `FileStore::put_if_absent` of 1.2 KB (stage, fsync, hard link, unlink, directory fsync) takes
6.5 us on tmpfs and a commit does two of them.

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
