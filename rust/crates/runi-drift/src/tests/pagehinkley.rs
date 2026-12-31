// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! ports pagehinkley_test.go

use crate::{Error, PageHinkley, Signal};

// ports pagehinkley_test.go: TestPageHinkleyKnownAnswer
#[test]
fn page_hinkley_known_answer() {
    let mut p = PageHinkley::new(0.5, 2.0).unwrap();
    use Signal::{Down, None, Up};
    for (i, (x, up, down, want)) in [
        (1.0, 0.0, 0.0, None),
        (3.0, 0.5, 0.0, None),
        (5.0, 2.0, 0.0, None), // at λ is not over λ
        (7.0, 4.5, 0.0, Up),
        (0.0, 0.8, 2.7, Down),
    ]
    .into_iter()
    .enumerate()
    {
        let got = p.add(x);
        let (u, d) = p.statistic();
        assert!(
            got == want && (u - up).abs() <= 1e-12 && (d - down).abs() <= 1e-12,
            "step {i} x={x}: {got} ({u}, {d})"
        );
    }
    assert_eq!(p.n(), 5);
}

// ports pagehinkley_test.go: TestPageHinkleyRejects
#[test]
fn page_hinkley_rejects() {
    let bad = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0];
    for v in bad {
        assert!(
            matches!(PageHinkley::new(v, 1.0), Err(Error::Invalid { .. })),
            "delta {v}"
        );
    }
    for v in bad.into_iter().chain([0.0]) {
        assert!(
            matches!(PageHinkley::new(0.0, v), Err(Error::Invalid { .. })),
            "lambda {v}"
        );
    }
    assert!(PageHinkley::new(0.0, 1.0).is_ok());
}

// ports pagehinkley_test.go: TestPageHinkleySkipsNonFinite
#[test]
fn page_hinkley_skips_non_finite() {
    let mut p = PageHinkley::new(0.0, 1.0).unwrap();
    for x in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(p.add(x), Signal::None);
    }
    assert!(p.n() == 0 && p.skipped() == 3);
    p.add(1.0);
    p.add(9.0);
    p.reset();
    let (u, d) = p.statistic();
    assert!(p.n() == 0 && p.skipped() == 0 && u == 0.0 && d == 0.0 && p.lambda == 1.0);
}
