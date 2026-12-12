// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! ports intervals_test.go

use std::time::Duration;

use super::{Rng, SEC, T0, ms};
use crate::{Intervals, Time};

const HOUR: Duration = Duration::from_secs(3600);

// ports intervals_test.go: TestIntervalsKnownAnswer
// Deviation: Go also asks Late(-time.Hour) on an empty summary; a negative
// threshold is not a std Duration, so the zero threshold stands in for it.
#[test]
fn intervals_known_answer() {
    let mut iv = Intervals::default();
    assert!(
        iv.n() == 0
            && iv.mean().is_zero()
            && iv.min().is_zero()
            && iv.max().is_zero()
            && iv.last().is_zero()
            && !iv.late(Duration::ZERO),
        "zero value: {iv:?}"
    );
    iv.add(T0); // a baseline only
    assert!(iv.n() == 0 && !iv.late(Duration::ZERO));
    let mut at = T0;
    for d in [SEC, 3 * SEC, ms(500), ms(1001)] {
        at = at.add(d);
        iv.add(at);
    }
    // Σ = 5.501 s over 4 gaps: 1.37525 s.
    assert!(
        iv.n() == 4
            && iv.mean() == Duration::from_micros(1_375_250)
            && iv.min() == ms(500)
            && iv.max() == 3 * SEC
            && iv.last() == ms(1001),
        "{iv:?}"
    );
    assert!(
        iv.late(SEC) && !iv.late(ms(1001)),
        "late is strictly greater"
    );
}

// ports intervals_test.go: TestIntervalsMeanTruncates
#[test]
fn intervals_mean_truncates() {
    let mut iv = Intervals::default();
    let mut at = T0;
    iv.add(at);
    for d in [1, 1, 2] {
        at = at.add_nanos(d);
        iv.add(at);
    }
    assert_eq!(iv.mean(), Duration::from_nanos(1));
}

// ports intervals_test.go: TestIntervalsOutOfOrder
#[test]
fn intervals_out_of_order() {
    let mut iv = Intervals::default();
    iv.add(T0);
    iv.add(T0.add(SEC));
    iv.add(T0.add(SEC)); // duplicate
    iv.add(T0.sub(SEC)); // out of order
    iv.add(T0.add(SEC / 2)); // before the baseline still
    iv.add(T0.add(4 * SEC)); // 3 s after the baseline
    assert!(
        iv.skipped() == 3 && iv.n() == 2 && iv.last() == 3 * SEC && iv.mean() == 2 * SEC,
        "{iv:?}"
    );
    iv.reset();
    assert!(iv.n() == 0 && iv.skipped() == 0 && iv.max().is_zero());
    iv.add(T0.sub(HOUR)); // a baseline again, whatever came before
    iv.add(T0);
    assert!(iv.n() == 1 && iv.last() == HOUR);
}

// ports intervals_test.go: TestIntervalsMeanNoOverflow
#[test]
fn intervals_mean_no_overflow() {
    let mut iv = Intervals::default();
    let mut at = Time::ZERO;
    iv.add(at);
    for _ in 0..4 {
        at = at.add_nanos(i64::MAX);
        iv.add(at);
    }
    let big = Duration::from_nanos(i64::MAX as u64);
    assert!(iv.n() == 4 && iv.mean() == big && iv.max() == big, "{iv:?}");
    // And the overflow is real: an i64 sum of four MaxInt64 wraps negative.
    let mut naive = 0i64;
    for _ in 0..4 {
        naive = naive.wrapping_add(i64::MAX);
    }
    assert!(naive < 0, "an i64 sum of four MaxInt64 did not overflow");
}

// ports intervals_test.go: TestIntervalsMatchesExact
#[test]
fn intervals_matches_exact() {
    let mut r = Rng::new(9, 10);
    let mut iv = Intervals::default();
    let mut at = T0;
    iv.add(at);
    let mut sum = 0i128;
    let (mut lo, mut hi) = (i64::MAX, 0i64);
    for i in 0..5000 {
        let mut d = 1 + r.i64n(10_000_000_000);
        if i % 100 == 0 {
            d = 1 + r.i64n(i64::MAX / 8);
        }
        at = at.add_nanos(d);
        iv.add(at);
        sum += d as i128;
        (lo, hi) = (lo.min(d), hi.max(d));
        let want = (sum / (i + 1) as i128) as u64;
        let nd = |x: i64| Duration::from_nanos(x as u64);
        assert!(
            iv.mean() == Duration::from_nanos(want)
                && iv.min() == nd(lo)
                && iv.max() == nd(hi)
                && iv.last() == nd(d),
            "step {i}: {iv:?}"
        );
    }
}
