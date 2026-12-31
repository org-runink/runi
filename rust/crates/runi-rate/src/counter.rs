// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use std::time::Duration;

use crate::{Error, Time, invalid};

/// What one pair of counter readings says: the counter rose by `delta` over
/// `interval`, which is `per_second` per second.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    /// The increase since the previous reading, wraps included.
    pub delta: u64,
    /// The time between the two readings, always > 0.
    pub interval: Duration,
    /// `delta` divided by `interval` in seconds: finite and >= 0.
    pub per_second: f64,
}

/// Turns successive readings of a cumulative counter into per-interval
/// increases and rates, across wraps and resets.
///
/// A counter of width w bits counts modulo 2^w (RFC 2578 §7.1.6). When a
/// reading is below the previous one, the increase across one wrap is
/// (total − previous) mod 2^w. But a fall is also what a reset looks like, so
/// a decrease is taken as a wrap when the increase it implies is at most half
/// the modulus, 2^(w−1), and as a reset otherwise. A 64-bit counter is never
/// taken to have wrapped: every decrease is a reset. Read a counter often
/// enough that it moves by well under half its range between readings.
///
/// The first reading, and the first after a reset, is a baseline and yields
/// no rate. A reading whose time is not after the previous one is skipped and
/// counted in [`Counter::skipped`], leaving the baseline where it was. A total
/// above 2^w − 1 cannot come from a w-bit counter; it is counted in
/// [`Counter::invalid`], before any other check, and also leaves the baseline
/// alone.
///
/// Build one with [`Counter::new`]. `Copy`, and needs no lock: one per series.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Counter {
    width: u32,
    mask: u64, // 2^width − 1, the largest valid total
    half: u64, // 2^(width−1), the largest increase accepted across a wrap

    last: u64,
    last_at: Time,
    baseline: bool,

    resets: i64,
    wraps: i64,
    skipped: i64,
    invalid: i64,
}

impl Counter {
    /// A counter of the given width in bits, 1 to 64: one that wraps to zero
    /// after 2^width − 1.
    pub fn new(width: u32) -> Result<Counter, Error> {
        if !(1..=64).contains(&width) {
            return Err(invalid("width", width, "1..64"));
        }
        Ok(Counter {
            width,
            mask: u64::MAX >> (64 - width),
            half: 1u64 << (width - 1),
            last: 0,
            last_at: Time::ZERO,
            baseline: false,
            resets: 0,
            wraps: 0,
            skipped: 0,
            invalid: 0,
        })
    }

    /// Reports the counter's total as read at time `at`. Returns the increase
    /// and rate since the previous reading, or `None` for a baseline, a reset,
    /// a reading not after the previous one, or a total too large for the
    /// width. It does not allocate.
    pub fn update(&mut self, total: u64, at: Time) -> Option<Reading> {
        if total > self.mask {
            self.invalid += 1;
            return None;
        }
        if !self.baseline {
            (self.last, self.last_at, self.baseline) = (total, at, true);
            return None;
        }
        let Some(dt) = at.elapsed_since(self.last_at) else {
            self.skipped += 1;
            return None;
        };
        // Modular difference: exact for an increase, and for a decrease the
        // increase across one wrap.
        let delta = total.wrapping_sub(self.last) & self.mask;
        if total < self.last {
            if self.width == 64 || delta > self.half {
                self.resets += 1;
                (self.last, self.last_at) = (total, at);
                return None;
            }
            self.wraps += 1;
        }
        (self.last, self.last_at) = (total, at);
        // Integer difference first: totals near 2^64 differ by small amounts
        // that would vanish in f64. The quotient is at most 2^64 per
        // nanosecond, so it is always finite.
        Some(Reading {
            delta,
            interval: dt,
            per_second: delta as f64 / dt.as_secs_f64(),
        })
    }

    /// The counter's width in bits.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// The number of decreases taken as counter resets.
    pub fn resets(&self) -> i64 {
        self.resets
    }

    /// The number of decreases taken as wraps past the maximum.
    pub fn wraps(&self) -> i64 {
        self.wraps
    }

    /// The number of readings not after their predecessor.
    pub fn skipped(&self) -> i64 {
        self.skipped
    }

    /// The number of totals above 2^width − 1.
    pub fn invalid(&self) -> i64 {
        self.invalid
    }

    /// Forgets the baseline and every count, keeping the width.
    pub fn reset(&mut self) {
        *self = Counter {
            last: 0,
            last_at: Time::ZERO,
            baseline: false,
            resets: 0,
            wraps: 0,
            skipped: 0,
            invalid: 0,
            ..*self
        };
    }
}
