// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Caps on how often something may act: per interval, per target, and after
//! failures.
//!
//! Anything that acts on its own — restarts a process, scales a pool, drains
//! a node, retries a request — can act too often when what it watches
//! misbehaves, and its actions can then do more harm than the fault. The
//! remedies are old and well understood: a rate with a burst allowance, a
//! fixed allowance per window, a minimum interval per target, a growing
//! random delay between retries, and a switch that stops trying something
//! that keeps failing. This crate provides each as a small type that is told
//! the time of every call.
//!
//! Which to use:
//!
//! - [`Bucket`] is a token bucket: on average `rate` actions per second, at
//!   most `burst` at once. Over any stretch of time t it allows at most
//!   burst + ⌊rate·t⌋. Kept in integer nanoseconds as the generic cell rate
//!   algorithm's theoretical arrival time, so it does not drift.
//! - [`Quota`] is at most N actions in each window of length W, windows laid
//!   from an origin the caller chooses: "5 per hour, on the hour". It says
//!   how many remain and when the window ends.
//! - [`Cooldown`] lets each key act at most once per period, for any hashable
//!   key; keys are forgotten once their period ends, in O(1) amortised time,
//!   and an optional cap bounds how many are tracked.
//! - [`Backoff`] draws the delays between retries: exponential, capped, and
//!   randomised by full or decorrelated jitter from a source the caller
//!   seeds.
//! - [`Breaker`] is a circuit breaker: closed, open and half-open, opening
//!   after consecutive failures and probing before it closes again.
//!
//! They compose: each answers "may I act now?", and an action that must pass
//! several caps asks each of them. The order matters when an action is
//! refused: a cap asked first spends its allowance even when a later one
//! refuses. Ask the scarcest last, or use the query methods (`tokens`,
//! `remaining`, `next`) first.
//!
//! ```
//! use runi_throttle::{Bucket, Cooldown, Duration, Time};
//! let mut limit = Bucket::new(0.1, 3)?; // one restart per 10 s, 3 at once
//! let mut each = Cooldown::<&str>::new(5 * Duration::MINUTE, 10_000)?;
//! let at = Time::utc(2026, 1, 1, 0, 0, 0, 0);
//! if each.allow("db", at) && limit.allow(at) {
//!     // restart db
//! }
//! # Ok::<(), runi_throttle::Invalid>(())
//! ```
//!
//! Time comes only from the `at` argument of each call; nothing here reads
//! the clock or sleeps, so every type is as testable as the caller's clock
//! is. [`MonotonicClock`] turns `std::time::Instant` readings into [`Time`]s
//! for callers that want the real clock. [`Backoff`] takes no time at all:
//! it returns a delay, and waiting is the caller's.
//!
//! One rule holds for every timed type, and tests hold each type to it: a
//! time before the latest one the type has seen is taken as the latest, and
//! counted in `late`. Time never runs backwards, so a clock stepped back, or
//! calls delivered out of order, cannot refill a bucket, reopen a window,
//! end a cooldown or end an open period early; at worst they make the type
//! wait until the clock passes where it was. A call at the latest time is
//! not late. Query methods apply the same rule and change nothing.
//!
//! `allow` and `allow_n` on [`Bucket`] and [`Quota`], [`Breaker`]'s `allow`
//! and `record` and [`Backoff`]'s `next` do O(1) work and allocate nothing;
//! so does [`Cooldown`]'s `allow`, in O(1) amortised, on a key it already
//! tracks or once its table has reached its working size. A test holds each
//! to zero. [`Bucket`], [`Quota`] and [`Breaker`] are plain `Copy` values.
//! None needs a lock: `&mut self` is the guard, and every type is `Send` and
//! `Sync` when its key or source is. Constructor errors are [`Invalid`].
//!
//! # What this crate does not do
//!
//! It does not choose rates, windows, periods or thresholds, and has no
//! defaults. They follow from how much harm one action can do and how fast
//! the thing acted on recovers, which only the caller knows.
//!
//! It does not wait. `next`, `next_n` and [`Backoff::next`] say when or how
//! long; sleeping, timers and async runtimes are the caller's.
//!
//! It does not coordinate. Every cap is local to the value that holds it;
//! several processes each with a [`Bucket`] of rate r together allow up to r
//! times as many.
//!
//! It does not adapt. Rates and thresholds are fixed at construction (the
//! additive-increase, multiplicative-decrease rule of V. Jacobson,
//! "Congestion Avoidance and Control", ACM SIGCOMM 1988, is not here).
//!
//! It does not judge results. What counts as a failure for a [`Breaker`],
//! and whether an error is worth a retry, is the caller's decision.
//!
//! It does not keep a log of actions, and it does not persist: a process
//! that restarts starts every cap afresh, with full buckets and closed
//! breakers. Nothing here writes to disk or opens a socket.

#![forbid(unsafe_code)]

mod backoff;
mod breaker;
mod bucket;
mod cooldown;
mod quota;
mod shared;
mod time;

pub use backoff::{Backoff, Jitter, Pcg, Source};
pub use breaker::{Breaker, State};
pub use bucket::Bucket;
pub use cooldown::Cooldown;
pub use quota::Quota;
pub use shared::{SharedBreaker, SharedBucket, SharedCooldown, SharedQuota};
pub use time::{Clock, Duration, MonotonicClock, Time};

use std::fmt;

/// A constructor parameter that is NaN, infinite where a finite value is
/// needed, or outside the range its documentation names. Every constructor
/// error is one; the message text is not part of the API.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invalid {
    name: &'static str,
    value: String,
    want: &'static str,
}

impl Invalid {
    fn new(name: &'static str, value: impl fmt::Display, want: &'static str) -> Invalid {
        Invalid {
            name,
            value: value.to_string(),
            want,
        }
    }

    /// The parameter that was refused.
    pub fn parameter(&self) -> &'static str {
        self.name
    }
}

impl fmt::Display for Invalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "throttle: invalid parameter: {} = {}, want {}",
            self.name, self.value, self.want
        )
    }
}

impl std::error::Error for Invalid {}

/// The time bookkeeping every timed type shares: the latest time it has been
/// given and how many calls came with an earlier one. A time before the
/// latest is taken as the latest, so the clock never runs backwards.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Steps {
    last: Time,
    started: bool,
    late: i64,
}

impl Steps {
    /// Moves the clock to `at` and returns how far it moved: zero for the
    /// first call, and zero for an `at` before the latest, which is counted
    /// in `late` and leaves the clock where it was. Afterwards `last` is the
    /// call's effective time.
    fn step(&mut self, at: Time) -> Duration {
        if !self.started {
            self.started = true;
            self.last = at;
            return Duration::ZERO;
        }
        if at.before(self.last) {
            self.late += 1;
            return Duration::ZERO;
        }
        let d = at.sub(self.last);
        self.last = at;
        d
    }

    /// The effective time of a call at `at`, max(at, last), without moving
    /// the clock: what a query uses.
    fn now(&self, at: Time) -> Time {
        if self.started && at.before(self.last) {
            self.last
        } else {
            at
        }
    }

    /// How far `at` is past the latest time, zero when it is not past it or
    /// before the first call; it does not move the clock.
    fn ahead(&self, at: Time) -> Duration {
        if !self.started {
            return Duration::ZERO;
        }
        at.sub(self.last).max(Duration::ZERO)
    }
}

#[cfg(test)]
mod tests;
