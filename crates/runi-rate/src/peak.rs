// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use crate::Time;

/// The largest value seen since the last reset, and the time it was seen.
///
/// It is the summary a periodic report wants: "the busiest second since the
/// last report, and when", after which the report calls [`Peak::reset`]. It
/// does not decay and does not forget on its own; for the largest of the last
/// n values use [`crate::Window`].
///
/// Ties keep the first: a value equal to the peak does not move
/// [`Peak::at`]. Times are stored as given and need not increase; a larger
/// value replaces the peak whatever its time. NaN and ±Inf are skipped and
/// counted.
///
/// The default value is an empty peak, ready to use. `Copy`; one per series.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Peak {
    max: f64,
    at: Time,
    n: i64,
    skipped: i64,
}

impl Peak {
    /// Offers `x`, seen at time `at`. It does not allocate.
    pub fn add(&mut self, x: f64, at: Time) {
        if !x.is_finite() {
            self.skipped += 1;
            return;
        }
        if self.n == 0 || x > self.max {
            (self.max, self.at) = (x, at);
        }
        self.n += 1;
    }

    /// The largest value added since reset, NaN when none has been.
    pub fn max(&self) -> f64 {
        if self.n == 0 { f64::NAN } else { self.max }
    }

    /// The time the maximum was first reached, [`Time::ZERO`] when nothing
    /// has been added.
    pub fn at(&self) -> Time {
        self.at
    }

    /// The number of values added since reset, skipped ones not included.
    pub fn n(&self) -> i64 {
        self.n
    }

    /// The number of non-finite values refused.
    pub fn skipped(&self) -> i64 {
        self.skipped
    }

    /// Forgets the peak and both counts.
    pub fn reset(&mut self) {
        *self = Peak::default();
    }
}
