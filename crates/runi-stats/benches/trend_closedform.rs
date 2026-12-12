// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

// ports trend_closedform_bench_test.go: BenchmarkTrendClosedFormN100k

mod common;

use std::hint::black_box;

fn main() {
    // 100,000 points of a 0.001-per-step drift under unit noise.
    let mut r = common::Rng::new(7 ^ (11 << 32));
    let y: Vec<f64> = (0..100_000)
        .map(|i| 0.001 * f64::from(i) + r.norm())
        .collect();
    common::bench("TrendClosedFormN100k", 5_000, || {
        runi_stats::trend(black_box(&y))
    });
}
