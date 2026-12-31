// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

// ports perfbench_sprk_test.go: BenchmarkSpearman200kSPRK, BenchmarkPearson200kSPRK

mod common;

use std::hint::black_box;

fn main() {
    // n normal deviates, and a second column that is 0.6 of the first plus
    // independent noise.
    let mut r = common::Rng::new(7 ^ (11 << 32));
    let n = 200_000;
    let mut xs = Vec::with_capacity(n);
    let mut ys = Vec::with_capacity(n);
    for _ in 0..n {
        let x = r.norm();
        xs.push(x);
        ys.push(0.6 * x + r.norm());
    }
    common::bench("Spearman200k", 200, || {
        runi_stats::spearman(black_box(&xs), black_box(&ys))
    });
    common::bench("Pearson200k", 2_000, || {
        runi_stats::pearson(black_box(&xs), black_box(&ys))
    });

    // Parallelism (owner addendum): throughput of independent calls fanned
    // out across every core, which is how callers use a pure function.
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let calls_per_thread = 20;
    let start = std::time::Instant::now();
    std::thread::scope(|s| {
        for _ in 0..cores {
            s.spawn(|| {
                for _ in 0..calls_per_thread {
                    let _ = black_box(runi_stats::spearman(black_box(&xs), black_box(&ys)));
                }
            });
        }
    });
    let total = (cores * calls_per_thread) as f64;
    let ns = start.elapsed().as_nanos() as f64 / total;
    println!(
        "{:<40} {:>9} calls {ns:>14.1} ns/op (aggregate, {cores} threads)",
        "Spearman200k/fan-out serial calls", total as u64
    );
}
