// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Go's throttle benchmarks (alloc_test.go), one loop each, plus the shared
//! types single-threaded and across every core.

use std::hint::black_box;
use std::time::Instant;

use runi_throttle::*;

const N: u64 = 2_000_000;

fn report(name: &str, ops: u64, f: impl FnOnce()) {
    let start = Instant::now();
    f();
    let ns = start.elapsed().as_nanos() as f64 / ops as f64;
    println!("{name:<40} {ns:>9.2} ns/op");
}

fn t0() -> Time {
    Time::utc(2026, 1, 1, 0, 0, 0, 0)
}

/// Runs `per` iterations of `f(thread, i)` on every core at once and reports
/// the wall time per operation (all threads together) and the throughput.
fn all_cores(name: &str, per: u64, f: impl Fn(u64, u64) + Sync) {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()) as u64;
    let start = Instant::now();
    std::thread::scope(|s| {
        for t in 0..threads {
            let f = &f;
            s.spawn(move || {
                for i in 0..per {
                    f(t, i);
                }
            });
        }
    });
    let el = start.elapsed().as_nanos() as f64;
    let ops = (threads * per) as f64;
    println!(
        "{name:<40} {:>9.2} ns/op  ({threads} threads, {:.1} Mops/s)",
        el / ops,
        ops / el * 1e3
    );
}

fn main() {
    // BenchmarkBucketAllow
    let mut bk = Bucket::new(1000.0, 10).expect("bucket");
    report("BucketAllow", N, || {
        let mut at = t0();
        for _ in 0..N {
            at += Duration::MILLISECOND;
            black_box(bk.allow(black_box(at)));
        }
    });

    // BenchmarkQuotaAllow
    let mut q = Quota::new(100, Duration::SECOND, t0()).expect("quota");
    report("QuotaAllow", N, || {
        let mut at = t0();
        for _ in 0..N {
            at += Duration::MILLISECOND;
            black_box(q.allow(black_box(at)));
        }
    });

    // BenchmarkCooldownAllow
    let mut cd = Cooldown::<u64>::new(Duration::SECOND, 0).expect("cooldown");
    report("CooldownAllow", N, || {
        let mut at = t0();
        for i in 0..N {
            at += Duration::MILLISECOND;
            black_box(cd.allow(i % 1024, black_box(at)));
        }
    });

    // BenchmarkBackoffNext
    let mut bo = Backoff::new(
        Jitter::Decorrelated,
        Duration::MILLISECOND,
        Duration::MINUTE,
        Some(Pcg::new(1, 1 ^ 0x9e37_79b9_7f4a_7c15)),
    )
    .expect("backoff");
    report("BackoffNext", N, || {
        for _ in 0..N {
            black_box(bo.next());
        }
    });

    // BenchmarkBreaker
    let mut br = Breaker::new(3, Duration::SECOND, 1).expect("breaker");
    report("Breaker", N, || {
        let mut at = t0();
        for i in 0..N {
            at += 100 * Duration::MILLISECOND;
            if br.allow(black_box(at)) {
                br.record(i % 4 != 0, at);
            }
        }
    });

    // The shared forms, one thread and then every core.
    let sb = SharedBucket::new(1000.0, 10).expect("bucket");
    report("SharedBucket.allow 1 thread", N, || {
        let mut at = t0();
        for _ in 0..N {
            at += Duration::MILLISECOND;
            black_box(sb.allow(black_box(at)));
        }
    });
    let sb = SharedBucket::new(1000.0, 10).expect("bucket");
    all_cores("SharedBucket.allow all cores", N / 4, |_, i| {
        black_box(sb.allow(t0().add(i as i64 * Duration::MILLISECOND)));
    });

    let sbr = SharedBreaker::new(3, Duration::SECOND, 1).expect("breaker");
    report("SharedBreaker 1 thread", N, || {
        let mut at = t0();
        for i in 0..N {
            at += 100 * Duration::MILLISECOND;
            if sbr.allow(black_box(at)) {
                sbr.record(i % 4 != 0, at);
            }
        }
    });
    let sbr = SharedBreaker::new(3, Duration::SECOND, 1).expect("breaker");
    all_cores("SharedBreaker all cores", N / 4, |_, i| {
        let at = t0().add(i as i64 * 100 * Duration::MILLISECOND);
        if sbr.allow(at) {
            sbr.record(i % 4 != 0, at);
        }
    });
    // A healthy dependency: every call succeeds, the lock-free path.
    let ok = SharedBreaker::new(3, Duration::SECOND, 1).expect("breaker");
    all_cores("SharedBreaker healthy all cores", N / 4, |_, i| {
        let at = t0().add(i as i64 * Duration::MILLISECOND);
        if ok.allow(at) {
            ok.record(true, at);
        }
    });
}
