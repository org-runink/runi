// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use crate::{Error, Signal, go_max, go_min, invalid, two_sided};

/// The Page–Hinkley test for a change in the mean of a series whose level is
/// not known in advance: CUSUM with the target replaced by the running mean
/// of everything seen since the last reset.
///
/// With mean_t the mean of x_1..x_t it keeps m⁺_t = Σ (x_i − mean_i − δ),
/// M⁺_t = min(0, m⁺_1, …), m⁻_t = Σ (x_i − mean_i + δ), M⁻_t = max(0, m⁻_1, …),
/// and signals Up when m⁺ − M⁺ > λ and Down when M⁻ − m⁻ > λ (the larger
/// when both, Up on a tie).
///
/// Method: Page, Biometrika 41, 1954; Hinkley, Biometrika 58(3), 1971; the
/// running-mean form of Gama et al., ACM Computing Surveys 46(4), 2014.
///
/// δ = σ/2 and λ = 5σ give an in-control average run length of about 480
/// samples. Reset after acting on a signal. `Copy`. NaN and ±Inf are skipped
/// and counted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageHinkley {
    delta: f64,
    pub(crate) lambda: f64,

    n: i64,
    mean: f64,
    up: f64,
    up_min: f64,
    dn: f64,
    dn_max: f64,
    skipped: i64,
}

impl PageHinkley {
    /// A two-sided test with tolerance `delta` >= 0 and threshold `lambda`
    /// > 0, both finite.
    pub fn new(delta: f64, lambda: f64) -> Result<PageHinkley, Error> {
        if !(delta >= 0.0 && delta.is_finite()) {
            return Err(invalid("delta", delta, "finite and >= 0"));
        }
        if !(lambda > 0.0 && lambda.is_finite()) {
            return Err(invalid("lambda", lambda, "finite and > 0"));
        }
        Ok(PageHinkley {
            delta,
            lambda,
            n: 0,
            mean: 0.0,
            up: 0.0,
            up_min: 0.0,
            dn: 0.0,
            dn_max: 0.0,
            skipped: 0,
        })
    }

    /// Folds `x` in and reports whether either side is past lambda. A signal
    /// changes nothing. It does not allocate.
    pub fn add(&mut self, x: f64) -> Signal {
        if !x.is_finite() {
            self.skipped += 1;
            return Signal::None;
        }
        self.n += 1;
        self.mean += (x - self.mean) / self.n as f64;
        let d = x - self.mean;
        self.up += d - self.delta;
        self.up_min = go_min(self.up_min, self.up);
        self.dn += d + self.delta;
        self.dn_max = go_max(self.dn_max, self.dn);
        two_sided(self.up - self.up_min, self.dn_max - self.dn, self.lambda)
    }

    /// The evidence for each direction, (m⁺ − M⁺, M⁻ − m⁻). Never negative.
    pub fn statistic(&self) -> (f64, f64) {
        (self.up - self.up_min, self.dn_max - self.dn)
    }

    /// The number of samples folded in.
    pub fn n(&self) -> i64 {
        self.n
    }

    /// The number of non-finite values refused.
    pub fn skipped(&self) -> i64 {
        self.skipped
    }

    /// Forgets the mean and both sums, keeping delta and lambda.
    pub fn reset(&mut self) {
        *self = PageHinkley::new(self.delta, self.lambda).unwrap_or(*self);
    }
}
