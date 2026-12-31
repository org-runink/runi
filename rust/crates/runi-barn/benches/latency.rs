// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Latency percentiles and throughput, one operation at a time, on both
//! stores: the in-memory one (the table and seal cost with no I/O) and the
//! directory one (`FileStore`: fsync per object, hard-link commit).
//!
//! `cargo bench -p runi-barn --bench latency -- [RUNS]` prints one TSV line per
//! run, backend and operation. Columns: run, backend, op, n, ops_per_s, p50_us,
//! p95_us, p99_us, max_us. Every object is sealed and the numbers include it.
//! This is a short, single-process, single-table run, not a soak.

use std::hint::black_box;
use std::path::PathBuf;
use std::time::Instant;

use runi_barn::{FileStore, MemStore, Options, Row, Store, Table};
use runi_context::Context;
use runi_seal::Kek;

const ROWS: usize = 10_000;
const BATCH: usize = 100;

fn open(store: impl Store + 'static) -> Table {
    let kek = Kek::from_bytes([7; 32], "bench").expect("kek");
    Table::open(store, kek, "bench", "events", Options::default()).expect("open")
}

fn fill(tb: &Table) {
    let ctx = Context::background();
    let mut batch = Vec::with_capacity(BATCH);
    for i in 0..ROWS {
        batch.push(Row::new(
            format!("k{i:06}"),
            format!(r#"{{"event":{i},"kind":"write"}}"#),
        ));
        if batch.len() == BATCH {
            tb.put(&ctx, &batch).expect("put");
            batch.clear();
        }
    }
}

fn pct(sorted: &[u64], p: f64) -> u64 {
    let i = ((sorted.len() as f64 * p).ceil() as usize).clamp(1, sorted.len()) - 1;
    sorted[i]
}

fn line(run: usize, backend: &str, op: &str, mut ns: Vec<u64>, wall_ns: u128, ops: u64) {
    ns.sort_unstable();
    let us = |v: u64| v as f64 / 1000.0;
    println!(
        "{run}\t{backend}\t{op}\t{}\t{:.0}\t{:.1}\t{:.1}\t{:.1}\t{:.1}",
        ops,
        ops as f64 / (wall_ns as f64 / 1e9),
        us(pct(&ns, 0.50)),
        us(pct(&ns, 0.95)),
        us(pct(&ns, 0.99)),
        us(*ns.last().expect("samples")),
    );
}

/// Times each call of `f`, `n` times, and reports.
fn timed(run: usize, backend: &str, op: &str, n: u64, mut f: impl FnMut(u64)) {
    let mut ns = Vec::with_capacity(n as usize);
    let wall = Instant::now();
    for i in 0..n {
        let t = Instant::now();
        f(i);
        ns.push(t.elapsed().as_nanos() as u64);
    }
    line(run, backend, op, ns, wall.elapsed().as_nanos(), n);
}

fn suite(run: usize, backend: &str, fresh: &dyn Fn() -> Table, small: bool) {
    let ctx = Context::background();
    let div = if small { 10 } else { 1 };

    // Commit latency: one commit of 100 rows, then one commit of 1 row, each on a fresh table.
    let tb = fresh();
    let rows: Vec<Row> = (0..BATCH)
        .map(|i| {
            Row::new(
                format!("k{i:06}"),
                format!(r#"{{"event":{i},"kind":"write"}}"#),
            )
        })
        .collect();
    timed(run, backend, "put_100_rows_per_commit", 200 / div, |i| {
        let rs: Vec<Row> = rows
            .iter()
            .map(|r| Row::new(format!("{}-{i}", r.key), r.payload.clone()))
            .collect();
        tb.put(&ctx, &rs).expect("put");
    });
    let tb = fresh();
    timed(run, backend, "put_1_row_per_commit", 300 / div, |i| {
        tb.put(
            &ctx,
            &[Row::new(format!("s{i:06}"), br#"{"kind":"one"}"#.to_vec())],
        )
        .expect("put");
    });

    // Reads on a table of 10,000 rows in 100 commits (100 data files).
    let tb = fresh();
    fill(&tb);
    assert_eq!(tb.scan(&ctx, "").expect("scan").len(), ROWS);
    timed(run, backend, "get_point_100_files", 20_000 / div, |i| {
        black_box(
            tb.get(&ctx, &format!("k{:06}", (i * 7919) % ROWS as u64))
                .expect("get"),
        );
    });
    timed(run, backend, "scan_10k_rows", 200 / div, |_| {
        black_box(tb.scan(&ctx, "").expect("scan"));
    });

    // Concurrent point reads on the one shared table, per-call latency across all threads.
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let per = 2_000u64 / div;
    let wall = Instant::now();
    let all: Vec<u64> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..threads)
            .map(|w| {
                let tb = &tb;
                s.spawn(move || {
                    let ctx = Context::background();
                    let mut v = Vec::with_capacity(per as usize);
                    for i in 0..per {
                        let k = format!("k{:06}", (i * 7919 + w as u64) % ROWS as u64);
                        let t = Instant::now();
                        black_box(tb.get(&ctx, &k).expect("get"));
                        v.push(t.elapsed().as_nanos() as u64);
                    }
                    v
                })
            })
            .collect();
        hs.into_iter()
            .flat_map(|h| h.join().expect("thread"))
            .collect()
    });
    line(
        run,
        backend,
        &format!("get_point_{threads}_threads"),
        all,
        wall.elapsed().as_nanos(),
        per * threads as u64,
    );
}

/// Prints the host the numbers came from, read from /proc (std only).
fn environment(dir: &std::path::Path) {
    let read = |p: &str| std::fs::read_to_string(p).unwrap_or_default();
    let cpuinfo = read("/proc/cpuinfo");
    let model = cpuinfo
        .lines()
        .find_map(|l| l.strip_prefix("model name"))
        .map_or("?", |v| v.trim_start_matches([' ', '\t', ':']));
    let mem_kb = read("/proc/meminfo")
        .lines()
        .find_map(|l| l.strip_prefix("MemTotal:"))
        .map_or(0, |v| {
            v.trim().trim_end_matches(" kB").parse::<u64>().unwrap_or(0)
        });
    let target = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let mut best = (0, String::from("?"), String::from("?"));
    for l in read("/proc/self/mountinfo").lines() {
        let f: Vec<&str> = l.split(' ').collect();
        let (Some(mp), Some(dash)) = (f.get(4), f.iter().position(|x| *x == "-")) else {
            continue;
        };
        if target.starts_with(mp) && mp.len() >= best.0 {
            best = (
                mp.len(),
                (*mp).to_owned(),
                f.get(dash + 1).unwrap_or(&"?").to_string(),
            );
        }
    }
    println!(
        "# cpu: {model}\n# logical cpus: {}\n# ram_gib: {:.1}\n# tmp dir: {} on {} ({})\n# kernel: {}",
        std::thread::available_parallelism().map_or(1, |n| n.get()),
        mem_kb as f64 / 1048576.0,
        target.display(),
        best.1,
        best.2,
        read("/proc/sys/kernel/osrelease").trim(),
    );
}

fn main() {
    let runs: usize = std::env::args()
        .skip(1)
        .find_map(|a| a.parse().ok())
        .unwrap_or(1);
    environment(&std::env::temp_dir());
    println!("run\tbackend\top\tn\tops_per_s\tp50_us\tp95_us\tp99_us\tmax_us");
    for run in 1..=runs {
        suite(run, "mem", &|| open(MemStore::new()), false);
        let base: PathBuf =
            std::env::temp_dir().join(format!("barn-latency-{}", std::process::id()));
        let n = std::cell::Cell::new(0u32);
        let fresh = || {
            n.set(n.get() + 1);
            open(FileStore::new(base.join(format!("t{}", n.get()))).expect("filestore"))
        };
        suite(run, "file", &fresh, true);
        let _ = std::fs::remove_dir_all(&base);
    }
}
