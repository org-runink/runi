// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! ports alloc_test.go: TestZeroAllocs and TestZeroAllocsCanFail. Go has
//! testing.AllocsPerRun; here a counting global allocator in this test
//! binary, per thread, so the harness's own threads are not counted.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::hint::black_box;
use std::time::Duration;

use runi_drift::{Cusum, Decayed, Ewma, EwmaChart, PageHinkley, Time, Welford};

struct Counting;
thread_local! {
    // A const-initialised Cell has no destructor and never allocates.
    static ALLOCS: Cell<u64> = const { Cell::new(0) };
}

fn bump() {
    let _ = ALLOCS.try_with(|c| c.set(c.get() + 1));
}

// SAFETY: every method forwards to the system allocator unchanged; the only
// addition is a thread-local counter increment, which cannot affect the memory
// returned.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        bump();
        // SAFETY: same contract as the caller's.
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        // SAFETY: same contract as the caller's.
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        bump();
        // SAFETY: same contract as the caller's.
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

/// Like Go's testing.AllocsPerRun: the average over `runs`, after one warm-up.
fn per_run(runs: u64, mut f: impl FnMut()) -> u64 {
    f();
    let before = ALLOCS.with(Cell::get);
    for _ in 0..runs {
        f();
    }
    (ALLOCS.with(Cell::get) - before) / runs
}

// ports alloc_test.go: TestZeroAllocs
#[test]
fn zero_allocs() {
    let mut w = Welford::default();
    let mut e = Ewma::new(0.1).unwrap();
    let mut c = EwmaChart::with_defaults(0.0, 1.0).unwrap();
    let mut cu = Cusum::with_defaults(0.0, 1.0).unwrap();
    let mut p = PageHinkley::new(0.5, 5.0).unwrap();
    let mut d = Decayed::new(Duration::from_secs(60)).unwrap();
    let mut other = Welford::default();
    other.add(1.0);
    other.add(2.0);
    let (mut x, mut total, mut at) = (0.0f64, 0u64, Time::from_nanos(0));
    assert_eq!(
        per_run(1000, || {
            x += 1.0;
            w.add(black_box(x))
        }),
        0,
        "Welford::add"
    );
    assert_eq!(
        per_run(1000, || w.merge(black_box(&other))),
        0,
        "Welford::merge"
    );
    assert_eq!(
        per_run(1000, || {
            x += 1.0;
            e.add(black_box(x))
        }),
        0,
        "Ewma::add"
    );
    assert_eq!(
        per_run(1000, || {
            x = -x + 0.1;
            black_box(c.add(x));
        }),
        0,
        "EwmaChart::add"
    );
    assert_eq!(
        per_run(1000, || {
            x = -x + 0.1;
            black_box(cu.add(x));
        }),
        0,
        "Cusum::add"
    );
    assert_eq!(
        per_run(1000, || {
            x = -x + 0.1;
            black_box(p.add(x));
        }),
        0,
        "PageHinkley::add"
    );
    assert_eq!(
        per_run(1000, || {
            total += 7;
            at = at.add(Duration::from_secs(1));
            black_box(d.update(total, at));
        }),
        0,
        "Decayed::update"
    );
}

// ports alloc_test.go: TestZeroAllocsCanFail
#[test]
fn zero_allocs_can_fail() {
    let mut sink: Vec<f64> = Vec::new();
    assert!(
        per_run(100, || sink = black_box(vec![0.0; 8])) > 0,
        "the counter reported 0 for a call that allocates"
    );
    black_box(sink);
}
