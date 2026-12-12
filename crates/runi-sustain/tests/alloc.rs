// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! ports alloc_test.go: TestZeroAllocs and TestZeroAllocsCanFail. Go has
//! testing.AllocsPerRun; here a counting global allocator in this test
//! binary, per thread, so the harness's own threads are not counted.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::hint::black_box;
use std::time::Duration;

use runi_sustain::{Band, Debounce, Delay, Direction, Edge, Hysteresis, NofM, Slew, Time};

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

const SEVERITIES: [Edge; 2] = [
    Edge {
        up: 70.0,
        down: 65.0,
    },
    Edge {
        up: 90.0,
        down: 85.0,
    },
];

// ports alloc_test.go: TestZeroAllocs
#[test]
fn zero_allocs() {
    let sec = Duration::from_secs(1);
    let mut h = Hysteresis::new(Direction::High, 1.0, -1.0, Duration::ZERO).unwrap();
    let mut hd = Hysteresis::new(Direction::Low, -1.0, 1.0, 3 * sec).unwrap();
    let mut b = Band::new(Duration::ZERO, &SEVERITIES).unwrap();
    let mut w = NofM::new(Direction::High, 0.0, 2, 64).unwrap();
    let mut d = Debounce::new(
        Delay {
            duration: sec,
            readings: 2,
        },
        Delay {
            duration: Duration::ZERO,
            readings: 2,
        },
    );
    let mut s = Slew::new(1.0, 2.0).unwrap();
    let (mut x, mut i, mut at) = (0.0f64, 0i64, Time::from_nanos(0));
    let mut limited = false;
    let next = |x: &mut f64, i: &mut i64, at: &mut Time| {
        *i += 1;
        *x = (*i % 5 - 2) as f64;
        *at = at.add(sec);
    };
    assert_eq!(
        per_run(1000, || {
            next(&mut x, &mut i, &mut at);
            black_box(h.update(x, at));
        }),
        0,
        "Hysteresis::update"
    );
    assert_eq!(
        per_run(1000, || {
            next(&mut x, &mut i, &mut at);
            black_box(hd.update(x, at));
        }),
        0,
        "Hysteresis::update/held"
    );
    assert_eq!(
        per_run(1000, || {
            next(&mut x, &mut i, &mut at);
            black_box(b.update(60.0 + 15.0 * x, at));
        }),
        0,
        "Band::update"
    );
    assert_eq!(
        per_run(1000, || {
            next(&mut x, &mut i, &mut at);
            black_box(w.update(x, at));
        }),
        0,
        "NofM::update"
    );
    assert_eq!(
        per_run(1000, || {
            next(&mut x, &mut i, &mut at);
            black_box(d.update(i % 6 < 3, at));
        }),
        0,
        "Debounce::update"
    );
    assert_eq!(
        per_run(1000, || {
            next(&mut x, &mut i, &mut at);
            black_box(s.update(10.0 * x, at));
            limited = limited || s.limited();
        }),
        0,
        "Slew::update"
    );
    assert_eq!(
        per_run(1000, || {
            next(&mut x, &mut i, &mut at);
            black_box(h.in_state(at) + b.in_state(at) + w.in_state(at) + d.in_state(at));
        }),
        0,
        "in_state"
    );
    assert!(
        h.transitions() > 0
            && hd.held() > 0
            && b.transitions() > 0
            && w.transitions() > 0
            && d.transitions() > 0
            && limited,
        "a closure never changed its state; the test misses the change path"
    );
    assert_eq!(
        per_run(1000, || {
            h.reset();
            b.reset();
            w.reset();
            d.reset();
            s.reset();
        }),
        0,
        "reset"
    );
}

// ports alloc_test.go: TestZeroAllocsCanFail
// Band::new copies its edges, the one allocation in this crate, and it is
// caught.
#[test]
fn zero_allocs_can_fail() {
    let mut sink = Band::default();
    assert!(
        per_run(100, || sink =
            black_box(Band::new(Duration::ZERO, &SEVERITIES).unwrap()))
            > 0,
        "the counter reported 0 for Band::new, which allocates"
    );
    black_box(sink);
}
