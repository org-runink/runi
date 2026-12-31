// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

// ports bench_test.go: the Benchmark* functions live in benches/arimax.rs; the
// file's helper `synth` is in tests/mod.rs. This checks that the bench inputs
// fit, which the Go benchmarks assert with b.Fatal.

use super::super::fit;
use super::{ord, synth};

// ports bench_test.go: BenchmarkFit / BenchmarkForecast (their b.Fatal guards)
#[test]
fn bench_inputs_fit_and_forecast() {
    for n in [100, 500, 2000] {
        let (y, x) = synth(1, n, 0.6, 2.5);
        fit(&y, &x, 1, ord(1, 0, 1)).expect("fit");
    }
    let (y, x) = synth(2, 2000, 0.6, 2.5);
    let m = fit(&y, &x, 1, ord(1, 0, 1)).expect("fit");
    m.forecast(24, &[0.0; 24], 0.05).expect("forecast");
}
