// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! ports ewma_test.go

use super::rel_err;
use crate::{Error, Ewma};

// ports ewma_test.go: TestEWMAKnownAnswer
#[test]
fn ewma_known_answer() {
    let mut e = Ewma::new(0.5).unwrap();
    assert!(e.value().is_nan());
    for (i, (x, want)) in [(10.0, 10.0), (20.0, 15.0), (40.0, 27.5), (27.5, 27.5)]
        .into_iter()
        .enumerate()
    {
        e.add(x);
        assert_eq!(e.value(), want, "step {i}");
    }
    assert!(e.n() == 4 && e.alpha() == 0.5);
}

// ports ewma_test.go: TestNewEWMAHalfLife
#[test]
fn ewma_half_life() {
    let e = Ewma::with_half_life(1.0).unwrap();
    assert!(rel_err(e.alpha(), 0.5) <= 1e-15, "{}", e.alpha());
    // After `samples` samples the first value's weight is one half.
    let mut e = Ewma::with_half_life(10.0).unwrap();
    e.add(1.0);
    for _ in 0..10 {
        e.add(0.0);
    }
    assert!(rel_err(e.value(), 0.5) <= 1e-12, "{}", e.value());
    // A very long half-life: the naive form rounds to 0; expm1 keeps it.
    let s = 1e17;
    let naive = 1.0 - 2f64.powf(-1.0 / s);
    assert_eq!(naive, 0.0, "the test no longer exercises the cancellation");
    let e = Ewma::with_half_life(s).unwrap();
    assert!(rel_err(e.alpha(), std::f64::consts::LN_2 / s) <= 1e-9);
}

// ports ewma_test.go: TestEWMARejects
#[test]
fn ewma_rejects() {
    for a in [
        0.0,
        -0.1,
        1.0000001,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ] {
        assert!(
            matches!(Ewma::new(a), Err(Error::Invalid { .. })),
            "alpha {a}"
        );
    }
    assert!(Ewma::new(1.0).is_ok());
    for s in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(
            matches!(Ewma::with_half_life(s), Err(Error::Invalid { .. })),
            "samples {s}"
        );
    }
}

// ports ewma_test.go: TestEWMASkipsNonFinite
#[test]
fn ewma_skips_non_finite() {
    let mut e = Ewma::new(0.5).unwrap();
    e.add(f64::NAN); // must not be taken as the initialising value
    e.add(4.0);
    e.add(f64::INFINITY);
    e.add(f64::NEG_INFINITY);
    assert!(e.value() == 4.0 && e.n() == 1 && e.skipped() == 3);
    e.reset();
    assert!(e.n() == 0 && e.skipped() == 0 && e.alpha() == 0.5 && e.value().is_nan());
}
