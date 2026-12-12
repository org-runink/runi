// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::*;

// ports bucket_test.go: TestNewBucketInvalid
#[test]
fn new_bucket_invalid() {
    for (rate, burst) in [
        (0.0, 1),
        (-1.0, 1),
        (f64::NAN, 1),
        (f64::INFINITY, 1),
        (f64::NEG_INFINITY, 1),
        (3e9, 1),   // 1/rate rounds to 0 ns
        (1e-11, 1), // 1/rate is 1e20 ns, past 2^63
        (1.0, 0),
        (1.0, -1),
        (1e-9, 10), // 10 tokens of 1e18 ns each is past 2^63 ns
    ] {
        assert!(
            Bucket::new(rate, burst).is_err(),
            "Bucket::new({rate}, {burst}) accepted"
        );
    }
    for (rate, burst) in [(2e9, 1), (1.0, 1), (1e-9, 9), (1.1e-10, 1)] {
        Bucket::new(rate, burst).unwrap_or_else(|e| panic!("Bucket::new({rate}, {burst}): {e}"));
    }
}

// ports bucket_test.go: TestBucketScript
// One token a second, three at once: a burst of three, then one a second.
#[test]
fn bucket_script() {
    let mut b = must_bucket(1.0, 3);
    assert!(b.interval() == Duration::SECOND && b.rate() == 1.0 && b.burst() == 3);
    assert_eq!(b.tokens(ts(0.0)), 3, "a new bucket holds 3 tokens");
    for i in 0..3 {
        assert!(b.allow(ts(0.0)), "token {i} of the burst refused");
    }
    assert!(
        !b.allow(ts(0.0)) && b.tokens(ts(0.0)) == 0,
        "a fourth token at once"
    );
    assert_eq!(b.next(ts(0.0)), ts(1.0));
    assert!(
        !b.allow(ts(1.0).add(-Duration::NANOSECOND)),
        "a token 1 ns early"
    );
    assert!(
        b.allow(ts(1.0)) && !b.allow(ts(1.0)),
        "not exactly one token after a second"
    );
    assert_eq!(b.next_n(ts(1.0), 3), Some(ts(4.0)));
    assert!(
        b.allow_n(ts(2.5), 0) && b.allow_n(ts(2.5), -4),
        "allow_n of nothing refused"
    );
    assert_eq!(b.next_n(ts(2.5), 0), Some(ts(2.5)));
    assert!(!b.allow_n(ts(100.0), 4), "allow_n above the burst allowed");
    assert_eq!(b.next_n(ts(100.0), 4), None, "next_n above the burst");
    assert_eq!(b.next_n(ts(100.0), 3), Some(ts(100.0)));
    assert!(
        b.allow_n(ts(100.0), 3) && b.tokens(ts(100.0)) == 0,
        "a refilled bucket does not give its burst"
    );
    assert_eq!((b.allowed(), b.denied(), b.late()), (5, 4, 0));
    b.reset();
    assert!(
        b.allowed() == 0
            && b.denied() == 0
            && b.tokens(ts(0.0)) == 3
            && b.burst() == 3
            && b.interval() == Duration::SECOND,
        "reset did not refill and keep the parameters"
    );
    assert!(
        b.allow_n(ts(-50.0), 3),
        "after reset an earlier time is not late"
    );
}

// ports bucket_test.go: TestBucketInterval
#[test]
fn bucket_interval() {
    for (rate, want) in [
        (3.0, 333_333_333),
        (1.5, 666_666_667),
        (2e9, 1),
        (1.0 / 3.0, 3_000_000_000),
        (1e-9, 1_000_000_000_000_000_000),
    ] {
        let b = must_bucket(rate, 1);
        assert_eq!(b.interval().as_nanos(), want, "rate {rate}");
        assert_eq!(b.rate(), 1e9 / want as f64, "rate {rate}");
    }
}

// ports bucket_test.go: TestBucketNoDrift
// A bucket drained daily for ten years has given exactly its burst plus one
// token per interval elapsed.
#[test]
fn bucket_no_drift() {
    let mut b = must_bucket(3.0, 1_000_000);
    let day = 24 * Duration::HOUR + Duration::NANOSECOND; // an awkward step on purpose
    let mut total = 0i64;
    for d in 0..3653i64 {
        let at = t0().add(d * day);
        let n = b.tokens(at);
        assert!(
            b.allow_n(at, n) && !b.allow(at),
            "day {d}: tokens {n} is not exactly what allow_n gives"
        );
        total += n;
        let want = 1_000_000 + (d * day).as_nanos() / b.interval().as_nanos();
        assert_eq!(total, want, "day {d}");
    }
}

// ports bucket_test.go: TestBucketZero
// The default Bucket (Go's zero value) refuses everything and says so.
#[test]
fn bucket_zero() {
    let mut b = Bucket::default();
    assert!(
        !b.allow(ts(0.0)) && b.tokens(ts(0.0)) == 0,
        "the zero bucket gave a token"
    );
    assert_eq!(
        b.next_n(ts(0.0), 1),
        None,
        "the zero bucket promised a token"
    );
    assert!(
        b.next(ts(0.0)).is_zero(),
        "next on the zero bucket is not the zero time"
    );
}

// ports bucket_test.go: TestBucketExtremeTimes
// Large times saturate rather than overflow.
#[test]
fn bucket_extreme_times() {
    let mut b = must_bucket(1e-9, 9); // one token per ~31.7 years, the largest burst allowed
    let far = Time::utc(1, 1, 1, 0, 0, 0, 0);
    assert!(b.allow_n(far, 9) && !b.allow(far), "burst at year 1");
    let end = Time::utc(9999, 1, 1, 0, 0, 0, 0);
    assert!(
        b.tokens(end) == 9 && b.allow_n(end, 9),
        "not full after 9998 years"
    );
    assert_eq!(
        b.next(end),
        end.add(Duration::from_nanos(1_000_000_000_000_000_000))
    );
}
