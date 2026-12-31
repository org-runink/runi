// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Ports the Benchmark* functions of alloc_test.go. Each value type is per
//! series, so the all-core rows run one independent series per thread
//! (std::thread::scope over available_parallelism) and report aggregate
//! wall time per operation.

use std::hint::black_box;
use std::sync::Barrier;
use std::time::{Duration, Instant};

use runi_rate::{Counter, Intervals, Peak, Time, Window};

const ITERS: u64 = 5_000_000;

fn report(name: &str, ops: u64, ns: u128) {
    println!("{name:<34} {:>8.2} ns/op", ns as f64 / ops as f64);
}

/// Runs `body(make(), iters)` once per thread, timed from a common start.
fn run<S>(name: &str, make: impl Fn() -> S + Sync, body: impl Fn(&mut S, u64) + Sync) {
    let mut s = make();
    body(&mut s, ITERS / 10);
    let t = Instant::now();
    body(&mut s, ITERS);
    report(name, ITERS, t.elapsed().as_nanos());

    let n = std::thread::available_parallelism().map_or(1, usize::from);
    let start = Barrier::new(n + 1);
    let t = std::thread::scope(|sc| {
        for _ in 0..n {
            let (make, body, start) = (&make, &body, &start);
            sc.spawn(move || {
                let mut s = make();
                start.wait();
                body(&mut s, ITERS);
            });
        }
        start.wait();
        Instant::now()
    });
    report(
        &format!("{name} ({n} threads)"),
        ITERS * n as u64,
        t.elapsed().as_nanos(),
    );
}

fn main() {
    let t0 = Time::from_nanos(1_767_225_600_000_000_000);
    let sec = Duration::from_secs(1);
    run(
        "CounterUpdate",
        || (Counter::new(32).unwrap(), t0),
        |(c, at), n| {
            for i in 0..n {
                *at = at.add(sec);
                black_box(c.update(i.wrapping_mul(1_000_003) & ((1 << 32) - 1), *at));
            }
        },
    );
    for size in [8usize, 1024] {
        run(
            &format!("WindowAdd/{size}"),
            || Window::new(size).unwrap(),
            |w, n| {
                for i in 0..n {
                    w.add(black_box((i * 7919 % 1000) as f64 - 500.0));
                    black_box(&*w);
                }
            },
        );
    }
    run(
        "PeakAdd",
        || (Peak::default(), t0),
        |(p, at), n| {
            for i in 0..n {
                *at = at.add(Duration::from_millis(1));
                p.add(black_box((i & 1023) as f64), *at);
                black_box(&*p);
            }
        },
    );
    run(
        "IntervalsAdd",
        || (Intervals::default(), t0),
        |(iv, at), n| {
            for i in 0..n {
                *at = at.add(sec + Duration::from_nanos(i & 1023));
                iv.add(black_box(*at));
                black_box(&*iv);
            }
        },
    );
}
