// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Ports the Benchmark* functions of alloc_test.go (sustain). Each value type is per
//! series, so the all-core rows run one independent series per thread
//! (std::thread::scope over available_parallelism) and report aggregate
//! wall time per operation.

use std::hint::black_box;
use std::sync::Barrier;
use std::time::{Duration, Instant};

use runi_sustain::{Band, Debounce, Delay, Direction, Edge, Hysteresis, NofM, Slew, Time};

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
        "HysteresisUpdate",
        || {
            (
                Hysteresis::new(Direction::High, 1.0, -1.0, sec).unwrap(),
                t0,
            )
        },
        |(h, at), n| {
            for i in 0..n {
                *at = at.add(sec);
                black_box(h.update((i % 5) as f64 - 2.0, *at));
            }
        },
    );
    run(
        "BandUpdate",
        || {
            let e = [
                Edge {
                    up: 70.0,
                    down: 65.0,
                },
                Edge {
                    up: 90.0,
                    down: 85.0,
                },
            ];
            (Band::new(Duration::ZERO, &e).unwrap(), t0)
        },
        |(b, at), n| {
            for i in 0..n {
                *at = at.add(sec);
                black_box(b.update((i % 50 + 50) as f64, *at));
            }
        },
    );
    run(
        "NofMUpdate",
        || (NofM::new(Direction::High, 0.5, 3, 5).unwrap(), t0),
        |(w, at), n| {
            for i in 0..n {
                *at = at.add(sec);
                black_box(w.update((i & 1) as f64, *at));
            }
        },
    );
    run(
        "DebounceUpdate",
        || {
            let on = Delay {
                duration: 2 * sec,
                readings: 0,
            };
            let off = Delay {
                duration: Duration::ZERO,
                readings: 2,
            };
            (Debounce::new(on, off), t0)
        },
        |(d, at), n| {
            for i in 0..n {
                *at = at.add(sec);
                black_box(d.update(i % 7 < 4, *at));
            }
        },
    );
    run(
        "SlewUpdate",
        || (Slew::new(1.0, 2.0).unwrap(), t0),
        |(s, at), n| {
            for i in 0..n {
                *at = at.add(sec);
                black_box(s.update((i % 10) as f64, *at));
            }
        },
    );
}
