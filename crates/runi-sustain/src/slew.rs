// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use std::time::Duration;

use crate::{Clock, Error, Time, invalid};

/// A rate limiter: its output moves toward its input, but by no more than a
/// set amount per second of the readings' own time.
///
/// Over an interval of Δt seconds the output rises by at most rise·Δt and
/// falls by at most fall·Δt, and it never passes the input. Either rate may
/// be +Inf, which removes the limit in that direction. The first reading sets
/// the output to the input. When limited, the output is exactly old ± rate·Δt
/// as one floating-point addition rounds it.
///
/// Skipped readings leave no trace; the next accepted reading's Δt covers the
/// skipped interval.
///
/// Method: the rate limiter of control engineering (Åström and Hägglund,
/// Advanced PID Control, 2006), in sampled form over irregular intervals.
///
/// Build one with [`Slew::new`]. `Copy`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slew {
    rise: f64,
    fall: f64,
    out: f64,
    limited: bool,
    pub(crate) c: Clock,
}

impl Slew {
    /// A limiter that rises by at most `rise` and falls by at most `fall`
    /// per second. Both must be > 0; +Inf means no limit.
    pub fn new(rise: f64, fall: f64) -> Result<Slew, Error> {
        if rise.is_nan() || rise <= 0.0 {
            return Err(invalid("rise", rise, "> 0"));
        }
        if fall.is_nan() || fall <= 0.0 {
            return Err(invalid("fall", fall, "> 0"));
        }
        Ok(Slew {
            rise,
            fall,
            out: 0.0,
            limited: false,
            c: Clock::default(),
        })
    }

    /// Moves the output toward reading `x` taken at `at` and returns the new
    /// output; [`Slew::value`], unchanged, for a skipped reading. It does not
    /// allocate.
    pub fn update(&mut self, x: f64, at: Time) -> f64 {
        if !x.is_finite() {
            self.c.skipped += 1;
            return self.value();
        }
        let (first, prev) = (!self.c.started, self.c.last);
        if !self.c.accept(at) {
            return self.value();
        }
        self.limited = false;
        if first {
            self.out = x;
            return x;
        }
        let dt = Duration::from_nanos(at.since(prev) as u64).as_secs_f64();
        if x > self.out {
            let lim = self.out + self.rise * dt;
            if x > lim {
                (self.out, self.limited) = (lim, true);
                return lim;
            }
        } else if x < self.out {
            let lim = self.out - self.fall * dt;
            if x < lim {
                (self.out, self.limited) = (lim, true);
                return lim;
            }
        }
        self.out = x;
        x
    }

    /// The current output, NaN before the first reading.
    pub fn value(&self) -> f64 {
        if self.c.started { self.out } else { f64::NAN }
    }

    /// Whether the last accepted reading was out of reach.
    pub fn limited(&self) -> bool {
        self.limited
    }

    /// The number of readings refused.
    pub fn skipped(&self) -> i64 {
        self.c.skipped
    }

    /// Forgets the output and zeroes the skip count, keeping the rates.
    pub fn reset(&mut self) {
        (self.out, self.limited, self.c) = (0.0, false, Clock::default());
    }
}
