// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

// ports classical_perf_xyz_test.go: the four Benchmark*XYZ functions live in
// benches/season.rs on the same series. This checks the b.Fatal guards: every
// benchmarked call succeeds on that series.

use super::super::{classical, decompose};
use super::{GoRand, opts, wave};

pub(super) fn bench_series_xyz(n: usize, period: usize) -> Vec<f64> {
    let mut r = GoRand::new(7, 11);
    (0..n)
        .map(|i| 100.0 + 0.05 * i as f64 + 10.0 * wave(i, period) + r.norm_float64())
        .collect()
}

// ports classical_perf_xyz_test.go: BenchmarkClassicalXYZ, BenchmarkDecomposeNoBreaksXYZ,
// BenchmarkDecomposeBreaksXYZ, BenchmarkDecomposeAutoXYZ (their error guards)
#[test]
fn bench_inputs_decompose() {
    let x = bench_series_xyz(4000, 24);
    classical(&x, 24).expect("classical");
    decompose(&x, opts(24, 0, -1)).expect("no breaks");
    decompose(&x, opts(24, 0, 0)).expect("breaks");
    let d = decompose(&x, opts(0, 0, 0)).expect("auto");
    // Go 1.27 reports 48 (two cycles of 24) for this series as well.
    assert_eq!(d.period, 48);
}
