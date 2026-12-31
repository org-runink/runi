// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use std::time::Duration;

use runi_rate::Time;

use crate::Error;

/// Turns a cumulative counter, read at irregular times, into an
/// exponentially decayed average rate: the "average over the last 10/60/300
/// s" operating systems publish beside such totals.
///
/// Each update takes the rate over the interval since the last one,
/// r = Δtotal/Δt, and blends it in with e = exp(−Δt/window),
/// a = a·e + r·(1−e): exact for irregular sampling, so a reading's weight is
/// the time it covers. After one window of a new constant rate the average
/// has moved 1 − 1/e of the way. The first rate initialises the average.
///
/// A total lower than the previous one is treated as a reset: a new
/// baseline, no rate, counted in [`Decayed::resets`]. Readings at or before
/// the previous one are skipped, counted, and leave the baseline.
///
/// Method: D. J. Wright, Management Science 32(4), 1986, applied to the
/// interval-average rate.
///
/// Build one with [`Decayed::new`]. `Copy`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Decayed {
    window: Duration,

    last: u64,
    last_at: Time,
    baseline: bool,
    avg: f64,
    rated: bool,

    resets: i64,
    skipped: i64,
}

impl Decayed {
    /// An averager with time constant `window` > 0.
    pub fn new(window: Duration) -> Result<Decayed, Error> {
        if window.is_zero() {
            return Err(crate::invalid("window", window.as_secs_f64(), "> 0"));
        }
        Ok(Decayed {
            window,
            last: 0,
            last_at: Time::ZERO,
            baseline: false,
            avg: 0.0,
            rated: false,
            resets: 0,
            skipped: 0,
        })
    }

    /// Reports the counter's total as read at `at`, and returns the average
    /// rate in total-per-second when the reading produced a rate; `None` for
    /// the first reading, a reading not after the previous one, and a
    /// counter reset ([`Decayed::value`] then still holds the average). It
    /// does not allocate.
    pub fn update(&mut self, total: u64, at: Time) -> Option<f64> {
        if !self.baseline {
            (self.last, self.last_at, self.baseline) = (total, at, true);
            return None;
        }
        let Some(dt) = at.elapsed_since(self.last_at) else {
            self.skipped += 1;
            return None;
        };
        if total < self.last {
            self.resets += 1;
            (self.last, self.last_at) = (total, at);
            return None;
        }
        // Integer difference first: totals near 2^64 differ by amounts f64
        // cannot see.
        let r = (total - self.last) as f64 / dt.as_secs_f64();
        (self.last, self.last_at) = (total, at);
        if !self.rated {
            (self.avg, self.rated) = (r, true);
            return Some(r);
        }
        // a + (r−a)·(1−e), with 1−e from expm1 so readings much closer
        // together than the window keep their weight.
        let x = -(dt.as_nanos() as f64) / self.window.as_nanos() as f64;
        self.avg += (r - self.avg) * -x.exp_m1();
        Some(self.avg)
    }

    /// The current average rate, NaN before the first rate.
    pub fn value(&self) -> f64 {
        if self.rated { self.avg } else { f64::NAN }
    }

    /// The time constant.
    pub fn window(&self) -> Duration {
        self.window
    }

    /// The number of readings below their predecessor, taken as resets.
    pub fn resets(&self) -> i64 {
        self.resets
    }

    /// The number of readings not after their predecessor.
    pub fn skipped(&self) -> i64 {
        self.skipped
    }

    /// Forgets the baseline, the average and both counts, keeping the
    /// window.
    pub fn reset(&mut self) {
        *self = Decayed {
            window: self.window,
            last: 0,
            last_at: Time::ZERO,
            baseline: false,
            avg: 0.0,
            rated: false,
            resets: 0,
            skipped: 0,
        };
    }
}
