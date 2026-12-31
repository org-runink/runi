// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The allocation claims of fast_test.go, measured with a counting global
//! allocator in place of Go's testing.AllocsPerRun and runtime.MemStats.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use runi_salvage::{Object, Slot, decode, decode_general};

struct Counting;

thread_local! {
    static COUNT: Cell<(u64, u64)> = const { Cell::new((0, 0)) };
}

fn bump(bytes: usize) {
    let _ = COUNT.try_with(|c| {
        let (n, b) = c.get();
        c.set((n + 1, b + bytes as u64));
    });
}

// SAFETY: every method forwards to the system allocator unchanged; the only
// addition is a thread-local counter with a const initialiser and no
// destructor, which neither allocates nor can be re-entered.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        bump(l.size());
        // SAFETY: the caller upholds GlobalAlloc::alloc's contract.
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        // SAFETY: p was returned by System for this layout.
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        bump(n);
        // SAFETY: the caller upholds GlobalAlloc::realloc's contract.
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

/// (allocations, bytes) per call of f, after one warm-up call.
fn per_run(runs: u64, mut f: impl FnMut()) -> (f64, f64) {
    f();
    let (n0, b0) = COUNT.with(Cell::get);
    for _ in 0..runs {
        f();
    }
    let (n1, b1) = COUNT.with(Cell::get);
    (
        (n1 - n0) as f64 / runs as f64,
        (b1 - b0) as f64 / runs as f64,
    )
}

#[derive(Default)]
struct Verdict {
    id: i64,
    verdict: String,
    score: f64,
    notes: String,
}

impl Object for Verdict {
    const FIELDS: &'static [&'static str] = &["id", "verdict", "score", "notes"];
    fn field(&mut self, i: usize) -> Slot<'_> {
        match i {
            0 => Slot::I64(&mut self.id),
            1 => Slot::Str(&mut self.verdict),
            2 => Slot::F64(&mut self.score),
            _ => Slot::Str(&mut self.notes),
        }
    }
}

const REPLY: &str = "Sure — here is the result you asked for.\n\n```json\n{\"id\":7,\"verdict\":\"pass\",\"score\":0.37,\"notes\":\"line 7 of the reply\"}\n```\n\nLet me know if you need anything else.";

// ports fast_test.go: TestOrdinaryReplyTakesTheFastPath (the bytes half)
// Go measures that the fast path is taken by its bytes: under half the
// general path's, which parses into a json.RawMessage and again out of it.
// The Rust general path has no such copies (it validates in place and
// decodes straight into the fresh value), so both paths allocate only the
// decoded strings and the 2x margin cannot discriminate. That the fast path
// IS taken is asserted directly in src/tests/fast.rs; what is held here is
// that it never costs more, and costs nothing beyond the strings.
#[test]
fn ordinary_reply_costs_less_on_the_fast_path() {
    let mut v = Verdict::default();
    let (_, fast) = per_run(200, || decode(REPLY, &mut v).expect("decodes"));
    let (_, general) = per_run(200, || decode_general(REPLY, &mut v).expect("decodes"));
    assert!(
        v.id == 7 && v.verdict == "pass" && v.score == 0.37 && v.notes == "line 7 of the reply"
    );
    let strings = ("pass".len() + "line 7 of the reply".len()) as f64;
    assert!(
        fast <= general,
        "the fast path allocates {fast} bytes, the general one {general}"
    );
    assert!(
        fast <= 2.0 * strings,
        "the fast path allocates {fast} bytes for {strings} bytes of strings"
    );
}

// ports fast_test.go: TestProseIsNotParsed
#[test]
fn prose_is_not_parsed() {
    let mut v = Verdict::default();
    let (n, _) = per_run(50, || {
        let _ = decode("I could not answer that.", &mut v);
    });
    assert_eq!(n, 0.0, "prose allocated {n} times");
    // Control: the counter sees an allocation when there is one.
    let (n, _) = per_run(50, || {
        let _ = decode(r#"{"verdict":"x"}"#, &mut v);
    });
    assert!(n >= 1.0, "the counter missed the decoded string");
}
