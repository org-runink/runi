// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use std::time::Duration;

use crate::{Clock, Time};

/// How long a condition must hold before a [`Debounce`] follows it: for at
/// least `duration`, measured from the first reading of the run to the
/// current one, and over at least `readings` consecutive readings. Both must
/// be met. The default is no delay. `readings` of 0 and 1 are the same
/// requirement.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Delay {
    /// The minimum time from the run's first reading to the current one.
    pub duration: Duration,
    /// The minimum number of consecutive readings in the run.
    pub readings: usize,
}

/// An on/off state that follows a boolean condition only once the condition
/// has held, continuously, for a set time or number of readings.
///
/// The state turns on only after the condition has been true on every
/// reading of a run that satisfies the on [`Delay`], and off only after it
/// has been false on every reading of a run that satisfies the off Delay. A
/// single reading that agrees with the current state ends the run.
/// "Continuously" means as far as the readings show.
///
/// Method: the on-delay and off-delay timers of ANSI/ISA-18.2-2016; the count
/// of consecutive readings is the integrating debouncer of switch inputs.
///
/// The default value has no delays: it follows its condition at every
/// reading. `Copy`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Debounce {
    on: Delay,
    off: Delay,
    state: bool,
    pending: bool,
    run_at: Time,
    run_n: usize,
    pub(crate) c: Clock,
}

impl Debounce {
    /// An off state that turns on after the condition has held for `on` and
    /// off after it has failed for `off`.
    pub fn new(on: Delay, off: Delay) -> Debounce {
        Debounce {
            on,
            off,
            ..Debounce::default()
        }
    }

    /// Reports the condition as read at `at` and returns the state after it:
    /// true for on. It does not allocate.
    pub fn update(&mut self, cond: bool, at: Time) -> bool {
        if !self.c.accept(at) {
            return self.state;
        }
        if cond == self.state {
            self.pending = false;
            return self.state;
        }
        let need = if self.state { self.off } else { self.on };
        if !self.pending {
            (self.pending, self.run_at, self.run_n) = (true, at, 0);
        }
        if self.run_n < need.readings {
            self.run_n += 1;
        }
        if self.run_n >= need.readings
            && at.since(self.run_at) as i128 >= need.duration.as_nanos() as i128
        {
            (self.state, self.pending) = (cond, false);
            self.c.change(at);
        }
        self.state
    }

    /// The current state: true for on.
    pub fn active(&self) -> bool {
        self.state
    }

    /// Whether a run is open that will change the state if it lasts.
    pub fn pending(&self) -> bool {
        self.pending
    }

    /// The time of the reading that entered the current state (the reading
    /// that completed the run); the first reading's time before any change,
    /// [`Time::ZERO`] before any reading.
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

    /// The number of readings not after the last accepted reading.
    pub fn skipped(&self) -> i64 {
        self.c.skipped
    }

    /// Returns to the off state before any reading and zeroes every count,
    /// keeping the delays.
    pub fn reset(&mut self) {
        *self = Debounce::new(self.on, self.off);
    }
}
