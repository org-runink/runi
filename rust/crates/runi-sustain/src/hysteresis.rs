// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use std::fmt;
use std::time::Duration;

use crate::{Clock, Error, Time, invalid};

/// Which side of a level is the alarming one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    /// Readings at or above the level are the alarming ones.
    High,
    /// Readings at or below the level are the alarming ones.
    Low,
}

impl fmt::Display for Direction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Direction::High => "high",
            Direction::Low => "low",
        })
    }
}

impl Direction {
    /// The factor that turns a Low comparison into a High one: −x ≥ −level
    /// is x ≤ level. Negation is exact in floating point.
    pub(crate) fn sign(self) -> f64 {
        match self {
            Direction::High => 1.0,
            Direction::Low => -1.0,
        }
    }
}

/// An on/off state with separate levels for turning on and turning off: a
/// Schmitt trigger.
///
/// For a High alarm the state turns on at a reading at or above `set` and
/// off only at a reading at or below `clear`, with clear < set; readings
/// strictly between change nothing. Noise whose peak-to-peak amplitude is
/// less than the deadband set − clear can cause at most one change, never a
/// flap. Low is the mirror image.
///
/// Dwell is an optional minimum time in a state after a change: a reading
/// less than dwell after the last change cannot change the state again; it is
/// counted in [`Hysteresis::held`] and not remembered. The first change is
/// never delayed. The state starts off.
///
/// Method: O. H. Schmitt, Journal of Scientific Instruments 15(1), 1938; the
/// deadband as an alarm setting: ANSI/ISA-18.2-2016.
///
/// Build one with [`Hysteresis::new`]. `Copy`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hysteresis {
    sign: f64,
    set: f64, // multiplied by sign
    clear: f64,
    dwell: Duration,
    on: bool,
    held: i64,
    pub(crate) c: Clock,
}

impl Hysteresis {
    /// An off state for `dir` that turns on at `set` and off at `clear`,
    /// both finite, with set > clear for High and set < clear for Low.
    /// `dwell` is the minimum time in a state after a change; zero means
    /// none.
    pub fn new(dir: Direction, set: f64, clear: f64, dwell: Duration) -> Result<Hysteresis, Error> {
        if !set.is_finite() {
            return Err(invalid("set", set, "finite"));
        }
        if !clear.is_finite() {
            return Err(invalid("clear", clear, "finite"));
        }
        if dir == Direction::High && set <= clear {
            return Err(invalid("clear", clear, "< set for High"));
        }
        if dir == Direction::Low && set >= clear {
            return Err(invalid("clear", clear, "> set for Low"));
        }
        let s = dir.sign();
        Ok(Hysteresis {
            sign: s,
            set: s * set,
            clear: s * clear,
            dwell,
            on: false,
            held: 0,
            c: Clock::default(),
        })
    }

    /// Judges reading `x` taken at `at` and returns the state after it: true
    /// for on. It does not allocate.
    pub fn update(&mut self, x: f64, at: Time) -> bool {
        if !x.is_finite() {
            self.c.skipped += 1;
            return self.on;
        }
        if !self.c.accept(at) {
            return self.on;
        }
        let x = x * self.sign;
        if self.on && x > self.clear || !self.on && x < self.set {
            return self.on;
        }
        if !self.c.settled(at, self.dwell) {
            self.held += 1;
            return self.on;
        }
        self.on = !self.on;
        self.c.change(at);
        self.on
    }

    /// The current state: true for on.
    pub fn active(&self) -> bool {
        self.on
    }

    /// The time of the reading that entered the current state: the first
    /// reading's time before any change, [`Time::ZERO`] before any reading.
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

    /// The number of readings past the opposite level that the dwell kept
    /// from changing the state.
    pub fn held(&self) -> i64 {
        self.held
    }

    /// The number of readings refused: non-finite, or not after the last
    /// accepted reading.
    pub fn skipped(&self) -> i64 {
        self.c.skipped
    }

    /// Returns to the off state before any reading and zeroes every count,
    /// keeping the levels and the dwell.
    pub fn reset(&mut self) {
        (self.on, self.held, self.c) = (false, 0, Clock::default());
    }
}
