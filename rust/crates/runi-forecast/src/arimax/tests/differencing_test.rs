// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::super::arma::fit_arma;
use super::super::{Error, fit};
use super::ord;

// ports differencing_test.go: TestFitAndForecastWithFirstDifferencing
#[test]
fn fit_and_forecast_with_first_differencing() {
    let n = 120;
    let y: Vec<f64> = (0..n)
        .map(|i| 10.0 + 0.5 * i as f64 + (i as f64 / 3.0).sin())
        .collect();
    let m = fit(&y, &[], 0, ord(1, 1, 0)).expect("Fit(d=1)");
    let h = 8;
    let f = m.forecast(h, &[], 0.05).expect("Forecast");
    assert_eq!(f.point.len(), h);
    for i in 0..h {
        assert!(f.point[i].is_finite(), "point[{i}] = {}", f.point[i]);
        assert!(f.lo[i] <= f.point[i] && f.point[i] <= f.hi[i], "step {i}");
    }
    assert!(
        f.point[h - 1] > f.point[0],
        "d=1 forecast did not continue the trend"
    );
    let slope = (f.point[h - 1] - f.point[0]) / (h - 1) as f64;
    assert!((slope - 0.5).abs() <= 0.35, "implied slope {slope}");
    assert!(
        f.hi[h - 1] - f.lo[h - 1] > f.hi[0] - f.lo[0],
        "interval did not widen"
    );
}

// ports differencing_test.go: TestForecastWithSecondDifferencing
#[test]
fn forecast_with_second_differencing() {
    let n = 140;
    let y: Vec<f64> = (0..n)
        .map(|i| {
            let x = i as f64;
            5.0 + 0.3 * x + 0.02 * x * x
        })
        .collect();
    let m = fit(&y, &[], 0, ord(1, 2, 0)).expect("Fit(d=2)");
    let p = m.forecast(5, &[], 0.05).expect("Forecast").point;
    for (i, v) in p.iter().enumerate() {
        assert!(v.is_finite(), "point[{i}] = {v}");
    }
    let (g1, g4) = (p[1] - p[0], p[4] - p[3]);
    assert!(g4 > g1, "not accelerating: {g1} then {g4}");
    let nf = n as f64;
    let want = 5.0 + 0.3 * nf + 0.02 * nf * nf;
    let rel = (p[0] - want).abs() / want.abs();
    assert!(rel <= 0.05, "first d=2 forecast {} vs {want}", p[0]);
}

// ports differencing_test.go: TestFitWithDifferencingAndExogenous
#[test]
fn fit_with_differencing_and_exogenous() {
    let n = 120;
    let x: Vec<f64> = (0..n).map(|i| (i % 6) as f64 * 1.5).collect();
    let y: Vec<f64> = (0..n).map(|i| 4.0 + 0.4 * i as f64 + 2.0 * x[i]).collect();
    let m = fit(&y, &x, 1, ord(1, 1, 1)).expect("Fit");
    let h = 6;
    let xf: Vec<f64> = (0..h).map(|i| ((n + i) % 6) as f64 * 1.5).collect();
    let f = m.forecast(h, &xf, 0.05).expect("Forecast");
    for i in 0..h {
        assert!(
            !f.point[i].is_nan() && f.lo[i] <= f.point[i] && f.point[i] <= f.hi[i],
            "step {i}"
        );
    }
}

// ports differencing_test.go: TestFitSurfacesASingularDesign
#[test]
fn fit_surfaces_a_singular_design() {
    let n = 60;
    let x = vec![1.0; n];
    let y: Vec<f64> = (0..n).map(|i| (i % 5) as f64).collect();
    match fit(&y, &x, 1, ord(1, 0, 0)) {
        Err(e) => assert_eq!(e, Error::Singular),
        Ok(m) => {
            for (i, b) in m.beta.iter().enumerate() {
                assert!(b.is_finite(), "Beta[{i}] = {b}");
            }
        }
    }
}

// ports differencing_test.go: TestFitARMARejectsTooShortASeries
#[test]
fn fit_arma_rejects_too_short_a_series() {
    assert_eq!(
        fit_arma(&[1.0, 2.0, 3.0], 2, 1).err(),
        Some(Error::TooShort)
    );
}

// ports differencing_test.go: TestFitARMAWithNoTermsIsPlainResiduals
#[test]
fn fit_arma_with_no_terms_is_plain_residuals() {
    let y = [1.0, -1.0, 2.0, -2.0, 1.5, -1.5, 0.5, -0.5, 1.0, -1.0];
    let a = fit_arma(&y, 0, 0).expect("fitARMA(0,0)");
    assert!(a.phi.is_empty() && a.theta.is_empty());
    assert!(a.sigma2 > 0.0);
}
