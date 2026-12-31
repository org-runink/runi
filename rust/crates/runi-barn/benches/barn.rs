// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Benchmarks: 10,000 rows in 100 commits of 100, then full scans, plus an all-core
//! scan of one shared table. Every object is sealed and the numbers include it.

use std::hint::black_box;
use std::sync::Arc;
use std::time::Instant;

use runi_barn::{MemStore, Options, Row, Table};
use runi_context::Context;
use runi_seal::Kek;

const ROWS: usize = 10_000;
const BATCH: usize = 100;

fn open() -> Table {
    let kek = Kek::from_bytes([7; 32], "bench").expect("kek");
    Table::open(MemStore::new(), kek, "bench", "events", Options::default()).expect("open")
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

fn report(name: &str, ops: u64, ns: u128) {
    println!("{name:<40} {:>14.0} ns/op", ns as f64 / ops as f64);
}

fn main() {
    let ctx = Context::background();

    // BenchmarkWrite: 10,000 rows in 100 commits, into a fresh table.
    let iters = 20;
    fill(&open()); // warm
    let t = Instant::now();
    for _ in 0..iters {
        let tb = open();
        fill(&tb);
        black_box(&tb);
    }
    report(
        "BenchmarkWrite (10k rows/100 commits)",
        iters,
        t.elapsed().as_nanos(),
    );

    // BenchmarkRead: scan the 10,000 rows back out of 100 files.
    let tb = Arc::new(open());
    fill(&tb);
    assert_eq!(tb.scan(&ctx, "").expect("scan").len(), ROWS);
    let iters = 100;
    let t = Instant::now();
    for _ in 0..iters {
        black_box(tb.scan(&ctx, "").expect("scan"));
    }
    report(
        "BenchmarkRead (scan 10k rows)",
        iters,
        t.elapsed().as_nanos(),
    );

    // A point read at the head.
    let iters = 2_000;
    let t = Instant::now();
    for i in 0..iters {
        black_box(
            tb.get(&ctx, &format!("k{:06}", (i * 7919) % ROWS as u64))
                .expect("get"),
        );
    }
    report("Get (point read, 100 files)", iters, t.elapsed().as_nanos());

    // All-core: every thread scans the one shared table.
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let per = 20u64;
    let t = Instant::now();
    std::thread::scope(|s| {
        for _ in 0..threads {
            let tb = &tb;
            s.spawn(move || {
                let ctx = Context::background();
                for _ in 0..per {
                    black_box(tb.scan(&ctx, "").expect("scan"));
                }
            });
        }
    });
    report(
        &format!("Read, {threads} threads (aggregate)"),
        per * threads as u64,
        t.elapsed().as_nanos(),
    );
    let iters = 400u64;
    let t = Instant::now();
    std::thread::scope(|s| {
        for w in 0..threads {
            let tb = &tb;
            s.spawn(move || {
                let ctx = Context::background();
                for i in 0..iters {
                    let k = format!("k{:06}", (i * 7919 + w as u64) % ROWS as u64);
                    black_box(tb.get(&ctx, &k).expect("get"));
                }
            });
        }
    });
    report(
        &format!("Get, {threads} threads (aggregate)"),
        iters * threads as u64,
        t.elapsed().as_nanos(),
    );
}
