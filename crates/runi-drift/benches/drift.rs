// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Ports the Benchmark* functions of alloc_test.go (drift). Each value type is per
//! series, so the all-core rows run one independent series per thread
//! (std::thread::scope over available_parallelism) and report aggregate
//! wall time per operation.

use std::hint::black_box;
use std::sync::Barrier;
use std::time::{Duration, Instant};

use runi_drift::{Cusum, Decayed, Ewma, EwmaChart, PageHinkley, Time, Welford};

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
    run("WelfordAdd", Welford::default, |w, n| {
        for i in 0..n {
            w.add(black_box((i & 1023) as f64));
            black_box(&*w);
        }
    });
    run(
        "EWMAAdd",
        || Ewma::new(0.1).unwrap(),
        |e, n| {
            for i in 0..n {
                e.add(black_box((i & 1023) as f64));
                black_box(&*e);
            }
        },
    );
    run(
        "EWMAChartAdd",
        || EwmaChart::with_defaults(0.0, 1.0).unwrap(),
        |c, n| {
            for i in 0..n {
                black_box(c.add(black_box((i & 7) as f64 - 3.5)));
            }
        },
    );
    run(
        "CUSUMAdd",
        || Cusum::with_defaults(0.0, 1.0).unwrap(),
        |c, n| {
            for i in 0..n {
                black_box(c.add(black_box((i & 7) as f64 - 3.5)));
            }
        },
    );
    run(
        "PageHinkleyAdd",
        || PageHinkley::new(0.5, 5.0).unwrap(),
        |p, n| {
            for i in 0..n {
                black_box(p.add(black_box((i & 7) as f64 - 3.5)));
            }
        },
    );
    run(
        "DecayedUpdate",
        || (Decayed::new(Duration::from_secs(60)).unwrap(), t0, 0u64),
        |(d, at, k), n| {
            for _ in 0..n {
                *at = at.add(Duration::from_secs(1));
                *k += 1;
                black_box(d.update(*k * 1000, *at));
            }
        },
    );
}
