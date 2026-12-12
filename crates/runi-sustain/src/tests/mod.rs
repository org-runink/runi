// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Ports of the Go package's tests, file by file. Go's math/rand/v2 PCG
//! Ports of the Go package's tests, file by file; the shared references of
//! model_test.go live here. Go's math/rand/v2 PCG streams are replaced by a
//! local splitmix64 generator; every Go test here checks properties against
//! references, so the checks are kept and only the draws differ. Go's
//! raceScale (1 without the race detector) is 1 here: Rust has no race build.

mod band;
mod debounce;
mod fuzz;
mod hysteresis;
mod model;
mod nofm;
mod rules;
mod slew;

use std::time::Duration;

use crate::{Delay, Direction, Edge, Time};

/// 2026-01-01T00:00:00Z in Unix nanoseconds, the Go tests' t0.
pub(crate) const T0: Time = Time::from_nanos(1_767_225_600_000_000_000);

/// t0 plus s seconds (Go: t0.Add(time.Duration(s * float64(time.Second)))).
pub(crate) fn ts(s: f64) -> Time {
    T0.add_nanos((s * 1e9) as i64)
}

pub(crate) const SEC: Duration = Duration::from_secs(1);

/// One offered input: a value (or, for Debounce, a condition) and its time.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Reading {
    pub(crate) x: f64,
    pub(crate) cond: bool,
    pub(crate) at: Time,
}

/// The crate's rule for which readings count, written once, naively.
pub(crate) fn accepted(rs: &[Reading], check_value: bool) -> (Vec<Reading>, i64) {
    let mut out: Vec<Reading> = Vec::new();
    let mut skipped = 0;
    for &r in rs {
        if check_value && !r.x.is_finite() {
            skipped += 1;
            continue;
        }
        if out.last().is_some_and(|l| !r.at.after(l.at)) {
            skipped += 1;
            continue;
        }
        out.push(r);
    }
    (out, skipped)
}

/// n readings: small integer values, one in twenty NaN or ±Inf, time steps
/// from −2 s to +5 s so duplicates and out-of-order times are common.
pub(crate) fn random_readings(r: &mut Rng, n: usize, lo: i64, hi: i64) -> Vec<Reading> {
    let mut at = T0;
    (0..n)
        .map(|_| {
            at = at.add_nanos((r.intn(8) as i64 - 2) * 1_000_000_000);
            let mut x = (lo + r.i64n(hi - lo + 1)) as f64;
            match r.intn(20) {
                0 => x = f64::NAN,
                1 => {
                    x = if r.intn(2) == 0 {
                        f64::INFINITY
                    } else {
                        f64::NEG_INFINITY
                    }
                }
                _ => {}
            }
            Reading {
                x,
                cond: r.intn(3) == 0,
                at,
            }
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StateRef {
    pub(crate) level: usize,
    pub(crate) since: Time,
    pub(crate) transitions: i64,
}

/// A level per accepted reading into the full reference.
pub(crate) fn trace(acc: &[Reading], levels: &[usize]) -> Vec<StateRef> {
    let (mut prev, mut since, mut n) = (0, Time::ZERO, 0);
    levels
        .iter()
        .enumerate()
        .map(|(i, &l)| {
            if i == 0 {
                since = acc[0].at;
            }
            if l != prev {
                (since, n) = (acc[i].at, n + 1);
            }
            prev = l;
            StateRef {
                level: l,
                since,
                transitions: n,
            }
        })
        .collect()
}

pub(crate) fn b2i(b: bool) -> usize {
    usize::from(b)
}

/// The no-dwell Hysteresis another way: the latest reading at or past
/// either level decides.
pub(crate) fn ref_hysteresis_decisive(
    dir: Direction,
    set: f64,
    clear: f64,
    acc: &[Reading],
) -> Vec<usize> {
    let s = dir.sign();
    (0..acc.len())
        .map(|i| {
            for j in (0..=i).rev() {
                let x = s * acc[j].x;
                if x >= s * set {
                    return 1;
                } else if x <= s * clear {
                    return 0;
                }
            }
            0
        })
        .collect()
}

/// Every edge a trigger; the level is the number on, taken only if the
/// dwell since the last change has passed.
pub(crate) fn ref_band(edges: &[Edge], dwell: Duration, acc: &[Reading]) -> Vec<usize> {
    let mut level = 0;
    let mut last_change: Option<Time> = None;
    acc.iter()
        .map(|r| {
            let mut k = 0;
            for (e, ed) in edges.iter().enumerate() {
                let mut on = e < level;
                if r.x >= ed.up {
                    on = true;
                } else if r.x <= ed.down {
                    on = false;
                }
                k += b2i(on);
            }
            if k != level
                && last_change.is_none_or(|c| r.at.since(c) as i128 >= dwell.as_nanos() as i128)
            {
                level = k;
                last_change = Some(r.at);
            }
            level
        })
        .collect()
}

pub(crate) fn ref_hysteresis(
    dir: Direction,
    set: f64,
    clear: f64,
    dwell: Duration,
    acc: &[Reading],
) -> Vec<usize> {
    let s = dir.sign();
    let flipped: Vec<Reading> = acc.iter().map(|r| Reading { x: s * r.x, ..*r }).collect();
    ref_band(
        &[Edge {
            up: s * set,
            down: s * clear,
        }],
        dwell,
        &flipped,
    )
}

pub(crate) fn ref_nofm(
    dir: Direction,
    level: f64,
    n: usize,
    m: usize,
    acc: &[Reading],
) -> Vec<usize> {
    let s = dir.sign();
    (0..acc.len())
        .map(|i| {
            let c: usize = (i.saturating_sub(m - 1)..=i)
                .map(|j| b2i(s * acc[j].x >= s * level))
                .sum();
            b2i(c >= n)
        })
        .collect()
}

/// Scans back over the run disagreeing with the state.
pub(crate) fn ref_debounce(on: Delay, off: Delay, acc: &[Reading]) -> Vec<usize> {
    let mut state = false;
    (0..acc.len())
        .map(|i| {
            let need = if state { off } else { on };
            let mut j = i as isize;
            while j >= 0 && acc[j as usize].cond != state {
                j -= 1;
            }
            let run = (i as isize - j) as usize;
            if run > 0
                && run >= need.readings
                && acc[i].at.since(acc[(j + 1) as usize].at) as i128
                    >= need.duration.as_nanos() as i128
            {
                state = !state;
            }
            b2i(state)
        })
        .collect()
}

/// Go's math.Max / math.Min: NaN if either is NaN.
fn go_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a > b || a == b && a.is_sign_positive() {
        a
    } else {
        b
    }
}
fn go_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a < b || a == b && a.is_sign_negative() {
        a
    } else {
        b
    }
}

pub(crate) fn secs_between(a: Time, b: Time) -> f64 {
    Duration::from_nanos(a.since(b) as u64).as_secs_f64()
}

/// The limiter as a clamp, with the same one-addition rounding.
pub(crate) fn ref_slew(rise: f64, fall: f64, acc: &[Reading]) -> Vec<f64> {
    let mut out: Vec<f64> = Vec::with_capacity(acc.len());
    for (i, r) in acc.iter().enumerate() {
        if i == 0 {
            out.push(r.x);
            continue;
        }
        let dt = secs_between(r.at, acc[i - 1].at);
        let y = out[i - 1];
        out.push(go_max(go_min(r.x, y + rise * dt), y - fall * dt));
    }
    out
}

#[track_caller]
pub(crate) fn check_state(name: &str, i: usize, level: usize, since: Time, n: i64, want: StateRef) {
    assert!(
        level == want.level && since == want.since && n == want.transitions,
        "{name} reading {i}: level {level} since {} transitions {n}, want {want:?}",
        since.since(T0)
    );
}
/// A small deterministic generator (splitmix64), standing in for Go's
/// math/rand/v2 in property tests.
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(a: u64, b: u64) -> Rng {
        Rng(a.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ b.rotate_left(32) ^ 0xD1B5_4A32_D192_ED03)
    }

    pub(crate) fn u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in [0, n), n > 0 (Lemire's multiply-shift; bias < 2^-64·n).
    pub(crate) fn u64n(&mut self, n: u64) -> u64 {
        ((self.u64() as u128 * n as u128) >> 64) as u64
    }

    pub(crate) fn i64n(&mut self, n: i64) -> i64 {
        self.u64n(n as u64) as i64
    }

    pub(crate) fn intn(&mut self, n: usize) -> usize {
        self.u64n(n as u64) as usize
    }

    /// Uniform in [0, 1).
    pub(crate) fn f64(&mut self) -> f64 {
        (self.u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Exponential with rate 1.
    pub(crate) fn exp(&mut self) -> f64 {
        -(1.0 - self.f64()).ln()
    }

    /// Standard normal (Marsaglia polar method).
    pub(crate) fn norm(&mut self) -> f64 {
        loop {
            let u = 2.0 * self.f64() - 1.0;
            let v = 2.0 * self.f64() - 1.0;
            let s = u * u + v * v;
            if s > 0.0 && s < 1.0 {
                return u * (-2.0 * s.ln() / s).sqrt();
            }
        }
    }
}
