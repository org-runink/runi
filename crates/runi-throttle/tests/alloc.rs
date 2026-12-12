// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Go's alloc_test.go. Go measures with testing.AllocsPerRun; Rust has no
//! such hook, so this test binary installs a counting global allocator and
//! counts the allocations made on the calling thread while a closure runs.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use runi_throttle::*;

struct Counting;

thread_local! {
    static ALLOCS: Cell<u64> = const { Cell::new(0) };
}

// SAFETY: every method forwards to the system allocator unchanged; the only
// addition is a thread-local counter with a const initialiser and no
// destructor, which neither allocates nor can be re-entered.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let _ = ALLOCS.try_with(|c| c.set(c.get() + 1));
        // SAFETY: the caller upholds GlobalAlloc::alloc's contract.
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        // SAFETY: p was returned by System for this layout.
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        let _ = ALLOCS.try_with(|c| c.set(c.get() + 1));
        // SAFETY: the caller upholds GlobalAlloc::realloc's contract.
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

/// Allocations per call of f, averaged over runs after one warm-up call, as
/// testing.AllocsPerRun.
fn allocs_per_run(runs: u64, mut f: impl FnMut()) -> f64 {
    f();
    let before = ALLOCS.with(Cell::get);
    for _ in 0..runs {
        f();
    }
    (ALLOCS.with(Cell::get) - before) as f64 / runs as f64
}

fn t0() -> Time {
    Time::utc(2026, 1, 1, 0, 0, 0, 0)
}

// ports alloc_test.go: TestZeroAllocs
#[test]
fn zero_allocs() {
    let mut bk = Bucket::new(2.0, 3).expect("bucket");
    let mut bg = Quota::new(3, 2 * Duration::SECOND, t0()).expect("quota");
    let mut br = Breaker::new(2, 2 * Duration::SECOND, 2).expect("breaker");
    let mut full = Backoff::new(
        Jitter::Full,
        Duration::MILLISECOND,
        Duration::SECOND,
        Some(Pcg::new(1, 1 ^ 0x9e37_79b9_7f4a_7c15)),
    )
    .expect("full");
    let mut src = Pcg::new(1, 2);
    let mut dec = Backoff::new(
        Jitter::Decorrelated,
        Duration::MILLISECOND,
        Duration::SECOND,
        Some(&mut src),
    )
    .expect("dec");
    // Eight keys, each allowed then refused; each comes round again just as
    // its period ends, so the table keeps expiring and re-admitting keys at
    // a fixed size.
    let mut cd = Cooldown::<i64>::new(2 * Duration::SECOND, 8).expect("cooldown");
    let sb = SharedBucket::new(2.0, 3).expect("shared bucket");
    let sbr = SharedBreaker::new(2, 2 * Duration::SECOND, 2).expect("shared breaker");
    let mut i = 0i64;
    let mut at = t0();
    let next = |i: &mut i64, at: &mut Time| {
        *i += 1;
        *at += 250 * Duration::MILLISECOND;
    };
    let check = |name: &str, n: f64| assert_eq!(n, 0.0, "{name}: {n} allocations per call, want 0");

    check(
        "Bucket.allow",
        allocs_per_run(1000, || {
            next(&mut i, &mut at);
            bk.allow(at);
            bk.allow(at);
        }),
    );
    check(
        "Bucket.allow_n",
        allocs_per_run(1000, || {
            next(&mut i, &mut at);
            bk.allow_n(at, i % 4);
        }),
    );
    check(
        "Quota.allow",
        allocs_per_run(1000, || {
            next(&mut i, &mut at);
            bg.allow(at);
        }),
    );
    check(
        "Quota.allow_n",
        allocs_per_run(1000, || {
            next(&mut i, &mut at);
            bg.allow_n(at, i % 3);
        }),
    );
    check(
        "Breaker.allow+record",
        allocs_per_run(1000, || {
            next(&mut i, &mut at);
            br.allow(at);
            br.record(i % 5 < 2, at);
        }),
    );
    check(
        "Backoff.next/full",
        allocs_per_run(1000, || {
            full.next();
            i += 1;
            if i % 20 == 0 {
                full.reset();
            }
        }),
    );
    check(
        "Backoff.next/decorrelated",
        allocs_per_run(1000, || {
            dec.next();
        }),
    );
    // Go's map holds eight keys in its first bucket; std's HashMap regrows
    // once on the way to eight, so the table is brought to its working size
    // (one full round of the keys) before it is measured.
    for _ in 0..16 {
        next(&mut i, &mut at);
        cd.allow(i % 8, at);
    }
    check(
        "Cooldown.allow",
        allocs_per_run(1000, || {
            next(&mut i, &mut at);
            cd.allow(i % 8, at);
            cd.allow(i % 8, at);
        }),
    );
    check(
        "Cooldown.sweep",
        allocs_per_run(1000, || {
            next(&mut i, &mut at);
            cd.sweep(at);
        }),
    );
    check(
        "queries",
        allocs_per_run(1000, || {
            next(&mut i, &mut at);
            let _ = bk.tokens(at) + bg.remaining(at);
            let _ = bk.next(at);
            let _ = bk.next_n(at, 2);
            let _ = bg.window_end(at);
            let _ = cd.next(&(i % 8), at);
            let _ = br.state(at);
        }),
    );
    check(
        "SharedBucket.allow",
        allocs_per_run(1000, || {
            next(&mut i, &mut at);
            sb.allow(at);
            sb.allow(at);
        }),
    );
    check(
        "SharedBreaker.allow+record",
        allocs_per_run(1000, || {
            next(&mut i, &mut at);
            sbr.allow(at);
            sbr.record(i % 5 < 2, at);
        }),
    );
    assert!(
        bk.denied() > 0
            && bk.allowed() > 0
            && bg.denied() > 0
            && br.transitions() >= 3
            && cd.allowed() >= 1000
            && cd.denied() >= 1000,
        "a closure never changed its outcome; the test misses a path"
    );
    assert!(sb.denied() > 0 && sb.allowed() > 0 && sbr.transitions() >= 3);
}

// ports alloc_test.go: TestZeroAllocsCanFail
// The same measurement does see an allocation when there is one: a cooldown
// that grows its table allocates.
#[test]
fn zero_allocs_can_fail() {
    let mut k = 0i64;
    let mut cd = Cooldown::<i64>::new(Duration::HOUR, 0).expect("cooldown");
    let n = allocs_per_run(100, || {
        // A fresh table per call, as Go's NewCooldown, plus its first key.
        let mut c = Cooldown::<i64>::new(Duration::SECOND, 0).expect("cooldown");
        c.allow(1, t0());
        k += 1;
        cd.allow(k, t0());
    });
    assert!(
        n > 0.0,
        "the allocation counter reported 0 for a table that grows"
    );
}
