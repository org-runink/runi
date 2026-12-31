// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use std::time::Duration;

use crate::{Clock, Direction, Error, Time, invalid};

/// The largest window [`NofM`] keeps: one bit per reading in a `u64`.
pub const MAX_SIZE: usize = 64;

/// On while at least `need` of the last `size` readings are past a level.
///
/// It sits between a plain threshold and a [`crate::Debounce`]: a condition
/// that holds most of the time but not always escalates here and would keep
/// restarting a Debounce. The last `size` outcomes are kept as bits of one
/// word, newest in the lowest bit, so an update is a shift, a mask and a
/// population count. Before `size` readings have been accepted the window
/// holds those there are, and `need` of them suffice.
///
/// Method: the M-of-N "binary integration" detector of radar (Skolnik); the
/// run rules of the Western Electric Statistical Quality Control Handbook.
///
/// NaN, ±Inf and not-later readings are skipped, counted, and take no slot.
/// Build one with [`NofM::new`]. `Copy`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NofM {
    sign: f64,
    level: f64, // multiplied by sign
    need: usize,
    size: usize,
    full: u64,   // the low size bits set
    window: u64, // outcome of the k-th newest reading in bit k
    len: usize,
    on: bool,
    pub(crate) c: Clock,
}

impl NofM {
    /// A window over the last `size` readings, 1 ≤ size ≤ [`MAX_SIZE`], on
    /// while at least `need` of them, 1 ≤ need ≤ size, are past `level`
    /// (finite) in direction `dir`.
    pub fn new(dir: Direction, level: f64, need: usize, size: usize) -> Result<NofM, Error> {
        if !level.is_finite() {
            return Err(invalid("level", level, "finite"));
        }
        if !(1..=MAX_SIZE).contains(&size) {
            return Err(invalid("size", size, "1..64"));
        }
        if !(1..=size).contains(&need) {
            return Err(invalid("need", need, "1..size"));
        }
        let s = dir.sign();
        Ok(NofM {
            sign: s,
            level: s * level,
            need,
            size,
            full: u64::MAX >> (MAX_SIZE - size),
            window: 0,
            len: 0,
            on: false,
            c: Clock::default(),
        })
    }

    /// Adds reading `x` taken at `at` and returns the state after it. It does
    /// not allocate.
    pub fn update(&mut self, x: f64, at: Time) -> bool {
        if !x.is_finite() {
            self.c.skipped += 1;
            return self.on;
        }
        if !self.c.accept(at) {
            return self.on;
        }
        let hit = u64::from(self.sign * x >= self.level);
        self.window = (self.window << 1 | hit) & self.full;
        if self.len < self.size {
            self.len += 1;
        }
        let on = self.window.count_ones() as usize >= self.need;
        if on != self.on {
            self.on = on;
            self.c.change(at);
        }
        self.on
    }

    /// The current state.
    pub fn active(&self) -> bool {
        self.on
    }

    /// How many of the readings in the window are past the level.
    pub fn count(&self) -> usize {
        self.window.count_ones() as usize
    }

    /// The number of readings in the window, up to [`NofM::size`].
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether the window holds no reading.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The number of readings past the level that turns the state on.
    pub fn need(&self) -> usize {
        self.need
    }

    /// The window's capacity in readings.
    pub fn size(&self) -> usize {
        self.size
    }

    /// The time of the reading that entered the current state.
    pub fn since(&self) -> Time {
        self.c.since
    }

    /// How long the current state has lasted as of `at`.
    pub fn in_state(&self, at: Time) -> Duration {
        self.c.in_state(at)
    }

    /// The number of changes of state.
    pub fn transitions(&self) -> i64 {
        self.c.changes
    }

    /// The number of readings refused.
    pub fn skipped(&self) -> i64 {
        self.c.skipped
    }

    /// Empties the window and zeroes every count, keeping the level, need
    /// and size.
    pub fn reset(&mut self) {
        (self.window, self.len, self.on, self.c) = (0, 0, false, Clock::default());
    }
}
