// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use crate::{Duration, Invalid, Steps, Time};

/// At most a fixed number of actions in each window of fixed length: "no
/// more than 5 restarts per hour, on the hour".
///
/// Windows are laid end to end from an origin the caller chooses: window k
/// is [origin + k·length, origin + (k+1)·length), for every integer k, so
/// windows before the origin exist too. A time on a boundary belongs to the
/// window it starts. The count starts again from zero at each boundary; a
/// window's unused actions do not carry over.
///
/// The guarantee is per window, not per stretch of time of the window's
/// length: a stretch of one window's length that straddles a boundary can
/// see up to twice the limit. Where that matters, use a
/// [`Bucket`](crate::Bucket), whose bound holds over every stretch, or both.
///
/// Method: the jumping window of E. P. Rathgeb, "Modeling and performance
/// comparison of policing mechanisms for ATM networks", IEEE Journal on
/// Selected Areas in Communications 9(3), 1991.
///
/// A time before the latest one the quota has seen is taken as the latest
/// (and counted in [`late`](Quota::late)), so a clock stepped back cannot
/// reopen an earlier window. Window boundaries are computed from
/// [`Time::sub`] of the origin, which saturates about 292 years away from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quota {
    limit: i64,
    window: Duration,
    origin: Time,
    k: i64, // index of the window `used` counts
    used: i64,
    pub(crate) c: Steps,
    allowed: i64,
    denied: i64,
}

impl Quota {
    /// A quota of `limit` ≥ 1 actions per window of length `window` > 0, with
    /// windows aligned to `origin`.
    pub fn new(limit: i64, window: Duration, origin: Time) -> Result<Quota, Invalid> {
        if limit < 1 {
            return Err(Invalid::new("limit", limit, ">= 1"));
        }
        if window <= Duration::ZERO {
            return Err(Invalid::new("window", window, "> 0"));
        }
        Ok(Quota::fresh(limit, window, origin))
    }

    fn fresh(limit: i64, window: Duration, origin: Time) -> Quota {
        Quota {
            limit,
            window,
            origin,
            k: 0,
            used: 0,
            c: Steps::default(),
            allowed: 0,
            denied: 0,
        }
    }

    /// The number of the window that holds `now`: ⌊(now − origin)/window⌋.
    pub(crate) fn index(&self, now: Time) -> i64 {
        now.sub(self.origin)
            .as_nanos()
            .div_euclid(self.window.as_nanos())
    }

    /// Takes one action from the window that holds `at` and reports whether
    /// it was within the limit. It does not allocate.
    pub fn allow(&mut self, at: Time) -> bool {
        self.allow_n(at, 1)
    }

    /// Takes `n` actions from the window that holds `at`, all or none, and
    /// reports whether they were within the limit. An `n` ≤ 0 takes nothing,
    /// reports true and is not counted. It does not allocate.
    pub fn allow_n(&mut self, at: Time, n: i64) -> bool {
        self.c.step(at);
        let k = self.index(self.c.last);
        if k != self.k {
            self.k = k;
            self.used = 0;
        }
        if n <= 0 {
            return true;
        }
        if n > self.limit - self.used {
            self.denied += 1;
            return false;
        }
        self.used += n;
        self.allowed += 1;
        true
    }

    /// The number of actions left in the window that holds `at`. It changes
    /// nothing.
    pub fn remaining(&self, at: Time) -> i64 {
        if self.index(self.c.now(at)) != self.k {
            return self.limit;
        }
        self.limit - self.used
    }

    /// The end of the window that holds `at`: the time the count starts
    /// again. It changes nothing.
    pub fn window_end(&self, at: Time) -> Time {
        let now = self.c.now(at);
        let r = now
            .sub(self.origin)
            .as_nanos()
            .rem_euclid(self.window.as_nanos());
        now.add(Duration::from_nanos(self.window.as_nanos() - r))
    }

    /// The number of actions allowed per window.
    pub fn limit(&self) -> i64 {
        self.limit
    }

    /// The length of a window.
    pub fn window(&self) -> Duration {
        self.window
    }

    /// The number of `allow_n` calls that took actions.
    pub fn allowed(&self) -> i64 {
        self.allowed
    }

    /// The number of `allow_n` calls that were refused.
    pub fn denied(&self) -> i64 {
        self.denied
    }

    /// The number of calls whose time was before the latest time the quota
    /// had seen, and was taken as that time.
    pub fn late(&self) -> i64 {
        self.c.late
    }

    /// Empties every window, forgets every time it has seen and zeroes every
    /// count, keeping the limit, window and origin.
    pub fn reset(&mut self) {
        *self = Quota::fresh(self.limit, self.window, self.origin);
    }
}
