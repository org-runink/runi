// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! ports decayed_test.go

use std::time::Duration;

use super::{Rng, T0, rel_err};
use crate::{Decayed, Error, Time};

const SEC: Duration = Duration::from_secs(1);

// ports decayed_test.go: TestDecayedKnownAnswer
#[test]
fn decayed_known_answer() {
    let mut d = Decayed::new(10 * SEC).unwrap();
    // The first reading is only a baseline.
    assert!(d.update(0, T0).is_none() && d.value().is_nan());
    // +5 over 1 s: rate 5, and the first rate initialises the average.
    assert_eq!(d.update(5, T0.add(SEC)), Some(5.0));
    // +20 over 2 s: rate 10; a = 5·e^−0.2 + 10·(1 − e^−0.2) = 5.906346.
    let v = d.update(25, T0.add(3 * SEC)).unwrap();
    let want = 5.0 * (-0.2f64).exp() + 10.0 * (1.0 - (-0.2f64).exp());
    assert!(
        rel_err(v, want) <= 1e-15 && rel_err(v, 5.906346) <= 1e-6,
        "{v}"
    );
    assert!(d.window() == 10 * SEC && d.value() == v);
}

/// Sample times after start up to and including end, spaced uniformly at
/// random between lo and hi.
fn irregular(r: &mut Rng, start: Time, end: Time, lo: Duration, hi: Duration) -> Vec<Time> {
    let mut ts = Vec::new();
    let mut at = start;
    loop {
        at = at.add(lo).add_nanos(r.i64n((hi - lo).as_nanos() as i64));
        if at >= end {
            ts.push(end);
            return ts;
        }
        ts.push(at);
    }
}

// ports decayed_test.go: TestDecayedConstantRate
#[test]
fn decayed_constant_rate() {
    let mut r = Rng::new(71, 72);
    let mut d = Decayed::new(60 * SEC).unwrap();
    let stalled = |at: Time| at.since(T0) as u64 / 4;
    d.update(stalled(T0), T0);
    for at in irregular(
        &mut r,
        T0,
        T0.add(600 * SEC),
        Duration::from_millis(100),
        3 * SEC,
    ) {
        let v = d.update(stalled(at), at);
        assert!(
            v.is_some_and(|v| rel_err(v, 0.25e9) <= 1e-7),
            "at {}: {v:?}",
            at.since(T0)
        );
    }
}

// ports decayed_test.go: TestDecayedStepTimeConstant
#[test]
fn decayed_step_time_constant() {
    let window = 60 * SEC;
    let (before, after) = (100.0f64, 1100.0f64);
    let step = T0.add(600 * SEC);
    let secs = |a: Time, b: Time| Duration::from_nanos(a.since(b) as u64).as_secs_f64();
    let total = |at: Time| -> u64 {
        if at < step {
            (before * secs(at, T0)) as u64
        } else {
            (before * secs(step, T0) + after * secs(at, step)) as u64
        }
    };
    for seed in 0..20u64 {
        let mut r = Rng::new(73, seed);
        let mut d = Decayed::new(window).unwrap();
        d.update(total(T0), T0);
        let mut times = irregular(&mut r, T0, step, Duration::from_millis(100), 3 * SEC);
        times.extend(irregular(
            &mut r,
            step,
            step.add(window),
            Duration::from_millis(100),
            Duration::from_millis(500),
        ));
        let alpha = 1.0 - (-1.55 / window.as_secs_f64()).exp();
        let (mut fixed, mut prev, mut prev_at) = (before, total(T0), T0);
        let mut got = f64::NAN;
        for &at in &times {
            d.update(total(at), at);
            got = d.value();
            let rate = (total(at) - prev) as f64 / secs(at, prev_at);
            fixed += alpha * (rate - fixed);
            (prev, prev_at) = (total(at), at);
        }
        let want = before + (after - before) * (1.0 - 1.0 / std::f64::consts::E);
        assert!(
            (got - want).abs() <= 0.05,
            "seed {seed}: one window after the step {got}, want {want}"
        );
        assert!(
            (fixed - want).abs() >= 100.0,
            "seed {seed}: fixed-weight EMA {fixed} within 100 of {want}: the spacing no longer shows the jitter error"
        );
    }
}

// ports decayed_test.go: TestDecayedCounterReset
#[test]
fn decayed_counter_reset() {
    let mut d = Decayed::new(SEC).unwrap();
    d.update(1000, T0);
    d.update(2000, T0.add(SEC)); // rate 1000
    // The counter restarts: no rate, a new baseline, the average kept.
    assert!(d.update(10, T0.add(2 * SEC)).is_none() && d.value() == 1000.0 && d.resets() == 1);
    let v = d.update(20, T0.add(3 * SEC));
    let want = 1000.0 + (10.0 - 1000.0) * (1.0 - (-1.0f64).exp());
    assert!(
        v.is_some_and(|v| rel_err(v, want) <= 1e-12),
        "{v:?}, want {want}"
    );
}

// ports decayed_test.go: TestDecayedLargeTotals
#[test]
fn decayed_large_totals() {
    let mut d = Decayed::new(SEC).unwrap();
    d.update(u64::MAX - 10, T0);
    assert_eq!(d.update(u64::MAX - 5, T0.add(SEC)), Some(5.0));
    assert_eq!(
        (u64::MAX - 5) as f64 - (u64::MAX - 10) as f64,
        0.0,
        "f64 resolves these totals"
    );
}

// ports decayed_test.go: TestDecayedSkipsNonPositiveInterval
#[test]
fn decayed_skips_non_positive_interval() {
    let mut d = Decayed::new(SEC).unwrap();
    d.update(100, T0);
    assert!(d.update(200, T0).is_none(), "zero interval produced a rate");
    assert!(
        d.update(300, T0.sub(SEC)).is_none(),
        "negative interval produced a rate"
    );
    assert!(d.skipped() == 2 && d.resets() == 0);
    assert_eq!(d.update(150, T0.add(SEC)), Some(50.0));
    d.reset();
    assert!(d.skipped() == 0 && d.window() == SEC && d.value().is_nan());
    assert!(
        d.update(0, T0).is_none(),
        "after reset the first reading is a baseline"
    );
}

// ports decayed_test.go: TestDecayedRejects
// Deviation: Go also rejects a negative window; a std Duration cannot be
// negative, so zero is the one invalid value left.
#[test]
fn decayed_rejects() {
    assert!(matches!(
        Decayed::new(Duration::ZERO),
        Err(Error::Invalid { .. })
    ));
}
