// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use std::fmt;

use crate::{Duration, Invalid, Steps, Time};

/// A [`Breaker`]'s state. The discriminants are fixed: `Closed` = 0,
/// `Open` = 1, `HalfOpen` = 2.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum State {
    /// Calls are allowed, and consecutive failures are counted.
    #[default]
    Closed = 0,
    /// Calls are refused until the open duration has passed.
    Open = 1,
    /// A limited number of probe calls are allowed; their results decide
    /// whether the breaker closes or opens again.
    HalfOpen = 2,
}

/// "closed", "open" or "half-open".
impl fmt::Display for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            State::Closed => "closed",
            State::Open => "open",
            State::HalfOpen => "half-open",
        })
    }
}

/// Stops calling something that keeps failing, and tries it again,
/// carefully, after a while.
///
/// - Closed: [`allow`](Breaker::allow) admits every call.
///   [`record`](Breaker::record) counts consecutive failures; a success resets
///   the count, and `threshold` failures in a row open the breaker.
/// - Open: `allow` refuses every call until `open_for` has passed since the
///   breaker opened; then the breaker is half-open.
/// - HalfOpen: `allow` admits up to `probes` calls, and refuses the rest. If
///   any probe fails, the breaker opens again for another `open_for`; once
///   `probes` of them have succeeded, it closes.
///
/// Every change of state is counted in [`transitions`](Breaker::transitions),
/// and [`since`](Breaker::since) is the time of the latest. The move from
/// Open to HalfOpen happens at the first `allow`, `record` or `state` call at
/// or after the end of the open period.
///
/// Results are matched to calls only by count. In HalfOpen a `record` counts
/// as a probe's result only while an admitted probe has not yet reported; any
/// other result is ignored, as is every `record` while the breaker is Open.
/// A probe whose result is never recorded holds its place; record a
/// timed-out probe as a failure.
///
/// Method: the Circuit Breaker pattern of M. T. Nygard, Release It!, 2nd ed.,
/// Pragmatic Bookshelf, 2018, chapter 5. Allowing more than one trial and
/// requiring all of them to succeed is a stricter form of the same rule.
///
/// A time before the latest one the breaker has seen is taken as the latest
/// (and counted in [`late`](Breaker::late)), so a clock stepped back cannot
/// end an open period early.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Breaker {
    threshold: i64,
    open_for: Duration,
    probes: i64,
    pub(crate) state: State,
    since: Time,
    failures: i64,  // consecutive failures while closed
    admitted: i64,  // probes admitted in this half-open state
    pending: i64,   // admitted probes not yet reported
    successes: i64, // probes reported successful
    transitions: i64,
    pub(crate) c: Steps,
}

impl Breaker {
    /// A closed breaker that opens after `threshold` ≥ 1 consecutive
    /// failures, stays open for `open_for` ≥ 0, and then admits `probes` ≥ 1
    /// trial calls, all of which must succeed for it to close.
    pub fn new(threshold: i64, open_for: Duration, probes: i64) -> Result<Breaker, Invalid> {
        if threshold < 1 {
            return Err(Invalid::new("threshold", threshold, ">= 1"));
        }
        if open_for < Duration::ZERO {
            return Err(Invalid::new("open_for", open_for, ">= 0"));
        }
        if probes < 1 {
            return Err(Invalid::new("probes", probes, ">= 1"));
        }
        Ok(Breaker::fresh(threshold, open_for, probes))
    }

    fn fresh(threshold: i64, open_for: Duration, probes: i64) -> Breaker {
        Breaker {
            threshold,
            open_for,
            probes,
            state: State::Closed,
            since: Time::ZERO,
            failures: 0,
            admitted: 0,
            pending: 0,
            successes: 0,
            transitions: 0,
            c: Steps::default(),
        }
    }

    /// Moves the clock to `at` and an Open breaker whose period has passed to
    /// HalfOpen.
    fn advance(&mut self, at: Time) {
        self.c.step(at);
        if self.state == State::Open && self.c.last.sub(self.since) >= self.open_for {
            self.to(State::HalfOpen);
        }
    }

    fn to(&mut self, s: State) {
        self.state = s;
        self.since = self.c.last;
        self.failures = 0;
        self.admitted = 0;
        self.pending = 0;
        self.successes = 0;
        self.transitions += 1;
    }

    /// Reports whether a call may be made at time `at`. In HalfOpen, a true
    /// result admits a probe, whose result the caller must
    /// [`record`](Breaker::record). It does not allocate.
    pub fn allow(&mut self, at: Time) -> bool {
        self.advance(at);
        match self.state {
            State::Closed => true,
            State::HalfOpen if self.admitted < self.probes => {
                self.admitted += 1;
                self.pending += 1;
                true
            }
            _ => false,
        }
    }

    /// Reports the result of a call at time `at`: `ok` for success. It does
    /// not allocate.
    pub fn record(&mut self, ok: bool, at: Time) {
        self.advance(at);
        match self.state {
            State::Closed => {
                if ok {
                    self.failures = 0;
                    return;
                }
                self.failures += 1;
                if self.failures >= self.threshold {
                    self.to(State::Open);
                }
            }
            State::HalfOpen => {
                if self.pending == 0 {
                    return;
                }
                self.pending -= 1;
                if !ok {
                    self.to(State::Open);
                    return;
                }
                self.successes += 1;
                if self.successes >= self.probes {
                    self.to(State::Closed);
                }
            }
            State::Open => {}
        }
    }

    /// The state at time `at`. It moves an Open breaker whose period has
    /// passed to HalfOpen, as `allow` and `record` do.
    pub fn state(&mut self, at: Time) -> State {
        self.advance(at);
        self.state
    }

    /// The time the current state was entered: the zero time before the first
    /// change.
    pub fn since(&self) -> Time {
        self.since
    }

    /// The end of the current open period, and the zero time when the
    /// breaker is not open.
    pub fn open_until(&self) -> Time {
        if self.state != State::Open {
            return Time::ZERO;
        }
        self.since.add(self.open_for)
    }

    /// The number of consecutive failures recorded while closed.
    pub fn failures(&self) -> i64 {
        self.failures
    }

    /// Sets the failure count the shared form kept outside the lock.
    pub(crate) fn set_failures(&mut self, n: i64) {
        self.failures = n;
    }

    /// The number of changes of state.
    pub fn transitions(&self) -> i64 {
        self.transitions
    }

    /// The number of calls whose time was before the latest time the breaker
    /// had seen, and was taken as that time.
    pub fn late(&self) -> i64 {
        self.c.late
    }

    /// Closes the breaker, forgets every time it has seen and zeroes every
    /// count, keeping the threshold, open duration and probes.
    pub fn reset(&mut self) {
        *self = Breaker::fresh(self.threshold, self.open_for, self.probes);
    }
}
