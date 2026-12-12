// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Ports the allocation half of explain_test.go: TestExplainIsSizedByTheDocument
//! (testing.AllocsPerRun) with a counting global allocator: a k=0 search must
//! cost at most three allocations per result, the Go budget.
//!
//! This test binary is the only code in the crate that is not
//! forbid(unsafe_code): implementing GlobalAlloc is an unsafe trait.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use runi_bm25::{Document, Index, Options};

struct Counting;

static ALLOCS: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every call is forwarded unchanged to the System allocator, which
// upholds GlobalAlloc's contract; the counter is a relaxed atomic and touches no
// memory the allocator hands out.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        // SAFETY: the caller's contract for alloc is passed straight through.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: ptr came from System.alloc/realloc with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        // SAFETY: the caller's contract for realloc is passed straight through.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

fn allocs_per_run(runs: usize, mut f: impl FnMut()) -> f64 {
    f(); // warm up, as AllocsPerRun does
    let before = ALLOCS.load(Ordering::Relaxed);
    for _ in 0..runs {
        f();
    }
    (ALLOCS.load(Ordering::Relaxed) - before) as f64 / runs as f64
}

// ports explain_test.go: TestExplainIsSizedByTheDocument (allocation budget)
#[test]
fn explain_allocations_per_result() {
    let query: Vec<String> = (0..20).map(|i| format!("q{i}")).collect();
    let docs: Vec<Document> = (0..50)
        .map(|i| {
            Document::new(
                i.to_string(),
                format!("{} filler words {}", query[i % 20], query[(i + 7) % 20]),
            )
        })
        .collect();
    let ix = Index::new(&docs, Options::default());
    let q = query.join(" ");
    let per_result = allocs_per_run(20, || {
        std::hint::black_box(ix.search(&q, 0));
    }) / docs.len() as f64;
    eprintln!("bm25 search: {per_result:.2} allocations per result (Go budget 3)");
    assert!(
        per_result <= 3.0,
        "{per_result:.2} allocations per result, want at most 3"
    );
}
