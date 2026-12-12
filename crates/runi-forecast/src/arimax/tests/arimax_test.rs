// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::super::diff::integrate;
use super::super::linalg::ols_qr;
use super::super::{Error, acf, difference, fit, ljung_box, mae, mape, pacf, rmse, z_critical};
use super::{Lcg, close_to, ord};

// ports arimax_test.go: TestOLSRecoversKnownCoefficients
#[test]
fn ols_recovers_known_coefficients() {
    let (n, k) = (40, 2);
    let cols = k + 1;
    let mut design = vec![0.0; n * cols];
    let mut y = vec![0.0; n];
    for i in 0..n {
        let x1 = i as f64;
        let x2 = (i % 7) as f64 * 2.0;
        design[i * cols] = 1.0;
        design[i * cols + 1] = x1;
        design[i * cols + 2] = x2;
        y[i] = 2.0 + 3.0 * x1 - 1.5 * x2;
    }
    let b = ols_qr(&mut design, &y, n, cols).expect("olsQR");
    close_to(b[0], 2.0, 1e-8, "intercept");
    close_to(b[1], 3.0, 1e-8, "beta1");
    close_to(b[2], -1.5, 1e-8, "beta2");
}

// ports arimax_test.go: TestOLSRejectsRankDeficient
#[test]
fn ols_rejects_rank_deficient() {
    let (n, cols) = (10, 2);
    let mut design = vec![1.0; n * cols];
    let y: Vec<f64> = (0..n).map(|i| i as f64).collect();
    assert!(ols_qr(&mut design, &y, n, cols).is_err());
}

// ports arimax_test.go: TestDifferenceIntegrateRoundTrip
#[test]
fn difference_integrate_round_trip() {
    let y = [3.0, 7.0, 2.0, 9.0, 14.0, 6.0, 11.0, 5.0, 13.0, 8.0];
    for d in 1..=3 {
        let dy = difference(&y, d).expect("diff");
        const FUTURE: usize = 4;
        let split = dy.len() - FUTURE;
        let tail = &y[split..split + d];
        let got = integrate(&dy[split..], tail, d).expect("integrate returned None");
        for (i, g) in got.iter().enumerate() {
            close_to(*g, y[split + d + i], 1e-9, "round trip");
        }
    }
}

// ports arimax_test.go: TestACFPACFOnAR1
#[test]
fn acf_pacf_on_ar1() {
    let mut g = Lcg(42);
    let n = 4000;
    let mut y = vec![0.0; n];
    for i in 1..n {
        y[i] = 0.7 * y[i - 1] + g.next();
    }
    let a = acf(&y, 3);
    close_to(a[0], 1.0, 1e-12, "acf[0]");
    close_to(a[1], 0.7, 0.06, "acf[1] ~ phi");
    close_to(a[2], 0.49, 0.08, "acf[2] ~ phi^2");
    let p = pacf(&y, 4);
    close_to(p[1], 0.7, 0.06, "pacf[1] ~ phi");
    assert!(p[2].abs() <= 0.08, "pacf[2] should be ~0, got {}", p[2]);
}

// ports arimax_test.go: TestFitRecoversExogenousBeta
#[test]
fn fit_recovers_exogenous_beta() {
    let mut g = Lcg(7);
    let n = 600;
    let mut x = vec![0.0; n];
    let mut y = vec![0.0; n];
    let mut e = 0.0;
    for i in 0..n {
        x[i] = (i as f64 / 9.0).sin() * 10.0;
        e = 0.6 * e + g.next();
        y[i] = 5.0 + 2.5 * x[i] + e;
    }
    let m = fit(&y, &x, 1, ord(1, 0, 0)).expect("Fit");
    close_to(m.beta[0], 2.5, 0.05, "beta");
    close_to(m.intercept, 5.0, 0.3, "intercept");
    close_to(m.ar[0], 0.6, 0.12, "AR(1)");
}

// ports arimax_test.go: TestForecastRequiresFutureExogenous
#[test]
fn forecast_requires_future_exogenous() {
    let mut g = Lcg(11);
    let n = 200;
    let x: Vec<f64> = (0..n).map(|i| (i % 13) as f64).collect();
    let y: Vec<f64> = x.iter().map(|v| 1.0 + 0.5 * v + g.next()).collect();
    let m = fit(&y, &x, 1, ord(1, 0, 0)).expect("Fit");
    assert_eq!(m.forecast(5, &[], 0.05), Err(Error::NoFutureX));
    assert_eq!(m.forecast(5, &[0.0; 3], 0.05), Err(Error::NoFutureX));
    let f = m.forecast(5, &[0.0; 5], 0.05).expect("Forecast");
    assert_eq!((f.point.len(), f.lo.len(), f.hi.len()), (5, 5, 5));
}

// ports arimax_test.go: TestPredictionIntervalsWidenWithHorizon
#[test]
fn prediction_intervals_widen_with_horizon() {
    let mut g = Lcg(3);
    let n = 400;
    let mut y = vec![0.0; n];
    for i in 1..n {
        y[i] = 0.5 * y[i - 1] + g.next();
    }
    let m = fit(&y, &[], 0, ord(1, 0, 0)).expect("Fit");
    let f = m.forecast(10, &[], 0.05).expect("Forecast");
    let mut prev = f.hi[0] - f.lo[0];
    assert!(prev > 0.0, "interval at h=1 is not positive: {prev}");
    for i in 1..10 {
        let w = f.hi[i] - f.lo[i];
        assert!(w >= prev - 1e-12, "interval narrowed at h={}", i + 1);
        prev = w;
    }
}

// ports arimax_test.go: TestMAPESkipsZerosAndReportsThem
#[test]
fn mape_skips_zeros_and_reports_them() {
    let (pct, skipped) = mape(&[10.0, 0.0, 20.0, 0.0], &[11.0, 5.0, 18.0, 1.0]);
    assert_eq!(skipped, 2);
    close_to(pct, 10.0, 1e-9, "mape");
}

// ports arimax_test.go: TestMetrics
#[test]
fn metrics() {
    let a = [1.0, 2.0, 3.0];
    let p = [2.0, 2.0, 5.0];
    close_to(mae(&a, &p), 1.0, 1e-12, "mae");
    close_to(rmse(&a, &p), (5.0f64 / 3.0).sqrt(), 1e-12, "rmse");
}

// ports arimax_test.go: TestZCritical
#[test]
fn z_critical_values() {
    close_to(z_critical(0.05), 1.959964, 1e-5, "z 95%");
    close_to(z_critical(0.01), 2.575829, 1e-5, "z 99%");
}

// ports arimax_test.go: TestLjungBoxFlagsStructure
#[test]
fn ljung_box_flags_structure() {
    let mut g = Lcg(5);
    let n = 500;
    let white: Vec<f64> = (0..n).map(|_| g.next()).collect();
    let (qw, _) = ljung_box(&white, 10, 0);
    let mut corr = vec![0.0; n];
    for i in 1..n {
        corr[i] = 0.8 * corr[i - 1] + g.next();
    }
    let (qc, _) = ljung_box(&corr, 10, 0);
    assert!(qc > qw, "white {qw:.2}, correlated {qc:.2}");
}

// ports arimax_test.go: TestFitRejectsShortSeries
#[test]
fn fit_rejects_short_series() {
    assert!(fit(&[1.0, 2.0, 3.0], &[], 0, ord(2, 0, 2)).is_err());
}
