// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

/// A running mean and variance in one pass and fixed memory.
///
/// The textbook one-pass method keeps Σx and Σx² and, on data far from zero,
/// returns mostly rounding. Welford's update keeps the mean and the sum of
/// squared deviations from it instead, so nothing large is ever subtracted
/// from anything large.
///
/// Method: B. P. Welford, Technometrics 4(3), 1962. [`Welford::merge`] is the
/// pairwise combination of Chan, Golub and LeVeque, The American Statistician
/// 37(3), 1983, so per-shard (per-thread) accumulators combine at the end.
///
/// The default value is an empty accumulator. `Copy`, which is how a snapshot
/// is taken. NaN and ±Inf are skipped and counted. Finite values whose
/// squared spread overflows f64 give a variance of +Inf, never NaN or a
/// negative number; the mean stays finite.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Welford {
    n: i64,
    mean: f64,
    pub(crate) m2: f64, // Σ (x − mean)², the corrected sum of squares
    skipped: i64,
}

impl Welford {
    /// Folds `x` into the running statistics. It does not allocate.
    pub fn add(&mut self, x: f64) {
        if !x.is_finite() {
            self.skipped += 1;
            return;
        }
        self.n += 1;
        let n = self.n as f64;
        let d = x - self.mean;
        if d.is_infinite() {
            // x and the mean are both near the f64 limit with opposite
            // signs: weighting each before adding keeps the mean finite.
            self.mean += x / n - self.mean / n;
        } else {
            self.mean += d / n;
        }
        // d·(x − new mean): both factors share a sign, m2 never decreases.
        self.m2 += d * (x - self.mean);
    }

    /// The number of values folded in.
    pub fn n(&self) -> i64 {
        self.n
    }

    /// The number of non-finite values refused.
    pub fn skipped(&self) -> i64 {
        self.skipped
    }

    /// The arithmetic mean, NaN when nothing has been added.
    pub fn mean(&self) -> f64 {
        if self.n == 0 { f64::NAN } else { self.mean }
    }

    /// The sample variance, with the n−1 divisor, NaN below two values.
    pub fn variance(&self) -> f64 {
        if self.n < 2 {
            f64::NAN
        } else {
            self.m2 / (self.n - 1) as f64
        }
    }

    /// The population variance, with the n divisor, NaN when empty.
    pub fn pop_variance(&self) -> f64 {
        if self.n == 0 {
            f64::NAN
        } else {
            self.m2 / self.n as f64
        }
    }

    /// The square root of [`Welford::variance`].
    pub fn std_dev(&self) -> f64 {
        self.variance().sqrt()
    }

    /// Folds `o` into `self`, as if every value added to `o` had been added
    /// here, skipped ones included. Equal to one pass up to rounding.
    pub fn merge(&mut self, o: &Welford) {
        self.skipped += o.skipped;
        if o.n == 0 {
            return;
        }
        if self.n == 0 {
            (self.n, self.mean, self.m2) = (o.n, o.mean, o.m2);
            return;
        }
        let n = self.n + o.n;
        let d = o.mean - self.mean;
        let share = o.n as f64 / n as f64;
        if d.is_infinite() {
            self.mean = self.mean * (1.0 - share) + o.mean * share; // as in add: no overflow
        } else {
            self.mean += d * share;
        }
        self.m2 += o.m2 + d * d * (self.n as f64 * o.n as f64 / n as f64);
        self.n = n;
    }

    /// Empties the accumulator, the skip count included.
    pub fn reset(&mut self) {
        *self = Welford::default();
    }
}
