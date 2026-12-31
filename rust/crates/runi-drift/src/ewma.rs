// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use crate::{Error, invalid};

/// An exponentially weighted moving average: each new value moves the
/// average a fixed fraction alpha of the way towards itself,
/// v_t = v_{t−1} + alpha·(x_t − v_{t−1}).
///
/// It describes a level; it does not test one (see [`crate::EwmaChart`]). The
/// first value initialises the average rather than being blended with an
/// implicit zero. The average counts samples, not time: for readings at
/// irregular times use [`crate::Decayed`].
///
/// Method: R. G. Brown, Statistical Forecasting for Inventory Control, 1959.
///
/// Build one with [`Ewma::new`] or [`Ewma::with_half_life`]. `Copy`. NaN and
/// ±Inf are skipped and counted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ewma {
    alpha: f64,
    value: f64,
    n: i64,
    skipped: i64,
}

impl Ewma {
    /// An average with smoothing factor alpha in (0, 1].
    pub fn new(alpha: f64) -> Result<Ewma, Error> {
        if !(alpha > 0.0 && alpha <= 1.0) {
            return Err(invalid("alpha", alpha, "in (0, 1]"));
        }
        Ok(Ewma {
            alpha,
            value: 0.0,
            n: 0,
            skipped: 0,
        })
    }

    /// An average in which a value's weight halves every `samples` samples:
    /// alpha = 1 − 2^(−1/samples). `samples` must be finite and positive.
    pub fn with_half_life(samples: f64) -> Result<Ewma, Error> {
        if !(samples > 0.0 && samples.is_finite()) {
            return Err(invalid("samples", samples, "finite and > 0"));
        }
        // −expm1(−ln2/s): for long half-lives 2^(−1/s) rounds to 1 and the
        // plain subtraction would return alpha = 0.
        Ewma::new(-(-std::f64::consts::LN_2 / samples).exp_m1())
    }

    /// Folds `x` into the average. It does not allocate.
    pub fn add(&mut self, x: f64) {
        if !x.is_finite() {
            self.skipped += 1;
            return;
        }
        if self.n == 0 {
            self.value = x;
        } else {
            self.value += self.alpha * (x - self.value);
        }
        self.n += 1;
    }

    /// The current average, NaN before the first value.
    pub fn value(&self) -> f64 {
        if self.n == 0 { f64::NAN } else { self.value }
    }

    /// The smoothing factor.
    pub fn alpha(&self) -> f64 {
        self.alpha
    }

    /// The number of values folded in.
    pub fn n(&self) -> i64 {
        self.n
    }

    /// The number of non-finite values refused.
    pub fn skipped(&self) -> i64 {
        self.skipped
    }

    /// Forgets every value and the skip count, keeping alpha.
    pub fn reset(&mut self) {
        *self = Ewma {
            alpha: self.alpha,
            value: 0.0,
            n: 0,
            skipped: 0,
        };
    }
}
