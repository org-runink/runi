// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use crate::{Error, Signal, invalid, two_sided};

/// The two-sided tabular cumulative-sum test for a shift in the mean away
/// from a known target.
///
/// S⁺_t = max(0, S⁺_{t−1} + x_t − target − k) and
/// S⁻_t = max(0, S⁻_{t−1} + target − x_t − k); a side signals once it exceeds
/// h. Set k to half the shift you want to catch: for that size it is the
/// fastest detector at a given false-alarm rate (Moustakides, Annals of
/// Statistics 14(4), 1986). [`Cusum::since`] estimates when the shift began
/// (Montgomery's estimate).
///
/// Method: E. S. Page, Biometrika 41(1/2), 1954; tabular form and run-length
/// tables: D. C. Montgomery, Introduction to Statistical Quality Control.
///
/// k and h are in the data's units. A signal does not reset the statistics.
/// `Copy`. NaN and ±Inf are skipped and counted. Each side is capped at the
/// largest finite f64, so no finite input can turn the statistics into Inf
/// or NaN.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cusum {
    pub(crate) target: f64,
    pub(crate) k: f64,
    pub(crate) h: f64,

    up: f64,
    down: f64,
    up_run: i64,
    down_run: i64,
    n: i64,
    skipped: i64,
}

impl Cusum {
    /// A two-sided CUSUM around `target` with slack `k` >= 0 and decision
    /// interval `h` > 0, all finite and in the data's units.
    pub fn new(target: f64, k: f64, h: f64) -> Result<Cusum, Error> {
        if !target.is_finite() {
            return Err(invalid("target", target, "finite"));
        }
        if !(k >= 0.0 && k.is_finite()) {
            return Err(invalid("k", k, "finite and >= 0"));
        }
        if !(h > 0.0 && h.is_finite()) {
            return Err(invalid("h", h, "finite and > 0"));
        }
        Ok(Cusum {
            target,
            k,
            h,
            up: 0.0,
            down: 0.0,
            up_run: 0,
            down_run: 0,
            n: 0,
            skipped: 0,
        })
    }

    /// `Cusum::new(target, 0.5·sigma, 5·sigma)` for a series with in-control
    /// standard deviation sigma > 0: Montgomery's k = σ/2, h = 5σ, an
    /// in-control average run length of about 465 samples and about 10.4 to
    /// detect a one-sigma shift.
    pub fn with_defaults(target: f64, sigma: f64) -> Result<Cusum, Error> {
        if !(sigma > 0.0 && sigma.is_finite()) {
            return Err(invalid("sigma", sigma, "finite and > 0"));
        }
        Cusum::new(target, 0.5 * sigma, 5.0 * sigma)
    }

    /// Folds `x` into both sums and reports Up when S⁺ > h, Down when
    /// S⁻ > h, the larger when both, Up on a tie. It does not allocate.
    pub fn add(&mut self, x: f64) -> Signal {
        if !x.is_finite() {
            self.skipped += 1;
            return Signal::None;
        }
        self.n += 1;
        self.up = side(self.up, x - self.target - self.k, &mut self.up_run);
        self.down = side(self.down, self.target - x - self.k, &mut self.down_run);
        two_sided(self.up, self.down, self.h)
    }

    /// S⁺, the evidence for an upward shift. Never negative.
    pub fn upper(&self) -> f64 {
        self.up
    }

    /// S⁻, the evidence for a downward shift. Never negative.
    pub fn lower(&self) -> f64 {
        self.down
    }

    /// The number of consecutive samples, ending with the latest, for which
    /// the leading side (the larger, Up on a tie) has been above zero: the
    /// shift started at sample `n() − since() + 1`. 0 while both are zero.
    pub fn since(&self) -> i64 {
        if self.up >= self.down {
            self.up_run
        } else {
            self.down_run
        }
    }

    /// The number of samples folded in.
    pub fn n(&self) -> i64 {
        self.n
    }

    /// The number of non-finite values refused.
    pub fn skipped(&self) -> i64 {
        self.skipped
    }

    /// Sets both sums to zero, keeping target, k and h, and clears the
    /// counts.
    pub fn reset(&mut self) {
        *self = Cusum {
            up: 0.0,
            down: 0.0,
            up_run: 0,
            down_run: 0,
            n: 0,
            skipped: 0,
            ..*self
        };
    }
}

/// One half of the CUSUM: min(max(0, s + step), MAX). The cap keeps the sum
/// finite after inputs near the f64 limit, so it drains like any other.
fn side(s: f64, step: f64, run: &mut i64) -> f64 {
    let s = crate::go_min(crate::go_max(0.0, s + step), f64::MAX);
    if s > 0.0 {
        *run += 1;
    } else {
        *run = 0;
    }
    s
}
