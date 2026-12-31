// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! No Go benchmark exists for budget. These time the shared-state paths:
//! allowance (lock-free) and begin+end of a phase, on one thread and with
//! every core working distinct phases of one budget.

use std::hint::black_box;
use std::time::{Duration, Instant};

use runi_budget::*;

fn main() {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let names: Vec<String> = (0..threads).map(|i| format!("p{i}")).collect();
    let plan = Plan {
        total: Duration::from_secs(3600),
        phases: names
            .iter()
            .map(|n| Phase::new(n.clone(), 0, Duration::ZERO, Duration::ZERO))
            .collect(),
        ..Plan::default()
    };
    let b = Budget::new(plan).expect("plan");
    let bg = Ctx::background();
    const N: u64 = 400_000;

    let t = Instant::now();
    for _ in 0..N {
        black_box(b.allowance(black_box("p0")));
    }
    println!(
        "allowance 1 thread                  {:>9.1} ns/op",
        t.elapsed().as_nanos() as f64 / N as f64
    );

    let t = Instant::now();
    for _ in 0..N {
        let (ctx, _) = b.begin(&bg, "p0");
        b.end(Some(&ctx), "p0", None);
    }
    println!(
        "begin+end 1 thread                  {:>9.1} ns/op",
        t.elapsed().as_nanos() as f64 / N as f64
    );

    let per = N / 4;
    let t = Instant::now();
    std::thread::scope(|s| {
        for n in &names {
            let (b, bg) = (&b, &bg);
            s.spawn(move || {
                for _ in 0..per {
                    let (ctx, _) = b.begin(bg, n);
                    b.end(Some(&ctx), n, None);
                }
            });
        }
    });
    let ops = per as f64 * threads as f64;
    let el = t.elapsed().as_nanos() as f64;
    println!(
        "begin+end all cores ({threads} threads)   {:>9.1} ns/op  ({:.2} Mops/s)",
        el / ops,
        ops / el * 1e3
    );
}
