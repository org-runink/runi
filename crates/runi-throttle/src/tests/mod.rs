// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The Go package's tests, file by file. This module holds what Go's
//! model_test.go shares with the rest: the times, the random calls, and the
//! naive reference of each type.

use std::collections::HashMap;

use crate::backoff::below;
use crate::*;

mod backoff;
mod breaker;
mod bucket;
mod claims;
mod cooldown;
mod fuzz;
mod model;
mod nojitter;
mod quota;
mod time;

/// The Go tests' t0: 2026-01-01T00:00:00Z.
pub(crate) fn t0() -> Time {
    Time::utc(2026, 1, 1, 0, 0, 0, 0)
}

/// t0 plus s seconds.
pub(crate) fn ts(s: f64) -> Time {
    t0().add(Duration::from_secs_f64(s))
}

pub(crate) fn ms(n: i64) -> Duration {
    n * Duration::MILLISECOND
}

pub(crate) fn secs(n: i64) -> Duration {
    n * Duration::SECOND
}

/// The tests' random source: Go's `rand.Rand` over a PCG, reduced to what
/// they use.
pub(crate) struct Rng(pub(crate) Pcg);

impl Rng {
    pub(crate) fn new(a: u64, b: u64) -> Rng {
        Rng(Pcg::new(a, b))
    }
    /// Uniform on [0, n).
    pub(crate) fn int_n(&mut self, n: i64) -> i64 {
        below(&mut self.0, n as u64) as i64
    }
    pub(crate) fn uint64(&mut self) -> u64 {
        self.0.uint64()
    }
}

/// One offered call: a time, a size or key, and a flag whose meaning depends
/// on the type (Breaker: the result to record).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Call {
    pub(crate) at: Time,
    pub(crate) n: i64,
    pub(crate) key: i64,
    pub(crate) ok: bool,
    pub(crate) op: i64,
}

/// n calls. Time steps range over −2 s to +5 s in steps of 250 ms, so
/// duplicates and out-of-order times are common and boundaries are hit
/// exactly; sizes range over −1 to 6 and keys over 0 to 7.
pub(crate) fn random_calls(r: &mut Rng, n: usize) -> Vec<Call> {
    let mut at = t0();
    (0..n)
        .map(|_| {
            at = at.add((r.int_n(29) - 8) * ms(250));
            Call {
                at,
                n: r.int_n(8) - 1,
                key: r.int_n(8),
                ok: r.int_n(3) != 0,
                op: r.int_n(4),
            }
        })
        .collect()
}

/// The crate's rule for times, written once, naively: the effective time of
/// each call is the largest time offered so far.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Latest {
    pub(crate) t: Time,
    pub(crate) started: bool,
    pub(crate) late: i64,
}

impl Latest {
    pub(crate) fn at(&mut self, t: Time) -> Time {
        if self.started && t.before(self.t) {
            self.late += 1;
            return self.t;
        }
        self.t = t;
        self.started = true;
        t
    }
    /// The effective time of a call at t, without recording it.
    pub(crate) fn now(&self, t: Time) -> Time {
        if self.started && t.before(self.t) {
            self.t
        } else {
            t
        }
    }
}

/// The token bucket's definition, not its algorithm: it keeps every allowed
/// request and allows a new one of n tokens at t only if no stretch of time
/// from an allowed request to t would then hold more than burst + (t − s)/T
/// tokens. O(requests) per call.
#[derive(Clone, Debug, Default)]
pub(crate) struct RefBucket {
    pub(crate) t: i64,
    pub(crate) burst: i64,
    pub(crate) clk: Latest,
    pub(crate) taken: Vec<(Time, i64)>,
}

impl RefBucket {
    pub(crate) fn new(t: i64, burst: i64) -> RefBucket {
        RefBucket {
            t,
            burst,
            ..RefBucket::default()
        }
    }
    pub(crate) fn allow(&mut self, at: Time, n: i64) -> bool {
        let now = self.clk.at(at);
        if n <= 0 {
            return true;
        }
        if n > self.burst {
            return false;
        }
        let mut sum = n;
        for &(t, k) in self.taken.iter().rev() {
            sum += k;
            if self.over(sum, now.sub(t)) {
                return false;
            }
        }
        self.taken.push((now, n));
        true
    }
    /// Whether sum tokens in a stretch of length e exceed burst + e/T,
    /// compared with ⌊e/T⌋ so that no product can overflow.
    fn over(&self, sum: i64, e: Duration) -> bool {
        sum - self.burst > e.as_nanos() / self.t
    }
    /// The largest m ≤ burst that allow would accept now.
    pub(crate) fn tokens(&self, at: Time) -> i64 {
        let now = self.clk.now(at);
        let mut best = 0;
        for m in 1..=self.burst {
            let mut sum = m;
            let mut fits = true;
            for &(t, k) in self.taken.iter().rev() {
                sum += k;
                if self.over(sum, now.sub(t)) {
                    fits = false;
                    break;
                }
            }
            if fits {
                best = m;
            }
        }
        best
    }
}

/// Counts per window in a map, the window found by a different floor than
/// the crate's.
pub(crate) struct RefQuota {
    pub(crate) limit: i64,
    pub(crate) w: i64,
    pub(crate) origin: Time,
    pub(crate) clk: Latest,
    pub(crate) used: HashMap<i64, i64>,
}

impl RefQuota {
    pub(crate) fn new(limit: i64, w: i64, origin: Time) -> RefQuota {
        RefQuota {
            limit,
            w,
            origin,
            clk: Latest::default(),
            used: HashMap::new(),
        }
    }
    pub(crate) fn window(&self, now: Time) -> i64 {
        let (e, w) = (
            i128::from(now.sub(self.origin).as_nanos()),
            i128::from(self.w),
        );
        ((e - ((e % w) + w) % w) / w) as i64
    }
    pub(crate) fn allow(&mut self, at: Time, n: i64) -> bool {
        let now = self.clk.at(at);
        if n <= 0 {
            return true;
        }
        let k = self.window(now);
        let u = self.used.entry(k).or_insert(0);
        if *u + n > self.limit {
            return false;
        }
        *u += n;
        true
    }
}

/// Keeps every key's last allowed time forever and counts live keys by
/// scanning them all.
#[derive(Clone)]
pub(crate) struct RefCooldown {
    pub(crate) period: Duration,
    pub(crate) max: i64,
    pub(crate) clk: Latest,
    pub(crate) last: HashMap<i64, Time>,
}

impl RefCooldown {
    pub(crate) fn new(period: Duration, max: i64) -> RefCooldown {
        RefCooldown {
            period,
            max,
            clk: Latest::default(),
            last: HashMap::new(),
        }
    }
    fn live(&self, now: Time, k: i64) -> bool {
        matches!(self.last.get(&k), Some(s) if now.sub(*s) < self.period)
    }
    /// (ok, full)
    pub(crate) fn allow(&mut self, k: i64, at: Time) -> (bool, bool) {
        let now = self.clk.at(at);
        if self.live(now, k) {
            return (false, false);
        }
        let n = self.last.keys().filter(|&&key| self.live(now, key)).count() as i64;
        if self.max > 0 && n >= self.max {
            return (false, true);
        }
        self.last.insert(k, now);
        (true, false)
    }
    /// Whether k would be allowed at t, changing nothing.
    pub(crate) fn dry(&self, k: i64, t: Time) -> (bool, bool) {
        self.clone().allow(k, t)
    }
}

/// The state machine of the Breaker doc, written as a table of what each
/// event does in each state.
#[derive(Default)]
pub(crate) struct RefBreaker {
    pub(crate) threshold: i64,
    pub(crate) probes: i64,
    pub(crate) open_for: Duration,
    pub(crate) clk: Latest,
    pub(crate) state: State,
    pub(crate) entered: Time,
    pub(crate) fails: i64,
    out: i64,
    good: i64,
    given: i64,
    pub(crate) changes: i64,
}

impl RefBreaker {
    pub(crate) fn new(threshold: i64, open_for: Duration, probes: i64) -> RefBreaker {
        RefBreaker {
            threshold,
            open_for,
            probes,
            ..RefBreaker::default()
        }
    }
    fn enter(&mut self, s: State, now: Time) {
        self.state = s;
        self.entered = now;
        self.changes += 1;
        self.fails = 0;
        self.out = 0;
        self.good = 0;
        self.given = 0;
    }
    pub(crate) fn tick(&mut self, at: Time) -> Time {
        let now = self.clk.at(at);
        if self.state == State::Open && !now.before(self.entered.add(self.open_for)) {
            self.enter(State::HalfOpen, now);
        }
        now
    }
    pub(crate) fn allow(&mut self, at: Time) -> bool {
        self.tick(at);
        if self.state == State::Closed {
            return true;
        }
        if self.state == State::HalfOpen && self.given < self.probes {
            self.given += 1;
            self.out += 1;
            return true;
        }
        false
    }
    pub(crate) fn record(&mut self, ok: bool, at: Time) {
        let now = self.tick(at);
        if self.state == State::Closed && ok {
            self.fails = 0;
        } else if self.state == State::Closed {
            self.fails += 1;
            if self.fails == self.threshold {
                self.enter(State::Open, now);
            }
        } else if self.state == State::HalfOpen && self.out > 0 && !ok {
            self.enter(State::Open, now);
        } else if self.state == State::HalfOpen && self.out > 0 {
            self.out -= 1;
            self.good += 1;
            if self.good == self.probes {
                self.enter(State::Closed, now);
            }
        }
    }
}

pub(crate) fn must_bucket(rate: f64, burst: i64) -> Bucket {
    Bucket::new(rate, burst).expect("bucket")
}

pub(crate) fn must_quota(limit: i64, w: Duration, origin: Time) -> Quota {
    Quota::new(limit, w, origin).expect("quota")
}

pub(crate) fn must_cooldown(period: Duration, max_keys: i64) -> Cooldown<i64> {
    Cooldown::new(period, max_keys).expect("cooldown")
}

pub(crate) fn must_breaker(threshold: i64, open_for: Duration, probes: i64) -> Breaker {
    Breaker::new(threshold, open_for, probes).expect("breaker")
}

pub(crate) fn must_backoff(j: Jitter, base: Duration, cap: Duration, seed: u64) -> Backoff<Pcg> {
    Backoff::new(
        j,
        base,
        cap,
        Some(Pcg::new(seed, seed ^ 0x9e37_79b9_7f4a_7c15)),
    )
    .expect("backoff")
}
