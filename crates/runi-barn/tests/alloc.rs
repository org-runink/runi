// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The log is replayed in time linear in its length: bytes allocated while opening
//! a table are counted with a counting global allocator in this test binary, which
//! holds only this one test. Bytes are counted per thread, so the parallel
//! data-file readers are not involved: Version reads no data.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use runi_barn::{MemStore, Options, Row, Table};
use runi_context::Context;
use runi_seal::Kek;

struct Counting;
thread_local! {
    static BYTES: Cell<u64> = const { Cell::new(0) };
}

fn bump(n: usize) {
    let _ = BYTES.try_with(|c| c.set(c.get() + n as u64));
}

// SAFETY: every method forwards to the system allocator unchanged; the only
// addition is a thread-local counter, which cannot affect the memory returned.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        bump(l.size());
        // SAFETY: same contract as the caller's.
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        // SAFETY: same contract as the caller's.
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        bump(n);
        // SAFETY: same contract as the caller's.
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

#[test]
fn replaying_the_log_is_linear_in_its_length() {
    let ctx = Context::background();
    let st = std::sync::Arc::new(MemStore::new());
    let kek = || Kek::from_bytes([5; 32], "alloc").unwrap();
    // No checkpoints: this is about the replay itself.
    let tb = Table::open(
        st.clone(),
        kek(),
        "acme",
        "events",
        Options::default().checkpoint_interval(0),
    )
    .unwrap();
    const COMMITS: i64 = 400;
    for i in 0..COMMITS {
        tb.put(&ctx, &[Row::new(format!("k{i:04}"), b"v".to_vec())])
            .unwrap();
    }
    const BUDGET: u64 = 8 << 20; // cloning the file set per entry was tens of MiB
    let cold_read = || {
        let cold = Table::open(st.clone(), kek(), "acme", "events", Options::default()).unwrap();
        assert_eq!(cold.version(&ctx).unwrap(), COMMITS);
    };
    cold_read(); // warm
    const RUNS: u64 = 10;
    let before = BYTES.with(Cell::get);
    for _ in 0..RUNS {
        cold_read();
    }
    let per = (BYTES.with(Cell::get) - before) / RUNS;
    println!("a cold read of a {COMMITS}-commit log allocates {per} bytes");
    assert!(
        per <= BUDGET,
        "replaying {COMMITS} commits allocated {per} bytes; budget {BUDGET}"
    );
}
