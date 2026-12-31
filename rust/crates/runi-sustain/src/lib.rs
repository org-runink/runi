// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Keeps a decision made on a noisy series from flapping around its
//! threshold.
//!
//! A check of the form "x > limit" run on every reading of a live series
//! changes its answer every time noise carries x across the limit. The
//! remedies are old and well understood: two levels instead of one, a
//! condition that must persist before it counts, a majority over the last
//! few readings, a bound on how fast an output may move. This crate provides
//! each as a small value type that takes one reading at a time, with the
//! [`Time`] the reading was taken.
//!
//! - [`Hysteresis`] is an on/off state with a set level and a separate clear
//!   level (a Schmitt trigger), [`Direction::High`] or [`Direction::Low`],
//!   with an optional minimum dwell after each change.
//! - [`Debounce`] follows a boolean condition only after it has held for a
//!   time and/or a number of consecutive readings, with separate delays for
//!   on and off.
//! - [`NofM`] is on while at least `need` of the last `size` readings
//!   (size ≤ 64) are past a level.
//! - [`Band`] classifies a reading into ordered levels with a deadband on
//!   every edge.
//! - [`Slew`] bounds how fast an output follows its input, in units per
//!   second of the readings' own time.
//!
//! ```
//! use std::time::Duration;
//! use runi_sustain::{Debounce, Delay, Direction, Hysteresis, Time};
//!
//! let mut h = Hysteresis::new(Direction::High, 90.0, 80.0, Duration::from_secs(60)).unwrap();
//! let mut d = Debounce::new(Delay { duration: Duration::from_secs(30), readings: 0 }, Delay::default());
//! let mut hot = false;
//! for (s, x) in [(0, 95.0), (10, 85.0), (20, 91.0), (30, 92.0)] {
//!     let at = Time::from_nanos(s * 1_000_000_000);
//!     hot = d.update(h.update(x, at), at);
//! }
//! assert!(hot);
//! ```
//!
//! Time comes only from the `at` argument; nothing here reads the clock.
//! Two rules hold for every type, and tests hold each type to them:
//!
//! - A reading whose time is not after the last accepted reading is skipped.
//! - A NaN or ±Inf reading is skipped.
//!
//! A skipped reading is counted in `skipped` and leaves no other trace.
//! Every update does O(1) work in fixed memory ([`Band`]'s is O(levels
//! crossed)) and allocates nothing. Every type is a plain value with no
//! shared state: one per series, on any thread.
//!
//! # What this crate does not do
//!
//! It does not choose levels, deadbands or delays, does not detect change
//! (see the drift crate), sees only readings (a gap between readings is not
//! seen), does not reorder or interpolate, and never acts.

#![forbid(unsafe_code)]

mod band;
mod debounce;
mod hysteresis;
mod nofm;
mod slew;

pub use band::{Band, Edge};
pub use debounce::{Debounce, Delay};
pub use hysteresis::{Direction, Hysteresis};
pub use nofm::{MAX_SIZE, NofM};
pub use runi_rate::Time;
pub use slew::Slew;

use std::fmt;
use std::time::Duration;

/// A constructor parameter that is NaN, infinite where a finite value is
/// needed, or outside the range its doc names. The message text is not part
/// of the API; match on the variant.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// `name` had `value`, and `want` says what was expected.
    Invalid {
        /// The parameter's name.
        name: String,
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
                write!(
                    f,
                    "sustain: invalid parameter: {name} = {value}, want {want}"
                )
            }
        }
    }
}

impl std::error::Error for Error {}

fn invalid(name: impl Into<String>, v: impl fmt::Debug, want: &'static str) -> Error {
    Error::Invalid {
        name: name.into(),
        value: format!("{v:?}"),
        want,
    }
}

/// The time bookkeeping every type shares: the time of the last accepted
/// reading, the time the current state was entered, and the counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Clock {
    pub(crate) last: Time,
    pub(crate) since: Time,
    pub(crate) started: bool,
    pub(crate) changes: i64,
    pub(crate) skipped: i64,
}

impl Clock {
    /// Records `at` as the time of a new reading and reports whether it was
    /// taken. The first reading also starts the current state.
    pub(crate) fn accept(&mut self, at: Time) -> bool {
        if self.started && !at.after(self.last) {
            self.skipped += 1;
            return false;
        }
        if !self.started {
            (self.started, self.since) = (true, at);
        }
        self.last = at;
        true
    }

    /// Records a change of state at `at`.
    pub(crate) fn change(&mut self, at: Time) {
        self.since = at;
        self.changes += 1;
    }

    /// Whether the state may change at `at`: always before the first change,
    /// and afterwards once `dwell` has passed since the last one.
    pub(crate) fn settled(&self, at: Time, dwell: Duration) -> bool {
        self.changes == 0 || at.since(self.since) as i128 >= dwell.as_nanos() as i128
    }

    /// How long the current state has lasted as of `at`: zero before the
    /// first reading and for an `at` before the state began.
    pub(crate) fn in_state(&self, at: Time) -> Duration {
        if !self.started {
            return Duration::ZERO;
        }
        Duration::from_nanos(at.since(self.since).max(0) as u64)
    }
}

#[cfg(test)]
mod tests;
