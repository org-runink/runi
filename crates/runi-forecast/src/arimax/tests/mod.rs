// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Ports of every arimax *_test.go, one module per Go file.

mod accuracy_test;
mod arimax_test;
mod bench_test;
mod coverage_test;
mod differencing_test;
mod edgecases_test;
mod example_test;
mod numerics_test;
mod property_test;

/// The Go tests' tiny deterministic generator (lcg in arimax_test.go).
pub(super) struct Lcg(pub u64);

impl Lcg {
    pub fn next(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
    }
}

#[track_caller]
pub(super) fn close_to(got: f64, want: f64, tol: f64, what: &str) {
    assert!(
        (got - want).abs() <= tol,
        "{what}: got {got:.6}, want {want:.6} (tol {tol})"
    );
}

/// synth from bench_test.go.
pub(super) fn synth(seed: u64, n: usize, phi: f64, beta: f64) -> (Vec<f64>, Vec<f64>) {
    let mut g = Lcg(seed);
    let mut y = vec![0.0; n];
    let mut x = vec![0.0; n];
    let mut e = 0.0;
    for i in 0..n {
        x[i] = (i as f64 / 11.0).sin() * 10.0 + i as f64 * 0.01;
        e = phi * e + g.next();
        y[i] = 5.0 + beta * x[i] + e;
    }
    (y, x)
}

pub(super) fn ord(p: usize, d: usize, q: usize) -> super::Order {
    super::Order { p, d, q }
}
