// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Tells you when a stream of measurements has changed regime.
//!
//! It is for series read from a running system over and over — a pressure
//! stall percentage every second, a latency per request, a queue depth per
//! scrape — where the question is "has this moved?" and the answer is needed
//! as each reading arrives. Every type does O(1) work and holds fixed memory
//! per update, allocates nothing, and is a plain `Copy` value, so one detector
//! per series is affordable for thousands of series, and series spread across
//! threads with no shared state.
//!
//! Which to use:
//!
//! - [`Welford`] and [`Ewma`] describe. Welford is the exact running mean and
//!   variance, numerically stable and mergeable across shards; Ewma is a
//!   smoothed level that forgets. Neither decides anything.
//! - [`EwmaChart`] catches small shifts that persist, and is a good general
//!   choice when the size of the shift you care about is unknown.
//! - [`Cusum`] catches a shift of a size you name, and for that size it is the
//!   fastest detector there is at a given false-alarm rate. It also estimates
//!   when the shift began ([`Cusum::since`]).
//! - [`PageHinkley`] is CUSUM for when you have no target.
//! - [`Decayed`] is not a detector. It turns a cumulative counter read at
//!   irregular times into a decayed rate — the "average over the last
//!   10/60/300 s" that operating systems publish.
//!
//! The detectors return a [`Signal`] for the sample just added. A signal is a
//! statistic crossing a threshold you chose; the detector carries on
//! accumulating until you call `reset`.
//!
//! ```
//! use runi_drift::{Cusum, Signal};
//!
//! let mut c = Cusum::with_defaults(20.0, 2.0).unwrap(); // k = 1, h = 10
//! let mut first = None;
//! for (i, x) in [21.0, 19.0, 26.0, 24.0, 25.0, 27.0, 26.0].into_iter().enumerate() {
//!     if c.add(x) != Signal::None && first.is_none() {
//!         first = Some(i + 1);
//!     }
//! }
//! assert_eq!(first, Some(5));
//! ```
//!
//! Every type skips NaN and ±Inf rather than folding them in, and counts
//! them in `skipped`.
//!
//! # What this crate does not do
//!
//! It does not choose thresholds (the defaults are the textbook values, with
//! the false-alarm rates the textbooks give, checked by tests). It does not
//! know about seasons: remove the cycle first. It is univariate. Signals are
//! not probabilities, and the run lengths assume independent samples. It
//! never acts; it returns numbers.

#![forbid(unsafe_code)]

mod chart;
mod cusum;
mod decayed;
mod ewma;
mod pagehinkley;
mod welford;

pub use chart::EwmaChart;
pub use cusum::Cusum;
pub use decayed::Decayed;
pub use ewma::Ewma;
pub use pagehinkley::PageHinkley;
pub use runi_rate::Time;
pub use welford::Welford;

use std::fmt;

/// A constructor parameter that is NaN, infinite, or outside the range its
/// doc names. The message text is not part of the API; match on the variant.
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
                write!(f, "drift: invalid parameter: {name} = {value}, want {want}")
            }
        }
    }
}

impl std::error::Error for Error {}

fn invalid(name: &'static str, v: f64, want: &'static str) -> Error {
    Error::Invalid {
        name,
        value: format!("{v:?}"),
        want,
    }
}

/// What a detector says about the sample it was just given: a statistic
/// crossing a threshold the caller chose, not a probability and not a
/// verdict.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Signal {
    /// No threshold crossed on this sample.
    #[default]
    None,
    /// The evidence for an increase in level crossed its threshold.
    Up,
    /// The evidence for a decrease in level crossed its threshold.
    Down,
}

impl fmt::Display for Signal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Signal::None => "none",
            Signal::Up => "up",
            Signal::Down => "down",
        })
    }
}

/// Turns the two one-sided statistics of a detector into one Signal. When
/// both are past their shared threshold the larger excess wins, Up on a tie.
pub(crate) fn two_sided(up: f64, down: f64, h: f64) -> Signal {
    if up > h && up >= down {
        Signal::Up
    } else if down > h {
        Signal::Down
    } else {
        Signal::None
    }
}

/// Go's builtin min for floats: NaN if either is NaN, −0 below +0.
pub(crate) fn go_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a == b {
        if a.is_sign_negative() { a } else { b }
    } else if a < b {
        a
    } else {
        b
    }
}

/// Go's builtin max for floats: NaN if either is NaN, +0 above −0.
pub(crate) fn go_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a == b {
        if a.is_sign_positive() { a } else { b }
    } else if a > b {
        a
    } else {
        b
    }
}

#[cfg(test)]
mod tests;
