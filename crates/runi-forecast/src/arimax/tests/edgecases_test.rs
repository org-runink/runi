// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::super::diff::integrate;
use super::super::linalg::mean;
use super::super::{
    Error, Forecast, Model, acf, difference, fit, inv_norm_cdf, ljung_box, mae, mape, pacf, rmse,
    seasonal_difference, z_critical,
};
use super::ord;

fn y50() -> Vec<f64> {
    (0..50).map(|i| (i % 7) as f64 + 1.0).collect()
}

// ports edgecases_test.go: TestFitRejectsBadArguments
// The three "negative P/D/Q" rows cannot be written: Order is unsigned, so a
// negative order is a compile error rather than errOrder.
#[test]
fn fit_rejects_bad_arguments() {
    let y = y50();
    type Case<'a> = (
        &'a str,
        &'a [f64],
        &'a [f64],
        usize,
        super::super::Order,
        Error,
    );
    let cases: [Case<'_>; 2] = [
        (
            "series shorter than the order",
            &y[..4],
            &[],
            0,
            ord(1, 0, 1),
            Error::TooShort,
        ),
        (
            "exog rows do not match",
            &y,
            &[0.0; 10],
            1,
            ord(1, 0, 0),
            Error::ExogLen,
        ),
    ];
    for (name, yy, x, k, o, want) in cases {
        assert_eq!(fit(yy, x, k, o).err(), Some(want), "{name}");
    }
}

// ports edgecases_test.go: TestForecastGuards
#[test]
fn forecast_guards() {
    let x: Vec<f64> = (0..60).map(|i| (i % 5) as f64).collect();
    let y: Vec<f64> = (0..60)
        .map(|i| 1.0 + 2.0 * x[i] + (i % 3) as f64 * 0.1)
        .collect();
    let m = fit(&y, &x, 1, ord(1, 0, 0)).expect("Fit");
    // h<=0 returns nothing and no error
    assert_eq!(m.forecast(0, &[], 0.05), Ok(Forecast::default()));
    // missing future X is an error, not a guess
    assert_eq!(m.forecast(3, &[], 0.05), Err(Error::NoFutureX));
    assert_eq!(m.forecast(3, &[1.0, 2.0], 0.05), Err(Error::NoFutureX));
}

// ports edgecases_test.go: TestSeasonalDifference
#[test]
fn seasonal_difference_cases() {
    let y = [1.0, 2.0, 3.0, 10.0, 12.0, 14.0, 20.0, 23.0];
    let got = seasonal_difference(&y, 3).expect("some");
    let want = [9.0, 10.0, 11.0, 10.0, 11.0];
    assert_eq!(got.len(), want.len());
    for i in 0..want.len() {
        assert!((got[i] - want[i]).abs() <= 1e-12);
    }
    let seasonal: Vec<f64> = (0..24).map(|i| (i % 12) as f64).collect();
    for v in seasonal_difference(&seasonal, 12).expect("some") {
        assert!(v.abs() <= 1e-12);
    }
    // m=-1 has no unsigned form; m=0, m=n and m>n remain.
    for (m, n) in [(0usize, 5usize), (5, 5), (9, 5)] {
        assert_eq!(seasonal_difference(&vec![0.0; n], m), None, "len {n} m={m}");
    }
}

// ports edgecases_test.go: TestDifferenceRunsOut
#[test]
fn difference_runs_out() {
    assert_eq!(difference(&[1.0, 2.0, 3.0], 5), None);
    assert_eq!(difference(&[], 1), None);
    assert_eq!(difference(&[1.0, 2.0, 3.0], 0).map(|v| v.len()), Some(3));
}

// ports edgecases_test.go: TestIntegrateRejectsShortTail
#[test]
fn integrate_rejects_short_tail() {
    assert_eq!(integrate(&[1.0, 2.0], &[5.0], 2), None);
}

// ports edgecases_test.go: TestMetricsOnEmptyAndMismatched
#[test]
fn metrics_on_empty_and_mismatched() {
    assert!(mae(&[], &[]).is_nan());
    assert!(rmse(&[], &[]).is_nan());
    let (v, s) = mape(&[], &[]);
    assert!(v.is_nan() && s == 0);
    assert_eq!(mae(&[1.0, 2.0, 3.0], &[1.0]), 0.0);
}

// ports edgecases_test.go: TestMAPESkipsZeroActuals
#[test]
fn mape_skips_zero_actuals() {
    let (pct, skipped) = mape(&[0.0, 100.0, 0.0, 200.0], &[5.0, 110.0, 7.0, 180.0]);
    assert_eq!(skipped, 2);
    let want = 100.0 * (0.1 + 0.1) / 2.0;
    assert!((pct - want).abs() <= 1e-9, "MAPE = {pct}; want {want}");
    let (pct, skipped) = mape(&[0.0, 0.0], &[1.0, 2.0]);
    assert!(pct.is_nan() && skipped == 2);
}

// ports edgecases_test.go: TestACFGuards
// The negative-maxLag row has no unsigned form.
#[test]
fn acf_guards() {
    assert!(acf(&[], 5).is_empty());
    let y = [1.0, 2.0, 3.0, 4.0, 5.0];
    assert_eq!(acf(&y, 99).len(), y.len());
    let flat = acf(&[3.0, 3.0, 3.0, 3.0], 2);
    assert!(!flat.is_empty() && flat[0] == 1.0, "{flat:?}");
}

// ports edgecases_test.go: TestPACFGuards
#[test]
fn pacf_guards() {
    assert!(pacf(&[], 3).is_empty());
    assert_eq!(pacf(&[1.0, 2.0, 3.0, 4.0], 0), vec![1.0]);
}

// ports edgecases_test.go: TestLjungBoxGuards
#[test]
fn ljung_box_guards() {
    assert_eq!(ljung_box(&[], 5, 2), (0.0, 0));
    assert_eq!(ljung_box(&[1.0, 2.0, 3.0], 0, 0), (0.0, 0));
    let resid: Vec<f64> = (0..40).map(|i| (i % 5) as f64 - 2.0).collect();
    assert_eq!(ljung_box(&resid, 2, 10).1, 1);
}

// ports edgecases_test.go: TestZCriticalFallsBackOnBadAlpha
#[test]
fn z_critical_falls_back_on_bad_alpha() {
    let want = z_critical(0.05);
    for bad in [0.0, 1.0, -0.5, 1.5, f64::NAN] {
        let got = z_critical(bad);
        assert!((got - want).abs() <= 1e-12, "zCritical({bad}) = {got}");
    }
}

// ports edgecases_test.go: TestZCriticalKnownValues
#[test]
fn z_critical_known_values() {
    for (alpha, want) in [(0.05, 1.959964), (0.01, 2.575829), (0.10, 1.644854)] {
        let got = z_critical(alpha);
        assert!((got - want).abs() <= 1e-5, "zCritical({alpha}) = {got}");
    }
}

// ports edgecases_test.go: TestInvNormCDFTails
#[test]
fn inv_norm_cdf_tails() {
    assert!((inv_norm_cdf(0.001) - (-3.090232)).abs() <= 1e-4);
    assert!((inv_norm_cdf(0.999) - 3.090232).abs() <= 1e-4);
    for p in [0.001, 0.02, 0.2, 0.5, 0.8, 0.98, 0.999] {
        let (l, r) = (inv_norm_cdf(p), inv_norm_cdf(1.0 - p));
        assert!((l + r).abs() <= 1e-6, "not symmetric at p={p}: {l} vs {r}");
    }
}

// ports edgecases_test.go: TestFitARMARejectsNegativeOrders
// Not expressible: fitARMA's p and q are usize, so the guard is the type.
#[test]
fn fit_arma_rejects_negative_orders() {
    let o = ord(0, 0, 0);
    let _: (usize, usize, usize) = (o.p, o.d, o.q);
}

// ports edgecases_test.go: TestMeanOfEmpty
#[test]
fn mean_of_empty() {
    assert_eq!(mean(&[]), 0.0);
}

// ports edgecases_test.go: TestFitWhiteNoiseOrderZero
#[test]
fn fit_white_noise_order_zero() {
    let y: Vec<f64> = (0..60).map(|i| (i % 11) as f64 - 5.0).collect();
    let m = fit(&y, &[], 0, ord(0, 0, 0)).expect("Fit");
    assert!(m.ar.is_empty() && m.ma.is_empty());
    let f = m.forecast(3, &[], 0.05).expect("Forecast");
    for i in 0..3 {
        assert!(f.lo[i] <= f.point[i] && f.point[i] <= f.hi[i], "step {i}");
    }
}

// ports edgecases_test.go: TestArgumentErrorsWrapErrInvalid
#[test]
fn argument_errors_wrap_err_invalid() {
    for e in [Error::TooShort, Error::ExogLen, Error::NoFutureX] {
        assert!(e.is_invalid(), "{e} does not wrap ErrInvalid");
    }
    assert!(!Error::NotFitted.is_invalid());
    assert_eq!(
        Error::TooShort.to_string(),
        "arimax: series too short for the requested order"
    );
}

// ports edgecases_test.go: TestForecastOnUnfittedModel
#[test]
fn forecast_on_unfitted_model() {
    let zero = Model::default();
    for h in [0, 3] {
        assert_eq!(zero.forecast(h, &[], 0.05), Err(Error::NotFitted));
    }
    let lit = Model {
        order: ord(1, 0, 0),
        ar: vec![0.5],
        sigma2: 1.0,
        ..Model::default()
    };
    assert_eq!(lit.forecast(3, &[], 0.05), Err(Error::NotFitted));
    // A nil *Model has no Rust analogue: a reference cannot be null.
}
