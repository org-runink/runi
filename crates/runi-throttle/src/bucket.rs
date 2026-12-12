// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use crate::{Duration, Invalid, Steps, Time};

/// A token bucket: it allows on average `rate` actions per second, and up to
/// `burst` of them at once after a quiet spell.
///
/// The bucket holds at most `burst` tokens and gains one every 1/rate
/// seconds; an action takes one token, or n for [`allow_n`](Bucket::allow_n),
/// and is refused when there are not enough. Over any stretch of time of
/// length t, then, at most burst + ⌊t·rate⌋ tokens are taken. A test holds
/// every bucket to that bound over every pair of its own allowed actions.
///
/// Method: the generic cell rate algorithm (GCRA) in its virtual-scheduling
/// form, ATM Forum, Traffic Management Specification Version 4.0
/// (af-tm-0056.000), 1996, and ITU-T Recommendation I.371. Rather than a
/// count of tokens that grows with time, GCRA keeps a theoretical arrival
/// time (TAT): the time at which the bucket would be full again if nothing
/// more were taken. A request for n tokens at time t conforms when
/// TAT + n·T − burst·T ≤ t, T being the interval between tokens, and then
/// moves TAT to max(TAT, t) + n·T.
///
/// Here TAT is kept as a debt: TAT minus the latest time, in whole
/// nanoseconds, between 0 and burst·T. T is 1/rate rounded once, in
/// [`new`](Bucket::new), to the nearest nanosecond; every step after that is
/// integer addition, subtraction and comparison, so a bucket run for years
/// admits exactly what the arithmetic says.
///
/// A time before the latest one the bucket has seen is taken as the latest
/// (and counted in [`late`](Bucket::late)).
///
/// The default value refuses every action; build a working one with
/// [`new`](Bucket::new).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Bucket {
    interval: i64, // T: nanoseconds per token
    burst: i64,
    limit: i64, // burst·T: the most debt the bucket may hold
    debt: i64,  // TAT − latest time, nanoseconds, in [0, limit]
    pub(crate) c: Steps,
    allowed: i64,
    denied: i64,
}

impl Bucket {
    /// A full bucket that gains `rate` tokens per second and holds at most
    /// `burst`. `rate` must be finite and positive with 1/rate between 1 ns
    /// and 2⁶³ ns once rounded to whole nanoseconds, and `burst` ≥ 1 with
    /// burst/rate below 2⁶³ ns.
    pub fn new(rate: f64, burst: i64) -> Result<Bucket, Invalid> {
        if rate.is_nan() || rate <= 0.0 || rate == f64::INFINITY {
            return Err(Invalid::new("rate", rate, "> 0 and finite"));
        }
        let iv = (1e9 / rate).round();
        if !(1.0..9_223_372_036_854_775_808.0).contains(&iv) {
            return Err(Invalid::new(
                "rate",
                rate,
                "1/rate between 1 ns and 2^63 ns",
            ));
        }
        let t = iv as i64;
        if burst < 1 || burst > i64::MAX / t {
            return Err(Invalid::new(
                "burst",
                burst,
                ">= 1 with burst/rate below 2^63 ns",
            ));
        }
        Ok(Bucket {
            interval: t,
            burst,
            limit: burst * t,
            ..Bucket::default()
        })
    }

    /// Takes one token at time `at` and reports whether there was one. It
    /// does not allocate.
    pub fn allow(&mut self, at: Time) -> bool {
        self.allow_n(at, 1)
    }

    /// Takes `n` tokens at time `at`, all or none, and reports whether there
    /// were `n`. An `n` larger than the burst is always refused; an `n` ≤ 0
    /// takes nothing, reports true and is not counted. It does not allocate.
    pub fn allow_n(&mut self, at: Time, n: i64) -> bool {
        self.debt = self.debt.saturating_sub(self.c.step(at).as_nanos()).max(0);
        if n <= 0 {
            return true;
        }
        if n > self.burst || self.debt > self.limit - n * self.interval {
            self.denied += 1;
            return false;
        }
        self.debt += n * self.interval;
        self.allowed += 1;
        true
    }

    /// The debt as of `at` without moving the clock.
    fn debt_at(&self, at: Time) -> i64 {
        self.debt.saturating_sub(self.c.ahead(at).as_nanos()).max(0)
    }

    /// The number of whole tokens in the bucket at time `at`, 0 to burst. It
    /// changes nothing.
    pub fn tokens(&self, at: Time) -> i64 {
        if self.interval == 0 {
            return 0;
        }
        (self.limit - self.debt_at(at)) / self.interval
    }

    /// The earliest time, not before `at` (nor before the latest time the
    /// bucket has seen), at which one token is available; the zero time for
    /// the default bucket, which never has one. It changes nothing.
    pub fn next(&self, at: Time) -> Time {
        self.next_n(at, 1).unwrap_or(Time::ZERO)
    }

    /// The earliest time, not before `at` (nor before the latest time the
    /// bucket has seen), at which `allow_n(_, n)` would succeed, if nothing
    /// else is taken first. `None` when `n` exceeds the burst and no time
    /// will do. It changes nothing.
    pub fn next_n(&self, at: Time, n: i64) -> Option<Time> {
        let now = self.c.now(at);
        if n <= 0 {
            return Some(now);
        }
        if n > self.burst {
            return None;
        }
        let wait = self
            .debt_at(at)
            .wrapping_add(n * self.interval)
            .wrapping_sub(self.limit)
            .max(0);
        Some(now.add(Duration::from_nanos(wait)))
    }

    /// The time between tokens: 1/rate rounded to the nearest nanosecond.
    pub fn interval(&self) -> Duration {
        Duration::from_nanos(self.interval)
    }

    /// The rate the bucket keeps, in tokens per second: 1e9 divided by the
    /// interval in nanoseconds, which can differ from the rate asked of
    /// [`new`](Bucket::new) by the rounding of the interval.
    pub fn rate(&self) -> f64 {
        1e9 / self.interval as f64
    }

    /// The bucket's capacity.
    pub fn burst(&self) -> i64 {
        self.burst
    }

    /// The number of `allow_n` calls that took tokens.
    pub fn allowed(&self) -> i64 {
        self.allowed
    }

    /// The number of `allow_n` calls that were refused.
    pub fn denied(&self) -> i64 {
        self.denied
    }

    /// The number of calls whose time was before the latest time the bucket
    /// had seen, and was taken as that time.
    pub fn late(&self) -> i64 {
        self.c.late
    }

    /// Refills the bucket, forgets every time it has seen and zeroes every
    /// count, keeping the rate and burst.
    pub fn reset(&mut self) {
        *self = Bucket {
            interval: self.interval,
            burst: self.burst,
            limit: self.limit,
            ..Bucket::default()
        };
    }
}
