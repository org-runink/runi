// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use std::time::Duration;

use crate::Time;

/// Summarises the gaps between reading times: the last, the mean, the
/// shortest and the longest.
///
/// A poller that is itself starved reads late, and a producer that has
/// stalled sends nothing; watching the gaps shows both. [`Intervals::late`]
/// says the last gap exceeded what you expect, [`Intervals::max`] shows the
/// worst since reset, and a mean well below the nominal period shows readings
/// arriving in bursts.
///
/// The mean is exact: the sum of the gaps is held as a 128-bit count of
/// nanoseconds and divided only when [`Intervals::mean`] is called,
/// truncating to the nanosecond. Each gap is at most `i64::MAX` ns, so the
/// sum cannot overflow for any realistic count.
///
/// The first time is a baseline. A time not after the previous one is
/// skipped, counted, and leaves the baseline where it was. `late` can only
/// judge a gap that has closed: to see one still open, compare the current
/// time with the time of your last reading.
///
/// The default value is empty and ready to use. `Copy`; one per series.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Intervals {
    last_at: Time,
    baseline: bool,
    n: i64,
    skipped: i64,
    last: Duration,
    min: Duration,
    max: Duration,
    sum: u128, // Σ gaps in ns
}

impl Intervals {
    /// Records a reading taken at time `at`. It does not allocate.
    pub fn add(&mut self, at: Time) {
        if !self.baseline {
            (self.last_at, self.baseline) = (at, true);
            return;
        }
        let Some(d) = at.elapsed_since(self.last_at) else {
            self.skipped += 1;
            return;
        };
        self.last_at = at;
        if self.n == 0 || d < self.min {
            self.min = d;
        }
        if d > self.max {
            self.max = d;
        }
        self.last = d;
        self.n += 1;
        self.sum += d.as_nanos();
    }

    /// The number of gaps recorded: one fewer than the times accepted.
    pub fn n(&self) -> i64 {
        self.n
    }

    /// The number of times not after their predecessor.
    pub fn skipped(&self) -> i64 {
        self.skipped
    }

    /// The most recent gap, zero when none.
    pub fn last(&self) -> Duration {
        self.last
    }

    /// The shortest gap, zero when none.
    pub fn min(&self) -> Duration {
        self.min
    }

    /// The longest gap, zero when none.
    pub fn max(&self) -> Duration {
        self.max
    }

    /// The mean gap, truncated to the nanosecond, zero when none.
    pub fn mean(&self) -> Duration {
        if self.n == 0 {
            return Duration::ZERO;
        }
        // The quotient is at most the largest gap, below 2^63.
        Duration::from_nanos((self.sum / self.n as u128) as u64)
    }

    /// Whether the last gap exceeded `threshold`; false when no gap has been
    /// recorded.
    pub fn late(&self, threshold: Duration) -> bool {
        self.n > 0 && self.last > threshold
    }

    /// Forgets every time and gap and both counts.
    pub fn reset(&mut self) {
        *self = Intervals::default();
    }
}
