// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

// ports fastpath_test.go: TestQuantileAllocations
//
// Go's testing.AllocsPerRun has no std analogue, so this test binary installs
// a counting global allocator. It is its own crate (an integration test) so
// the library itself stays #![forbid(unsafe_code)]; the counter is per thread
// so the test harness's own allocations on other threads are not counted.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Counting;

thread_local! {
    static ALLOCS: Cell<usize> = const { Cell::new(0) };
}

// SAFETY: every method forwards unchanged to the system allocator, which
// upholds GlobalAlloc's contract; the only addition is bumping a thread-local
// counter, which neither allocates nor touches the memory being managed.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOCS.try_with(|c| c.set(c.get() + 1));
        // SAFETY: same layout the caller handed us, as System requires.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: ptr came from System.alloc with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let _ = ALLOCS.try_with(|c| c.set(c.get() + 1));
        // SAFETY: ptr/layout came from this allocator, which is System.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

/// The average allocations per call of f over `runs` calls, like Go's
/// testing.AllocsPerRun (one warm-up call first).
fn allocs_per_run(runs: usize, mut f: impl FnMut()) -> f64 {
    f();
    let before = ALLOCS.with(Cell::get);
    for _ in 0..runs {
        f();
    }
    (ALLOCS.with(Cell::get) - before) as f64 / runs as f64
}

#[test]
fn quantile_allocations() {
    let short = [3.0, 1.0, 2.0];
    let a = allocs_per_run(100, || {
        std::hint::black_box(runi_stats::median(&short));
    });
    assert_eq!(a, 0.0, "Median of 3: allocations");

    let full = [0.0; 32];
    let a = allocs_per_run(100, || {
        std::hint::black_box(runi_stats::median(&full));
    });
    assert_eq!(a, 0.0, "Median of 32: allocations");

    // Distinct values: a column of one repeated value runs quickSelect out of
    // budget and falls back to the radix sort, which allocates its own buffer.
    let long: Vec<f64> = (0..1000).map(|i| f64::from((i * 7919) % 1000)).collect();
    let a = allocs_per_run(100, || {
        std::hint::black_box(runi_stats::quantile(&long, 0.9));
    });
    assert_eq!(a, 1.0, "Quantile of 1000: allocations");

    let y = vec![0.0; 365];
    let a = allocs_per_run(100, || {
        std::hint::black_box(runi_stats::slope(&y));
    });
    assert_eq!(a, 0.0, "Slope: allocations");

    // New for the Rust port: Spearman's per-thread scratch means a repeated
    // call on one thread allocates nothing, as Go's sync.Pool does.
    let x: Vec<f64> = (0..5000).map(f64::from).collect();
    let a = allocs_per_run(20, || {
        let _ = std::hint::black_box(runi_stats::spearman(&x, &x));
    });
    assert_eq!(a, 0.0, "Spearman (warm scratch): allocations");
}

// The counter must be able to fail: a call that does allocate is counted.
#[test]
fn allocation_counter_counts() {
    let a = allocs_per_run(10, || {
        std::hint::black_box(vec![1u8; 64]);
    });
    assert_eq!(a, 1.0);
}
