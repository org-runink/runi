// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

// ports fastpath_test.go: BenchmarkMedian3, BenchmarkSlope365, BenchmarkTrend365

mod common;

use std::hint::black_box;

fn main() {
    let x = [3.0, 1.0, 2.0];
    common::bench("Median3", 20_000_000, || runi_stats::median(black_box(&x)));

    let y: Vec<f64> = (0..365).map(|i| f64::from(i % 17)).collect();
    common::bench("Slope365", 2_000_000, || runi_stats::slope(black_box(&y)));
    common::bench("Trend365", 1_000_000, || runi_stats::trend(black_box(&y)));
}
