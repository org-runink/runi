// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! ports chart_test.go

use super::rel_err;
use crate::{Error, EwmaChart, Signal, two_sided};

// ports chart_test.go: TestSignalString
// Deviation: Go's Signal is an int and Signal(7) prints "Signal(7)"; the
// Rust enum has only its three values, so that case cannot be built.
#[test]
fn signal_string() {
    for (s, want) in [
        (Signal::None, "none"),
        (Signal::Up, "up"),
        (Signal::Down, "down"),
    ] {
        assert_eq!(s.to_string(), want);
    }
}

// ports chart_test.go: TestTwoSided
#[test]
fn two_sided_table() {
    use Signal::{Down, None, Up};
    for (up, down, h, want) in [
        (0.0, 0.0, 1.0, None),
        (1.0, 1.0, 1.0, None),
        (2.0, 0.0, 1.0, Up),
        (0.0, 2.0, 1.0, Down),
        (3.0, 2.0, 1.0, Up),
        (2.0, 3.0, 1.0, Down),
        (2.0, 2.0, 1.0, Up),
    ] {
        assert_eq!(two_sided(up, down, h), want, "two_sided({up}, {down}, {h})");
    }
}

// ports chart_test.go: TestEWMAChartKnownAnswer
#[test]
fn ewma_chart_known_answer() {
    let mut c = EwmaChart::new(10.0, 2.0, 0.5, 3.0).unwrap();
    assert!(c.limits() == (10.0, 10.0) && c.statistic() == 10.0);
    // t=1, x=14: z = 12; width 3, band 7..13.
    assert!(c.add(14.0) == Signal::None && c.statistic() == 12.0);
    let (lo, hi) = c.limits();
    assert!(
        rel_err(lo, 7.0) <= 1e-15 && rel_err(hi, 13.0) <= 1e-15,
        "{lo} {hi}"
    );
    // t=2, x=16: z = 14; hi 10 + 6·sqrt(0.3125).
    assert!(c.add(16.0) == Signal::Up && c.statistic() == 14.0);
    assert!(rel_err(c.limits().1, 10.0 + 6.0 * 0.3125f64.sqrt()) <= 1e-15);

    c.reset();
    // z = 7 is ON the lower limit 7, not outside; then z = 5.5 < 6.646.
    assert!(c.add(4.0) == Signal::None && c.statistic() == 7.0);
    assert!(c.add(4.0) == Signal::Down && c.statistic() == 5.5);
    assert_eq!(c.n(), 2);
}

// ports chart_test.go: TestEWMAChartLimitsConverge
#[test]
fn ewma_chart_limits_converge() {
    let mut c = EwmaChart::with_defaults(0.0, 1.0).unwrap();
    for i in 1..=400 {
        c.add(0.0);
        let want = 3.0 * (0.2 / 1.8 * (1.0 - 0.8f64.powi(2 * i))).sqrt();
        assert!(rel_err(c.limits().1, want) <= 1e-12, "t={i}");
    }
    assert!(rel_err(c.limits().1, 1.0) <= 1e-12);
    let tiny = 5e-324f64;
    assert_eq!(
        tiny * 0.64,
        tiny,
        "the subnormal no longer sticks: the cutoff test is moot"
    );
    for _ in 0..2000 {
        c.add(0.0);
    }
    assert_eq!(c.decay, 0.0, "decay after 2400 samples, want exactly 0");
}

// ports chart_test.go: TestEWMAChartShewhart
#[test]
fn ewma_chart_shewhart() {
    let mut c = EwmaChart::new(10.0, 2.0, 1.0, 3.0).unwrap();
    assert!(c.add(15.9) == Signal::None && c.statistic() == 15.9);
    assert_eq!(c.limits(), (4.0, 16.0));
    assert_eq!(c.add(16.1), Signal::Up);
}

// ports chart_test.go: TestEWMAChartRejects
#[test]
fn ewma_chart_rejects() {
    let bad = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY];
    let inv = |r: Result<EwmaChart, Error>| matches!(r, Err(Error::Invalid { .. }));
    for v in bad {
        assert!(inv(EwmaChart::new(v, 1.0, 0.2, 3.0)), "target {v}");
    }
    for v in bad.into_iter().chain([0.0, -1.0]) {
        assert!(inv(EwmaChart::new(0.0, v, 0.2, 3.0)), "sigma {v}");
        assert!(inv(EwmaChart::new(0.0, 1.0, 0.2, v)), "L {v}");
        assert!(inv(EwmaChart::with_defaults(0.0, v)), "default sigma {v}");
    }
    for v in bad.into_iter().chain([0.0, -0.5, 1.5]) {
        assert!(inv(EwmaChart::new(0.0, 1.0, v, 3.0)), "lambda {v}");
    }
    assert!(EwmaChart::new(0.0, 1.0, 1.0, 3.0).is_ok());
}

// ports chart_test.go: TestEWMAChartSkipsNonFinite
#[test]
fn ewma_chart_skips_non_finite() {
    let mut c = EwmaChart::with_defaults(5.0, 1.0).unwrap();
    for x in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(c.add(x), Signal::None);
    }
    assert!(c.n() == 0 && c.skipped() == 3 && c.statistic() == 5.0);
    c.add(5.0);
    c.reset();
    assert!(c.n() == 0 && c.skipped() == 0 && c.statistic() == 5.0);
    assert_eq!(c.limits(), (5.0, 5.0));
}
