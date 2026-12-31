// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Ports delim_test.go: TestAllocationBudgets (testing.AllocsPerRun) with a
//! counting global allocator. The budgets are the Go package's: 13,000
//! allocations to decode 2,000 rows into structs, 12,500 into a map, 13,500 to
//! encode the structs.
//!
//! This test binary is the only code in the crate that is not
//! forbid(unsafe_code): implementing GlobalAlloc is an unsafe trait.

use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use runi_toon::{Value, decode, encode, object, toon_struct};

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
    f();
    let before = ALLOCS.load(Ordering::Relaxed);
    for _ in 0..runs {
        f();
    }
    (ALLOCS.load(Ordering::Relaxed) - before) as f64 / runs as f64
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct Finding {
        id: i64 => json "id",
        severity: String => json "severity",
        file: String => json "file",
        line: i64 => json "line",
        score: f64 => json "score",
    }
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct Report {
        findings: Vec<Finding> => json "findings",
    }
}

fn bench_structs(n: usize) -> Report {
    Report {
        findings: (0..n)
            .map(|i| Finding {
                id: i as i64,
                severity: ["low", "high", "medium"][i % 3].into(),
                file: format!("internal/pkg{}/file.go", i % 40),
                line: (i % 900) as i64,
                score: (i % 97) as f64 / 8.0,
            })
            .collect(),
    }
}

fn bench_doc(n: usize) -> Value {
    let rows = (0..n)
        .map(|i| {
            object([
                ("id", Value::Int(i as i64)),
                ("severity", Value::from(["low", "high", "medium"][i % 3])),
                (
                    "file",
                    Value::from(format!("internal/pkg{}/file.go", i % 40)),
                ),
                ("line", Value::Int((i % 900) as i64)),
            ])
        })
        .collect();
    object([("findings", Value::Array(rows))])
}

// ports delim_test.go: TestAllocationBudgets
#[test]
fn allocation_budgets() {
    let r = bench_structs(2000);
    let text = encode(&r).unwrap();
    let generic = encode(&bench_doc(2000)).unwrap();
    type Case<'a> = (&'a str, f64, Box<dyn Fn() + 'a>);
    let cases: [Case<'_>; 3] = [
        (
            "decode into structs",
            13000.0,
            Box::new(|| {
                std::hint::black_box(decode::<Report>(&text).unwrap());
            }),
        ),
        (
            "decode into a map",
            12500.0,
            Box::new(|| {
                std::hint::black_box(decode::<BTreeMap<String, Value>>(&generic).unwrap());
            }),
        ),
        (
            "encode structs",
            13500.0,
            Box::new(|| {
                std::hint::black_box(encode(&r).unwrap());
            }),
        ),
    ];
    for (name, budget, run) in cases {
        let got = allocs_per_run(5, &*run);
        eprintln!("toon {name}: {got:.0} allocations (Go budget {budget:.0})");
        assert!(
            got <= budget,
            "{name}: {got:.0} allocations, budget {budget:.0}"
        );
    }
}
