// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Per-interval rates from cumulative counters, and bounded-memory summaries
//! of those rates.
//!
//! Many system statistics are published as running totals rather than rates:
//! bytes and packets sent, CPU time in nanoseconds, time stalled in
//! microseconds, context switches. A poller reads each total on every tick and
//! wants the rate over the tick, together with a short memory of what the rate
//! has been: the highest and lowest of the last minute, the peak since the last
//! report, whether the poller itself is keeping time. Nothing here sleeps or
//! reads the clock: the caller passes each reading with the [`Time`] it was
//! taken, so every type is as testable as the caller's clock is. Every update
//! does O(1) work (amortised, for [`Window`]) in fixed memory and allocates
//! nothing.
//!
//! Which to use:
//!
//! - [`Counter`] turns successive totals into a [`Reading`]: the increase, the
//!   interval it covers, and the increase per second. It knows the counter's
//!   width, so a 32-bit counter that wraps past its maximum still yields the
//!   right increase, and it tells a wrap from a reset by how large the
//!   increase would have to be.
//! - [`Window`] is the minimum and maximum of the last n values, exact, in
//!   amortised O(1) per value.
//! - [`Peak`] is the maximum since the last [`Peak::reset`], and when it
//!   happened.
//! - [`Intervals`] watches the gaps between readings rather than the readings.
//!
//! Rates here are raw: the rate over one interval, no smoothing. For a rate
//! that forgets gradually use `Decayed` from the drift crate, which takes the
//! same totals directly; use [`Counter`] when you need each interval's own
//! rate, or when the counter is narrower than 64 bits and wraps.
//!
//! ```
//! use std::time::Duration;
//! use runi_rate::{Counter, Time, Window};
//!
//! let mut c = Counter::new(32).unwrap();
//! let mut w = Window::new(60).unwrap();
//! let t0 = Time::from_nanos(0);
//! c.update(4_294_967_000, t0);
//! if let Some(r) = c.update(704, t0.add(Duration::from_secs(1))) {
//!     w.add(r.per_second);
//! }
//! assert_eq!(w.max(), 1000.0);
//! ```
//!
//! Every type that takes `f64` values skips NaN and ±Inf rather than folding
//! them in, and counts them in `skipped`. Readings whose time is not after the
//! previous reading are skipped and counted too. [`Counter`], [`Peak`] and
//! [`Intervals`] are plain `Copy` values; [`Window`] owns its buffer. None
//! needs a lock: give each thread (each series) its own, which is how a
//! poller over many series uses every core.
//!
//! # What this crate does not do
//!
//! It cannot see more than two readings say: a counter that wraps twice
//! between readings, or by more than half its range, or is reset and climbs
//! past its old value, gives a wrong increase or none. It does not smooth,
//! forecast or alert. [`Window`] counts readings, not time. It does not
//! interpolate, and it does not read counters.

#![forbid(unsafe_code)]

mod counter;
mod intervals;
mod peak;
mod time;
mod window;

pub use counter::{Counter, Reading};
pub use intervals::Intervals;
pub use peak::Peak;
pub use time::Time;
pub use window::{MAX_WINDOW, Window};

use std::fmt;

/// A constructor parameter outside the range its doc names. The message text
/// is not part of the API; match on the variant.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// `name` had `value`, and `want` says what was expected.
    Invalid {
        /// The parameter's name.
        name: &'static str,
        /// The value given, formatted.
        value: String,
        /// The accepted range.
        want: &'static str,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Invalid { name, value, want } => {
                write!(f, "rate: invalid parameter: {name} = {value}, want {want}")
            }
        }
    }
}

impl std::error::Error for Error {}

fn invalid(name: &'static str, v: impl fmt::Debug, want: &'static str) -> Error {
    Error::Invalid {
        name,
        value: format!("{v:?}"),
        want,
    }
}

#[cfg(test)]
mod tests;
