// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Append 10k rows per commit, then scan on one thread and on every core
//! (parallel file decode). Prints ns/op and rows/s.

use std::hint::black_box;
use std::time::Instant;

use runi_delta::{Batch, Column, DataType, Field, Schema, Table};
use runi_seal::{Kek, KeyRing};

const ROWS: usize = 10_000;
const COMMITS: usize = 32;

fn batch(start: usize) -> Batch {
    let ts = (0..ROWS)
        .map(|i| Some(1_795_860_000_000_000 + (start + i) as i64))
        .collect();
    let host = (0..ROWS)
        .map(|i| Some(format!("node-{}", (start + i) % 16)))
        .collect();
    let free = (0..ROWS)
        .map(|i| {
            if i % 50 == 0 {
                None
            } else {
                Some((1 << 40) - (start + i) as i64)
            }
        })
        .collect();
    let load = (0..ROWS)
        .map(|i| Some(((start + i) % 1000) as f64 / 100.0))
        .collect();
    let ok = (0..ROWS).map(|i| Some(i % 7 != 0)).collect();
    Batch::new(vec![
        Column::Timestamp(ts),
        Column::String(host),
        Column::Long(free),
        Column::Double(load),
        Column::Boolean(ok),
    ])
    .expect("batch")
}

fn report(name: &str, ns_per_op: f64, rows_per_op: usize) {
    let rows_s = rows_per_op as f64 / (ns_per_op / 1e9);
    println!("{name:<32} {ns_per_op:>14.0} ns/op {rows_s:>14.0} rows/s");
}

fn main() {
    let dir = std::env::temp_dir().join(format!("runi-delta-bench-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ring = KeyRing::new(Kek::from_bytes([9; 32], "bench").expect("kek"));
    let schema = Schema::new(vec![
        Field::new("ts", DataType::Timestamp, false),
        Field::new("host", DataType::String, true),
        Field::new("free", DataType::Long, true),
        Field::new("load", DataType::Double, true),
        Field::new("ok", DataType::Boolean, true),
    ])
    .expect("schema");
    let table = Table::create(&dir, ring, schema, vec![], None).expect("create");
    let batches: Vec<Batch> = (0..COMMITS).map(|c| batch(c * ROWS)).collect();

    let t = Instant::now();
    for b in &batches {
        black_box(table.append(b).expect("append"));
    }
    report(
        "append 10k rows/commit",
        t.elapsed().as_nanos() as f64 / COMMITS as f64,
        ROWS,
    );

    let snap = table.snapshot().expect("snapshot");
    let total = ROWS * COMMITS;
    let iters = 5;
    let t = Instant::now();
    for _ in 0..iters {
        black_box(table.scan(&snap).expect("scan"));
    }
    report(
        "scan 320k rows, 1 thread",
        t.elapsed().as_nanos() as f64 / iters as f64,
        total,
    );

    // The decrypt share of a scan: read + open every data file, no decode.
    let opener = KeyRing::new(Kek::from_bytes([9; 32], "bench").expect("kek"));
    let t = Instant::now();
    for _ in 0..iters {
        for f in snap.files() {
            let sealed = std::fs::read(dir.join(&f.path)).expect("read");
            black_box(runi_seal::Sealer::open(&opener, f.path.as_bytes(), &sealed).expect("open"));
        }
    }
    report(
        "read+decrypt only, 1 thread",
        t.elapsed().as_nanos() as f64 / iters as f64,
        total,
    );

    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let t = Instant::now();
    for _ in 0..iters {
        black_box(table.scan_parallel(&snap, 0).expect("scan"));
    }
    report(
        &format!("scan 320k rows, {cores} threads"),
        t.elapsed().as_nanos() as f64 / iters as f64,
        total,
    );

    let t = Instant::now();
    let reopen = 20;
    for _ in 0..reopen {
        let fresh = Table::open(
            &dir,
            KeyRing::new(Kek::from_bytes([9; 32], "bench").expect("kek")),
        )
        .expect("open");
        black_box(fresh.snapshot().expect("snapshot"));
    }
    report(
        "open + replay 33 commits",
        t.elapsed().as_nanos() as f64 / reopen as f64,
        0,
    );

    let _ = std::fs::remove_dir_all(&dir);
}
