// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The two time types every cap is told: a signed [`Duration`] in whole
//! nanoseconds and an instant [`Time`], with the arithmetic Go's `time`
//! package gives them.
//!
//! They exist because the caps take the time of every call as an argument
//! and never read a clock, so a test must be able to build any instant at
//! all — year 1 to year 9999 — and any span, negative ones included.
//! `std::time::Instant` can be built only from the running clock and
//! `std::time::Duration` cannot be negative. [`Clock`] and [`MonotonicClock`]
//! connect the two worlds for callers that do want the real clock.

use std::fmt;
use std::ops::{Add, AddAssign, Div, Mul, Neg, Rem, Sub, SubAssign};

/// A signed span of time in whole nanoseconds, the range of an `i64`
/// (about ±292 years).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Duration(i64);

impl Duration {
    /// No time at all.
    pub const ZERO: Duration = Duration(0);
    /// One nanosecond.
    pub const NANOSECOND: Duration = Duration(1);
    /// One microsecond.
    pub const MICROSECOND: Duration = Duration(1_000);
    /// One millisecond.
    pub const MILLISECOND: Duration = Duration(1_000_000);
    /// One second.
    pub const SECOND: Duration = Duration(1_000_000_000);
    /// One minute.
    pub const MINUTE: Duration = Duration(60_000_000_000);
    /// One hour.
    pub const HOUR: Duration = Duration(3_600_000_000_000);
    /// The longest span: `i64::MAX` nanoseconds.
    pub const MAX: Duration = Duration(i64::MAX);
    /// The most negative span: `i64::MIN` nanoseconds.
    pub const MIN: Duration = Duration(i64::MIN);

    /// A span of `n` nanoseconds.
    pub const fn from_nanos(n: i64) -> Duration {
        Duration(n)
    }

    /// The span in nanoseconds.
    pub const fn as_nanos(self) -> i64 {
        self.0
    }

    /// `s` seconds, truncated toward zero to whole nanoseconds and saturated
    /// at the ends of the range (NaN is zero).
    pub fn from_secs_f64(s: f64) -> Duration {
        Duration((s * 1e9) as i64)
    }

    /// The span rounded to the nearest multiple of `m`, halfway values away
    /// from zero, saturating at the ends of the range; `m <= 0` returns the
    /// span unchanged. This is Go's `time.Duration.Round`.
    pub fn round(self, m: Duration) -> Duration {
        if m.0 <= 0 {
            return self;
        }
        let (d, m) = (self.0, m.0);
        let less_than_half = |x: i64| (x as u64).wrapping_add(x as u64) < m as u64;
        let mut r = d % m;
        if d < 0 {
            r = -r;
            if less_than_half(r) {
                return Duration(d + r);
            }
            // Exact in i128; past the end of the range it saturates.
            let d1 = i128::from(d) - i128::from(m) + i128::from(r);
            return i64::try_from(d1).map_or(Duration::MIN, Duration);
        }
        if less_than_half(r) {
            return Duration(d - r);
        }
        let d1 = i128::from(d) + i128::from(m) - i128::from(r);
        i64::try_from(d1).map_or(Duration::MAX, Duration)
    }

    /// A non-negative span as a `std::time::Duration`; `None` when negative.
    pub fn to_std(self) -> Option<std::time::Duration> {
        u64::try_from(self.0)
            .ok()
            .map(std::time::Duration::from_nanos)
    }
}

impl TryFrom<std::time::Duration> for Duration {
    type Error = std::num::TryFromIntError;
    /// The span, or an error when it is longer than `i64::MAX` nanoseconds.
    fn try_from(d: std::time::Duration) -> Result<Self, Self::Error> {
        i64::try_from(d.as_nanos()).map(Duration)
    }
}

impl Add for Duration {
    type Output = Duration;
    fn add(self, o: Duration) -> Duration {
        Duration(self.0 + o.0)
    }
}

impl Sub for Duration {
    type Output = Duration;
    fn sub(self, o: Duration) -> Duration {
        Duration(self.0 - o.0)
    }
}

impl Neg for Duration {
    type Output = Duration;
    fn neg(self) -> Duration {
        Duration(-self.0)
    }
}

impl Mul<i64> for Duration {
    type Output = Duration;
    fn mul(self, k: i64) -> Duration {
        Duration(self.0 * k)
    }
}

impl Mul<Duration> for i64 {
    type Output = Duration;
    fn mul(self, d: Duration) -> Duration {
        Duration(self * d.0)
    }
}

impl Div<i64> for Duration {
    type Output = Duration;
    fn div(self, k: i64) -> Duration {
        Duration(self.0 / k)
    }
}

impl Rem for Duration {
    type Output = Duration;
    fn rem(self, o: Duration) -> Duration {
        Duration(self.0 % o.0)
    }
}

/// Go's `time.Duration.String`: "1h2m3.5s", "1.5ms", "0s".
impl fmt::Display for Duration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Digits are written right to left into a fixed buffer, as Go does.
        let mut buf = [0u8; 32];
        let mut w = buf.len();
        let neg = self.0 < 0;
        let mut u = self.0.unsigned_abs();
        fn frac(buf: &mut [u8; 32], w: &mut usize, mut v: u64, prec: usize) -> u64 {
            let mut print = false;
            for _ in 0..prec {
                let digit = (v % 10) as u8;
                print = print || digit != 0;
                if print {
                    *w -= 1;
                    buf[*w] = b'0' + digit;
                }
                v /= 10;
            }
            if print {
                *w -= 1;
                buf[*w] = b'.';
            }
            v
        }
        fn int(buf: &mut [u8; 32], w: &mut usize, mut v: u64) {
            if v == 0 {
                *w -= 1;
                buf[*w] = b'0';
                return;
            }
            while v > 0 {
                *w -= 1;
                buf[*w] = b'0' + (v % 10) as u8;
                v /= 10;
            }
        }
        if u == 0 {
            return f.write_str("0s");
        }
        if u < 1_000_000_000 {
            w -= 1;
            buf[w] = b's';
            w -= 1;
            let prec;
            if u < 1_000 {
                prec = 0;
                buf[w] = b'n';
            } else if u < 1_000_000 {
                prec = 3;
                // U+00B5 MICRO SIGN, two bytes.
                w -= 1;
                buf[w] = 0xC2;
                buf[w + 1] = 0xB5;
            } else {
                prec = 6;
                buf[w] = b'm';
            }
            u = frac(&mut buf, &mut w, u, prec);
            int(&mut buf, &mut w, u);
        } else {
            w -= 1;
            buf[w] = b's';
            u = frac(&mut buf, &mut w, u, 9);
            int(&mut buf, &mut w, u % 60);
            u /= 60;
            if u > 0 {
                w -= 1;
                buf[w] = b'm';
                int(&mut buf, &mut w, u % 60);
                u /= 60;
                if u > 0 {
                    w -= 1;
                    buf[w] = b'h';
                    int(&mut buf, &mut w, u);
                }
            }
        }
        if neg {
            w -= 1;
            buf[w] = b'-';
        }
        // Every byte written is ASCII or the complete micro sign.
        f.write_str(std::str::from_utf8(&buf[w..]).map_err(|_| fmt::Error)?)
    }
}

/// Seconds from 0001-01-01T00:00:00Z, the zero [`Time`], to the Unix epoch.
const UNIX_TO_ZERO_SECS: i128 = 62_135_596_800;
const NANOS_PER_SEC: i128 = 1_000_000_000;

/// An instant, kept as whole nanoseconds since 0001-01-01T00:00:00 UTC, which
/// is also the zero value, as Go's `time.Time`.
///
/// It carries no zone and no monotonic reading of its own: it is whatever the
/// caller says the time of a call was. [`MonotonicClock`] produces instants
/// from `std::time::Instant` for callers that want the real clock without
/// wall-clock steps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Time(i128);

impl Time {
    /// The zero time, 0001-01-01T00:00:00 UTC.
    pub const ZERO: Time = Time(0);

    /// Whether this is the zero time.
    pub const fn is_zero(self) -> bool {
        self.0 == 0
    }

    /// The instant `n` nanoseconds after the Unix epoch.
    pub const fn from_unix_nanos(n: i128) -> Time {
        Time(n + UNIX_TO_ZERO_SECS * NANOS_PER_SEC)
    }

    /// Nanoseconds since the Unix epoch.
    pub const fn unix_nanos(self) -> i128 {
        self.0 - UNIX_TO_ZERO_SECS * NANOS_PER_SEC
    }

    /// The instant of a UTC calendar date and clock time, in the proleptic
    /// Gregorian calendar. Out-of-range fields are normalised as Go's
    /// `time.Date` does (month 13 is January of the next year, and so on).
    pub fn utc(year: i64, month: i64, day: i64, hour: i64, min: i64, sec: i64, nsec: i64) -> Time {
        // Normalise the month into [1, 12], carrying into the year.
        let m0 = month - 1;
        let year = year + m0.div_euclid(12);
        let month = m0.rem_euclid(12) + 1;
        let days = days_from_civil(year, month) + (day - 1);
        let secs = i128::from(days) * 86_400
            + i128::from(hour) * 3_600
            + i128::from(min) * 60
            + i128::from(sec);
        Time::from_unix_nanos(secs * NANOS_PER_SEC + i128::from(nsec))
    }

    /// The instant `d` after this one (before it, for a negative `d`).
    #[allow(clippy::should_implement_trait)] // Go's name; the operator is implemented too
    pub fn add(self, d: Duration) -> Time {
        Time(self.0 + i128::from(d.0))
    }

    /// The span from `u` to this instant, saturated to the range of
    /// [`Duration`], as Go's `time.Time.Sub`.
    #[allow(clippy::should_implement_trait)] // Go's name; the operator is implemented too
    pub fn sub(self, u: Time) -> Duration {
        let d = self.0 - u.0;
        Duration(d.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64)
    }

    /// Whether this instant is before `u`.
    pub fn before(self, u: Time) -> bool {
        self.0 < u.0
    }

    /// Whether this instant is after `u`.
    pub fn after(self, u: Time) -> bool {
        self.0 > u.0
    }
}

/// Days from 1970-01-01 to the first of the given month (H. Hinnant's
/// `days_from_civil`).
fn days_from_civil(y: i64, m: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// A source of the time of a call. The caps never read one themselves; a
/// caller that wants the real clock reads it and passes the result, and a
/// test passes whatever times it likes.
pub trait Clock {
    /// The current time.
    fn now(&self) -> Time;
}

/// The real clock, read from `std::time::Instant` so that a wall-clock step
/// does not distort an interval, anchored once to the system's wall clock so
/// that its instants are dated.
#[derive(Clone, Copy, Debug)]
pub struct MonotonicClock {
    origin: std::time::Instant,
    at: Time,
}

impl MonotonicClock {
    /// A clock anchored at the present.
    pub fn new() -> MonotonicClock {
        let at = match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
            Ok(d) => Time::from_unix_nanos(d.as_nanos() as i128),
            Err(e) => Time::from_unix_nanos(-(e.duration().as_nanos() as i128)),
        };
        MonotonicClock {
            origin: std::time::Instant::now(),
            at,
        }
    }

    /// The instant `i` on this clock.
    pub fn at(&self, i: std::time::Instant) -> Time {
        let d = if i >= self.origin {
            (i - self.origin).as_nanos() as i128
        } else {
            -((self.origin - i).as_nanos() as i128)
        };
        Time(self.at.0 + d)
    }
}

impl Default for MonotonicClock {
    fn default() -> Self {
        MonotonicClock::new()
    }
}

impl Clock for MonotonicClock {
    fn now(&self) -> Time {
        self.at(std::time::Instant::now())
    }
}

impl AddAssign<Duration> for Time {
    fn add_assign(&mut self, d: Duration) {
        *self = Time::add(*self, d);
    }
}

impl SubAssign<Duration> for Time {
    fn sub_assign(&mut self, d: Duration) {
        *self = Time::add(*self, -d);
    }
}

impl Add<Duration> for Time {
    type Output = Time;
    fn add(self, d: Duration) -> Time {
        Time::add(self, d)
    }
}

impl Sub for Time {
    type Output = Duration;
    /// As [`Time::sub`]: saturating.
    fn sub(self, u: Time) -> Duration {
        Time::sub(self, u)
    }
}
