// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Ports bench_test.go, plus an all-core variant of every row. All-core
//! ns/op is aggregate: wall time over the operations of every thread.

use std::hint::black_box;
use std::sync::Barrier;
use std::time::Instant;

use runi_context::Context;
use runi_lazy::Value;

fn report(name: &str, ops: u64, ns: u128) {
    let per = ns as f64 / ops as f64;
    println!("{name:<34} {per:>10.1} ns/op {:>10.2} Mops/s", 1e3 / per);
}

fn single(name: &str, iters: u64, mut f: impl FnMut()) {
    for _ in 0..iters / 10 {
        f();
    }
    let t = Instant::now();
    for _ in 0..iters {
        f();
    }
    report(name, iters, t.elapsed().as_nanos());
}

fn all_cores(name: &str, per_thread: u64, f: impl Fn() + Sync) {
    let n = std::thread::available_parallelism().map_or(1, usize::from);
    let start = Barrier::new(n + 1);
    let t = std::thread::scope(|sc| {
        for _ in 0..n {
            let (f, start) = (&f, &start);
            sc.spawn(move || {
                start.wait();
                for _ in 0..per_thread {
                    f();
                }
            });
        }
        start.wait();
        Instant::now()
    });
    report(
        &format!("{name} ({n} threads)"),
        per_thread * n as u64,
        t.elapsed().as_nanos(),
    );
}

fn new_and_resolve(ctx: &Context) {
    let v: Value<i32, ()> = Value::new(|_| Ok(1));
    black_box(v.get(ctx).ok());
}

fn map_chain(ctx: &Context) {
    let src: Value<i32, ()> = Value::new(|_| Ok(1));
    let v = src.map(|i| i + 1).map(|i| i * 2).map(|i| i - 3);
    black_box(v.get(ctx).ok());
}

fn main() {
    let ctx = Context::background();
    let v: Value<i32, ()> = Value::of(42);
    // BenchmarkGetResolved / BenchmarkGetResolvedParallel
    single("GetResolved", 20_000_000, || {
        black_box(black_box(&v).get(&ctx).ok());
    });
    all_cores("GetResolvedParallel", 10_000_000, || {
        black_box(black_box(&v).get(&ctx).ok());
    });
    // BenchmarkNewAndResolve
    single("NewAndResolve", 2_000_000, || new_and_resolve(&ctx));
    all_cores("NewAndResolveParallel", 500_000, || new_and_resolve(&ctx));
    // BenchmarkMapChain
    single("MapChain", 1_000_000, || map_chain(&ctx));
    all_cores("MapChainParallel", 200_000, || map_chain(&ctx));
    // Start + Get: the speculative path, which runs on its own thread.
    single("StartThenGet", 5_000, || {
        let v: Value<i32, ()> = Value::new(|_| Ok(1));
        v.start(&ctx);
        black_box(v.get(&ctx).ok());
    });
}
