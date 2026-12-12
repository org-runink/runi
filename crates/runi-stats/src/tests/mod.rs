// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Ports of the Go package's *_test.go files, one module per file. The Go
//! tests drive math/rand, math/rand/v2 and testing/quick; these use the seeded
//! SplitMix64 below instead, so the random draws differ while every property,
//! golden value and tolerance is the Go one.

mod fastpath_test;
mod lgamma_test;
mod mad_test;
mod prep_test;
mod property_test;
mod significance_test;
mod spearman_sprk_test;
mod stats_test;
mod trend_closedform_test;

/// SplitMix64 with a Marsaglia-polar normal: deterministic, std only.
pub(crate) struct Rng {
    state: u64,
    spare: Option<f64>,
}

impl Rng {
    pub(crate) fn new(a: u64, b: u64) -> Rng {
        Rng {
            state: a.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ b.rotate_left(29),
            spare: None,
        }
    }

    pub(crate) fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in [0, 1).
    pub(crate) fn float64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Uniform in [0, n). n must be > 0.
    pub(crate) fn intn(&mut self, n: usize) -> usize {
        ((u128::from(self.next_u64()) * n as u128) >> 64) as usize
    }

    /// A standard normal deviate.
    pub(crate) fn norm(&mut self) -> f64 {
        if let Some(v) = self.spare.take() {
            return v;
        }
        loop {
            let u = 2.0 * self.float64() - 1.0;
            let v = 2.0 * self.float64() - 1.0;
            let s = u * u + v * v;
            if s > 0.0 && s < 1.0 {
                let m = (-2.0 * s.ln() / s).sqrt();
                self.spare = Some(v * m);
                return u * m;
            }
        }
    }

    /// testing/quick's float64: uniform magnitude up to f64::MAX, random sign.
    pub(crate) fn quick_float64(&mut self) -> f64 {
        let f = self.float64() * f64::MAX;
        if self.next_u64() & 1 == 1 { -f } else { f }
    }
}

/// testing/quick's default size and MaxCount scale.
pub(crate) const QUICK_SIZE: usize = 50;

/// The Go tests' `approx`: NaN matches only NaN; otherwise |got-want| <= tol.
#[track_caller]
pub(crate) fn approx(got: f64, want: f64, tol: f64, what: &str) {
    if want.is_nan() {
        assert!(got.is_nan(), "{what} = {got}; want NaN");
        return;
    }
    assert!((got - want).abs() <= tol, "{what} = {got}; want {want}");
}

/// Bit-level equality that lets NaN match NaN.
pub(crate) fn same_or_both_nan(a: f64, b: f64) -> bool {
    a == b || (a.is_nan() && b.is_nan())
}
