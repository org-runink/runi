// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! ports counter_test.go

use std::time::Duration;

use super::{Rng, SEC, T0, exact_ratio, ms, rel_err};
use crate::{Counter, Error, Reading, Time};

fn must(width: u32) -> Counter {
    Counter::new(width).unwrap()
}

/// One update against an expected delta and ok.
#[track_caller]
fn want(c: &mut Counter, total: u64, at: Time, delta: u64, ok: bool) -> Option<Reading> {
    let r = c.update(total, at);
    assert_eq!(
        r.is_some(),
        ok,
        "update({total}, {:?}) = {r:?}; want ok {ok}",
        at.since(T0)
    );
    if let Some(r) = r {
        assert_eq!(
            r.delta, delta,
            "update({total}) = {r:?}, want delta {delta}"
        );
    }
    r
}

// ports counter_test.go: TestCounterKnownAnswer
#[test]
fn counter_known_answer() {
    let mut c = must(64);
    want(&mut c, 1000, T0, 0, false); // baseline
    let r = want(&mut c, 1500, T0.add(2 * SEC), 500, true).unwrap();
    assert!(r.interval == 2 * SEC && r.per_second == 250.0, "{r:?}");
    // No change is a valid reading with rate 0.
    let r = want(&mut c, 1500, T0.add(3 * SEC), 0, true).unwrap();
    assert!(r.per_second == 0.0 && r.interval == SEC, "{r:?}");
    // Near 2^64 the integer difference is exact where f64 would lose it.
    c.reset();
    want(&mut c, u64::MAX - 10, T0, 0, false);
    let r = want(&mut c, u64::MAX - 3, T0.add(SEC), 7, true).unwrap();
    assert_eq!(r.per_second, 7.0);
    assert!(c.width() == 64 && c.resets() == 0 && c.wraps() == 0);
    assert!(c.skipped() == 0 && c.invalid() == 0, "{c:?}");
}

// ports counter_test.go: TestCounterIrregular
#[test]
fn counter_irregular() {
    let mut c = must(32);
    let steps: [(Duration, u64, f64); 5] = [
        (Duration::ZERO, 0, 0.0),
        (ms(100), 10, 100.0),
        (ms(1100), 10, 0.0),
        (ms(1350), 1010, 4000.0),
        (ms(4350), 1013, 1.0),
    ];
    for (i, (after, total, rate)) in steps.into_iter().enumerate() {
        let r = c.update(total, T0.add(after));
        assert_eq!(r.is_some(), i > 0, "step {i}");
        if let Some(r) = r {
            assert!(rel_err(r.per_second, rate) <= 1e-15, "step {i}: {r:?}");
        }
    }
}

// ports counter_test.go: TestCounterNanosecondInterval
#[test]
fn counter_nanosecond_interval() {
    for (delta, dt) in [
        (1_000_000_001u64, 1_000_000_001i64), // exactly 1e9 per s
        (1, 1),
        (3, 7),
        (1 << 40, 1_234_567_891),
        (u64::MAX, 1),
        (1, i64::MAX),
        (12345, 3 * 3600 * 1_000_000_000 + 17),
    ] {
        let mut c = must(64);
        c.update(0, T0);
        let r = c.update(delta, T0.add_nanos(dt)).unwrap();
        let exact = exact_ratio(delta as u128 * 1_000_000_000, dt as u128);
        assert!(
            r.interval == Duration::from_nanos(dt as u64) && rel_err(r.per_second, exact) <= 4e-16,
            "delta {delta} over {dt}ns: {r:?}, want {exact}"
        );
    }
}

// ports counter_test.go: TestCounterWrap
#[test]
fn counter_wrap() {
    let mut c = must(8);
    want(&mut c, 250, T0, 0, false);
    // 250 → 255 → 0 → 4: up 10.
    let r = want(&mut c, 4, T0.add(SEC), 10, true).unwrap();
    assert!(r.per_second == 10.0 && c.wraps() == 1 && c.resets() == 0);
    // The baseline is now 4.
    want(&mut c, 14, T0.add(2 * SEC), 10, true);

    let mut c32 = must(32);
    want(&mut c32, u32::MAX as u64 - 99, T0, 0, false);
    want(&mut c32, 900, T0.add(SEC), 1000, true);
    assert_eq!(c32.wraps(), 1);
}

// ports counter_test.go: TestCounterHalfRangeBoundary
#[test]
fn counter_half_range_boundary() {
    for w in [1u32, 2, 8, 16, 32, 63] {
        let modulus = 1u128 << w;
        let half = 1u64 << (w - 1);
        let mask = u64::MAX >> (64 - w);
        // prev = mask, total = half − 1: increase (2^w − mask) + half − 1 = half.
        let mut c = must(w);
        c.update(mask, T0);
        let r = c.update(half - 1, T0.add(SEC));
        assert!(
            r.is_some_and(|r| r.delta == half) && c.wraps() == 1 && c.resets() == 0,
            "w={w} at half: {r:?}"
        );
        // Same arithmetic in wide integers: (2^w − prev) + total.
        let d = modulus - mask as u128 + (half - 1) as u128;
        assert_eq!(d, half as u128, "w={w}: modular arithmetic");
        if w == 1 {
            continue; // 1 bit: the only fall, 1 → 0, implies an increase of exactly half
        }
        let mut c = must(w);
        c.update(mask - 1, T0);
        let r = c.update(half - 1, T0.add(SEC));
        assert!(
            r.is_none() && c.resets() == 1 && c.wraps() == 0,
            "w={w} above half: {r:?}"
        );
        // The reset made half − 1 the baseline.
        let r = c.update(half, T0.add(2 * SEC));
        assert!(r.is_some_and(|r| r.delta == 1), "w={w} after reset: {r:?}");
    }
}

// ports counter_test.go: TestCounterWidth64AlwaysResets
#[test]
fn counter_width64_always_resets() {
    let mut c = must(64);
    c.update(u64::MAX, T0);
    assert!(c.update(0, T0.add(SEC)).is_none() && c.resets() == 1 && c.wraps() == 0);
    c.update(10, T0.add(2 * SEC));
    assert!(c.update(9, T0.add(3 * SEC)).is_none() && c.resets() == 2);
    let r = c.update(20, T0.add(4 * SEC));
    assert!(r.is_some_and(|r| r.delta == 11), "{r:?}");
}

// ports counter_test.go: TestCounterReset
#[test]
fn counter_reset() {
    let mut c = must(32);
    c.update(5_000_000, T0);
    c.update(5_001_000, T0.add(SEC));
    // The device restarted: a small fall is a reset, not a wrap of ~2^32.
    want(&mut c, 40, T0.add(2 * SEC), 0, false);
    assert!(c.resets() == 1 && c.wraps() == 0);
    want(&mut c, 140, T0.add(3 * SEC), 100, true);

    c.reset();
    assert!(c.resets() == 0 && c.width() == 32, "{c:?}");
    want(&mut c, 7, T0, 0, false); // a baseline again
    want(&mut c, 8, T0.add(SEC), 1, true);
}

// ports counter_test.go: TestCounterNonPositiveInterval
#[test]
fn counter_non_positive_interval() {
    let mut c = must(64);
    c.update(100, T0);
    want(&mut c, 200, T0, 0, false); // duplicate time
    want(&mut c, 300, T0.sub(SEC), 0, false); // clock stepped back
    want(&mut c, 0, T0.sub(SEC), 0, false); // and not a reset either
    assert!(c.skipped() == 3 && c.resets() == 0);
    let r = want(&mut c, 150, T0.add(SEC), 50, true).unwrap();
    assert_eq!(r.interval, SEC);
}

// ports counter_test.go: TestCounterInvalidTotal
#[test]
fn counter_invalid_total() {
    let mut c = must(8);
    want(&mut c, 256, T0, 0, false); // not a baseline
    want(&mut c, 10, T0.add(SEC), 0, false);
    want(&mut c, 1 << 40, T0.add(2 * SEC), 0, false);
    want(&mut c, 30, T0.add(3 * SEC), 20, true);
    assert!(c.invalid() == 2 && c.resets() == 0 && c.skipped() == 0);
    // Invalid takes precedence over a bad time.
    want(&mut c, 300, T0, 0, false);
    assert!(c.invalid() == 3 && c.skipped() == 0);
}

// ports counter_test.go: TestCounterRejects
#[test]
fn counter_rejects() {
    for w in [0u32, 65, 128, u32::MAX] {
        assert!(
            matches!(Counter::new(w), Err(Error::Invalid { .. })),
            "width {w}"
        );
    }
    for w in 1..=64 {
        assert!(Counter::new(w).is_ok(), "width {w}");
    }
}

// ports counter_test.go: TestCounterRecoversIncrements
#[test]
fn counter_recovers_increments() {
    for w in [1u32, 3, 8, 16] {
        for seed in 0..20u64 {
            let mut r = Rng::new(w as u64, seed);
            let mut c = must(w);
            let half = 1u64 << (w - 1);
            let mask = u64::MAX >> (64 - w);
            let mut truth = r.u64n(1 << 20); // a running total, never wrapped
            let mut at = T0;
            c.update(truth & mask, at);
            let mut wraps = 0i64;
            for i in 0..2000 {
                let mut inc = r.u64n(half + 1); // 0..half, the boundary included
                if i % 7 == 0 {
                    inc = half;
                }
                wraps += (((truth + inc) >> w) - (truth >> w)) as i64;
                truth += inc;
                let dt = 1 + r.i64n(3_000_000_000);
                at = at.add_nanos(dt);
                let got = c.update(truth & mask, at);
                let got = got.unwrap_or_else(|| panic!("w={w} seed={seed} step {i}: no rate"));
                assert!(
                    got.delta == inc && got.interval == Duration::from_nanos(dt as u64),
                    "w={w} seed={seed} step {i}: {got:?}, want +{inc} over {dt}"
                );
                let exact = inc as f64 / Duration::from_nanos(dt as u64).as_secs_f64();
                assert_eq!(got.per_second, exact, "w={w}");
            }
            assert!(
                c.wraps() == wraps && c.resets() == 0,
                "w={w} seed={seed}: wraps {} (crossings {wraps})",
                c.wraps()
            );
        }
    }
}
