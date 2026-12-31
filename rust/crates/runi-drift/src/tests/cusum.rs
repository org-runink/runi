// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! ports cusum_test.go

use crate::{Cusum, Error, Signal};

// ports cusum_test.go: TestCUSUMKnownAnswer
#[test]
fn cusum_known_answer() {
    // target 10, k 1, h 3: S⁺ = max(0, S⁺ + x − 11), S⁻ = max(0, S⁻ + 9 − x).
    let mut c = Cusum::new(10.0, 1.0, 3.0).unwrap();
    use Signal::{Down, None, Up};
    for (i, (x, up, down, since, want)) in [
        (12.0, 1.0, 0.0, 1, None),
        (13.0, 3.0, 0.0, 2, None), // at h is not over h
        (11.0, 3.0, 0.0, 3, None), // still positive: the run goes on
        (12.0, 4.0, 0.0, 4, Up),   // 4 > 3; began at sample 1
        (12.0, 5.0, 0.0, 5, Up),   // a signal resets nothing
        (4.0, 0.0, 5.0, 1, Down),
        (9.0, 0.0, 5.0, 2, Down),
        (10.0, 0.0, 4.0, 3, Down),
        (14.0, 3.0, 0.0, 1, None),
    ]
    .into_iter()
    .enumerate()
    {
        let got = c.add(x);
        assert!(
            got == want && c.upper() == up && c.lower() == down && c.since() == since,
            "step {i} x={x}: {got} up {} down {} since {}",
            c.upper(),
            c.lower(),
            c.since()
        );
    }
    assert_eq!(c.n(), 9);
}

// ports cusum_test.go: TestCUSUMBothSides
#[test]
fn cusum_both_sides() {
    let mut c = Cusum::new(0.0, 0.0, 3.0).unwrap();
    c.add(10.0);
    let s = c.add(-5.0); // S⁺ 5, S⁻ 5: tie goes to Up
    assert!(s == Signal::Up && c.lower() == 5.0, "tie: {s}");
    c.reset();
    c.add(10.0);
    assert_eq!(c.add(-6.0), Signal::Down); // S⁺ 4, S⁻ 6
    assert_eq!(c.since(), 1);
}

// ports cusum_test.go: TestCUSUMCapsAtMaxFloat
#[test]
fn cusum_caps_at_max_float() {
    let mut c = Cusum::new(0.0, 0.0, 1.0).unwrap();
    c.add(f64::MAX);
    c.add(f64::MAX); // uncapped this would be Inf
    assert_eq!(c.upper(), f64::MAX);
    assert_eq!(
        f64::MAX + f64::MAX,
        f64::INFINITY,
        "the test no longer overflows"
    );
    let s = c.add(-f64::MAX);
    assert!(
        s == Signal::Down && c.upper() == 0.0,
        "did not drain: {s} {}",
        c.upper()
    );
}

// ports cusum_test.go: TestCUSUMRejects
#[test]
fn cusum_rejects() {
    let bad = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY];
    let is_invalid = |r: Result<Cusum, Error>| matches!(r, Err(Error::Invalid { .. }));
    for v in bad {
        assert!(is_invalid(Cusum::new(v, 1.0, 1.0)), "target {v}");
    }
    for v in bad.into_iter().chain([-1.0]) {
        assert!(is_invalid(Cusum::new(0.0, v, 1.0)), "k {v}");
    }
    for v in bad.into_iter().chain([0.0, -1.0]) {
        assert!(is_invalid(Cusum::new(0.0, 1.0, v)), "h {v}");
        assert!(
            is_invalid(Cusum::with_defaults(0.0, v)),
            "default sigma {v}"
        );
    }
    assert!(is_invalid(Cusum::with_defaults(f64::NAN, 1.0)));
    assert!(Cusum::new(0.0, 0.0, 1.0).is_ok());
    let c = Cusum::with_defaults(3.0, 2.0).unwrap();
    assert!(c.k == 1.0 && c.h == 10.0 && c.target == 3.0, "{c:?}");
}

// ports cusum_test.go: TestCUSUMSkipsNonFinite
#[test]
fn cusum_skips_non_finite() {
    let mut c = Cusum::new(0.0, 0.0, 1.0).unwrap();
    for x in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(c.add(x), Signal::None);
    }
    assert!(c.n() == 0 && c.skipped() == 3 && c.upper() == 0.0 && c.lower() == 0.0);
    c.add(5.0);
    c.reset();
    assert!(c.n() == 0 && c.skipped() == 0 && c.upper() == 0.0 && c.since() == 0 && c.h == 1.0);
}
