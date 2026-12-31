// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use std::time::Duration;

/// A point in time, in nanoseconds from an epoch the caller chooses (boot
/// for `CLOCK_MONOTONIC`, the Unix epoch for wall time): readings of one
/// series must share it. Nothing in these crates reads a clock; the caller
/// passes each reading's time.
///
/// The range is far wider than any clock (`i128` nanoseconds), so adding any
/// [`Duration`] to any realistic time cannot overflow; arithmetic saturates
/// rather than wrapping at the extremes. [`Time::since`] saturates at the
/// `i64` range, about ±292 years, as a signed interval does.
///
/// `Time::default()` is the epoch itself, which these types use as "no
/// reading yet" where a time is reported before any reading.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Time(i128);

impl Time {
    /// The epoch.
    pub const ZERO: Time = Time(0);

    /// The time `ns` nanoseconds after the epoch (before it, if negative).
    pub const fn from_nanos(ns: i128) -> Time {
        Time(ns)
    }

    /// Nanoseconds after the epoch.
    pub const fn as_nanos(self) -> i128 {
        self.0
    }

    /// Whether this is the epoch, the time reported before any reading.
    pub const fn is_zero(self) -> bool {
        self.0 == 0
    }

    /// `self + d`.
    #[must_use]
    pub const fn add(self, d: Duration) -> Time {
        Time(self.0.saturating_add(d.as_nanos() as i128))
    }

    /// `self − d`.
    #[must_use]
    pub const fn sub(self, d: Duration) -> Time {
        Time(self.0.saturating_sub(d.as_nanos() as i128))
    }

    /// `self + ns` for a signed step in nanoseconds.
    #[must_use]
    pub const fn add_nanos(self, ns: i64) -> Time {
        Time(self.0.saturating_add(ns as i128))
    }

    /// Whether `self` is strictly after `o`.
    pub fn after(self, o: Time) -> bool {
        self.0 > o.0
    }

    /// The signed interval `self − earlier` in nanoseconds, saturated to the
    /// `i64` range.
    pub fn since(self, earlier: Time) -> i64 {
        let d = self.0.saturating_sub(earlier.0);
        d.clamp(i64::MIN as i128, i64::MAX as i128) as i64
    }

    /// `self − earlier` when it is positive, `None` when `self` is not after
    /// `earlier`. Saturates at `i64::MAX` nanoseconds, like [`Time::since`].
    pub fn elapsed_since(self, earlier: Time) -> Option<Duration> {
        let d = self.since(earlier);
        (d > 0).then(|| Duration::from_nanos(d as u64))
    }
}
