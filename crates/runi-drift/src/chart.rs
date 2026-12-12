// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use crate::{Error, Signal, invalid};

/// An exponentially weighted moving average control chart: it signals when a
/// smoothed series leaves a band around a target level.
///
/// z_t = λ·x_t + (1−λ)·z_{t−1}, z_0 = target, and the band at sample t is
/// target ± L·σ·sqrt(λ/(2−λ)·(1 − (1−λ)^(2t))): the exact standard deviation
/// of z_t for independent samples, starting at λσ and widening to the
/// asymptotic σ·sqrt(λ/(2−λ)).
///
/// Use it for small shifts that persist. Method: S. W. Roberts,
/// Technometrics 1(3), 1959; exact-variance limits: Lucas and Saccucci,
/// Technometrics 32(1), 1990.
///
/// target and σ are the in-control mean and standard deviation, yours to
/// supply. `Copy`. NaN and ±Inf are skipped, counted, and do not advance t.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EwmaChart {
    target: f64,
    lambda: f64,
    q2: f64,   // (1−λ)², the factor decay shrinks by per sample
    wide: f64, // L·σ·sqrt(λ/(2−λ)), the asymptotic half-width

    z: f64,
    pub(crate) decay: f64, // (1−λ)^(2t), a running product so add needs no pow
    n: i64,
    skipped: i64,
}

impl EwmaChart {
    /// A chart around `target` for a series with in-control standard
    /// deviation `sigma` > 0, smoothing `lambda` in (0, 1] and limit width
    /// `l` > 0 in units of the statistic's own standard deviation. All
    /// finite. lambda = 1 is a plain Shewhart chart.
    pub fn new(target: f64, sigma: f64, lambda: f64, l: f64) -> Result<EwmaChart, Error> {
        if !target.is_finite() {
            return Err(invalid("target", target, "finite"));
        }
        if !(sigma > 0.0 && sigma.is_finite()) {
            return Err(invalid("sigma", sigma, "finite and > 0"));
        }
        if !(lambda > 0.0 && lambda <= 1.0) {
            return Err(invalid("lambda", lambda, "in (0, 1]"));
        }
        if !(l > 0.0 && l.is_finite()) {
            return Err(invalid("L", l, "finite and > 0"));
        }
        let q = 1.0 - lambda;
        Ok(EwmaChart {
            target,
            lambda,
            q2: q * q,
            wide: l * sigma * (lambda / (2.0 - lambda)).sqrt(),
            z: target,
            decay: 1.0,
            n: 0,
            skipped: 0,
        })
    }

    /// `EwmaChart::new(target, sigma, 0.2, 3)`: the literature's working
    /// values. Measured with the exact band, the in-control average run
    /// length is about 560 samples and a one-sigma shift is detected in
    /// about 10.
    pub fn with_defaults(target: f64, sigma: f64) -> Result<EwmaChart, Error> {
        EwmaChart::new(target, sigma, 0.2, 3.0)
    }

    /// Folds `x` into the statistic and reports whether it is now outside
    /// the limits for this sample. A signal resets nothing. It does not
    /// allocate.
    pub fn add(&mut self, x: f64) -> Signal {
        if !x.is_finite() {
            self.skipped += 1;
            return Signal::None;
        }
        self.z = self.lambda * x + (1.0 - self.lambda) * self.z;
        self.n += 1;
        if self.decay != 0.0 {
            self.decay *= self.q2;
            // Below 2⁻⁵⁴, 1 − decay rounds to exactly 1, so zeroing it
            // changes no limit; left alone it would sit on a subnormal.
            if self.decay <= f64::from_bits(0x3C9 << 52) {
                self.decay = 0.0;
            }
        }
        let (lo, hi) = self.limits();
        if self.z > hi {
            Signal::Up
        } else if self.z < lo {
            Signal::Down
        } else {
            Signal::None
        }
    }

    /// z_t, the smoothed series; target before the first sample.
    pub fn statistic(&self) -> f64 {
        self.z
    }

    /// The band (lo, hi) for the current sample count; the single point
    /// target at t = 0.
    pub fn limits(&self) -> (f64, f64) {
        let mut w = self.wide;
        if self.decay != 0.0 {
            w *= (1.0 - self.decay).sqrt();
        }
        (self.target - w, self.target + w)
    }

    /// The number of samples judged.
    pub fn n(&self) -> i64 {
        self.n
    }

    /// The number of non-finite values refused.
    pub fn skipped(&self) -> i64 {
        self.skipped
    }

    /// Restarts at z = target and t = 0, keeping the parameters.
    pub fn reset(&mut self) {
        (self.z, self.decay, self.n, self.skipped) = (self.target, 1.0, 0, 0);
    }
}
