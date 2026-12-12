// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::super::arma::{Arma, COLD_STEP, css_residuals, fit_arma, psi_weights, variance};
use super::super::linalg::ols_qr;
use super::super::optimize::nelder_mead;
use super::super::{Error, arma_forecast};

// ports numerics_test.go: TestOLSQRGuards
#[test]
fn ols_qr_guards() {
    // no regressors
    assert_eq!(ols_qr(&mut [], &[1.0, 2.0, 3.0], 3, 0), Ok(Vec::new()));
    // fewer rows than columns is singular
    assert_eq!(
        ols_qr(&mut [0.0; 6], &[1.0, 2.0], 2, 3),
        Err(Error::Singular)
    );
    // an all-zero column is singular
    let (n, p) = (4, 2);
    let mut x = vec![0.0; n * p];
    for i in 0..n {
        x[i * p + 1] = (i + 1) as f64;
    }
    assert_eq!(
        ols_qr(&mut x, &[1.0, 2.0, 3.0, 4.0], n, p),
        Err(Error::Singular)
    );
}

// ports numerics_test.go: TestOLSQRRecoversKnownCoefficients
#[test]
fn ols_qr_recovers_known_coefficients() {
    let (n, p) = (20, 3);
    let mut x = vec![0.0; n * p];
    let mut y = vec![0.0; n];
    for i in 0..n {
        let x1 = i as f64;
        let x2 = ((i * 7) % 5) as f64;
        x[i * p] = 1.0;
        x[i * p + 1] = x1;
        x[i * p + 2] = x2;
        y[i] = 3.0 + 2.0 * x1 - x2;
    }
    let beta = ols_qr(&mut x, &y, n, p).expect("olsQR");
    for (i, w) in [3.0, 2.0, -1.0].iter().enumerate() {
        assert!((beta[i] - w).abs() <= 1e-9, "beta[{i}] = {}", beta[i]);
    }
}

// ports numerics_test.go: TestOLSQRHandlesADuplicatedColumn
#[test]
fn ols_qr_handles_a_duplicated_column() {
    let (n, p) = (10, 2);
    let mut x = vec![0.0; n * p];
    let mut y = vec![0.0; n];
    for i in 0..n {
        let v = (i + 1) as f64;
        x[i * p] = v;
        x[i * p + 1] = v;
        y[i] = 2.0 * v;
    }
    match ols_qr(&mut x, &y, n, p) {
        Err(e) => assert_eq!(e, Error::Singular),
        Ok(beta) => assert!(beta.iter().all(|b| b.is_finite())),
    }
}

// ports numerics_test.go: TestNelderMeadEmptyStart
#[test]
fn nelder_mead_empty_start() {
    let mut called = false;
    let (got, v) = nelder_mead(
        |_| {
            called = true;
            42.0
        },
        &[],
        100,
        COLD_STEP,
    );
    assert!(got.is_empty());
    assert!(called && v == 42.0);
}

// ports numerics_test.go: TestNelderMeadBuildsASimplexFromZeroStart
#[test]
fn nelder_mead_builds_a_simplex_from_zero_start() {
    let f = |p: &[f64]| (p[0] - 1.0) * (p[0] - 1.0) + (p[1] + 2.0) * (p[1] + 2.0);
    let (got, v) = nelder_mead(f, &[0.0, 0.0], 2000, COLD_STEP);
    assert_eq!(got.len(), 2);
    assert!(
        (got[0] - 1.0).abs() <= 1e-3 && (got[1] + 2.0).abs() <= 1e-3,
        "{got:?}"
    );
    assert!(v <= 1e-6, "objective {v}");
}

// ports numerics_test.go: TestNelderMeadShrinksOnAHardSurface
#[test]
fn nelder_mead_shrinks_on_a_hard_surface() {
    let f = |p: &[f64]| {
        let (a, b) = (1.0 - p[0], p[1] - p[0] * p[0]);
        a * a + 100.0 * b * b
    };
    let (got, v) = nelder_mead(f, &[-1.2, 1.0], 4000, COLD_STEP);
    assert!(v.is_finite());
    assert!(v <= 1.0, "objective = {v} at {got:?}");
}

// ports numerics_test.go: TestVarianceOfTooFewPoints
#[test]
fn variance_of_too_few_points() {
    assert_eq!(variance(&[]), 0.0);
    assert_eq!(variance(&[5.0]), 0.0);
    let v = variance(&[2.0, 4.0, 4.0, 4.0, 5.0, 5.0, 7.0, 9.0]);
    assert!((v - 4.571428571).abs() <= 1e-6, "{v}");
}

// ports numerics_test.go: TestPsiWeights
#[test]
fn psi_weights_cases() {
    assert!(psi_weights(&Arma::default(), 0).is_empty());
    let ar = Arma {
        phi: vec![0.5],
        ..Arma::default()
    };
    let psi = psi_weights(&ar, 4);
    for (i, w) in [1.0, 0.5, 0.25, 0.125].iter().enumerate() {
        assert!((psi[i] - w).abs() <= 1e-12);
    }
    let ma = Arma {
        theta: vec![0.3],
        ..Arma::default()
    };
    let psi = psi_weights(&ma, 4);
    for (i, w) in [1.0, 0.3, 0.0, 0.0].iter().enumerate() {
        assert!((psi[i] - w).abs() <= 1e-12);
    }
}

// ports numerics_test.go: TestCSSResidualsWithMATerms
#[test]
fn css_residuals_with_ma_terms() {
    let y = [1.0, 2.0, 1.5, 2.5, 2.0, 3.0, 2.5, 3.5, 3.0, 4.0];
    let e = css_residuals(&y, &[0.5], &[0.4]);
    assert_eq!(e.len(), y.len() - 1);
    assert!(e.iter().all(|v| v.is_finite()));
}

// ports numerics_test.go: TestArmaForecastWithShortHistory
#[test]
fn arma_forecast_with_short_history() {
    let a = Arma {
        phi: vec![0.4, 0.2, 0.1],
        theta: vec![0.3, 0.2],
        sigma2: 1.0,
        resid: Vec::new(),
    };
    let out = arma_forecast(&[1.0], &a, 4);
    assert_eq!(out.len(), 4);
    assert!(out.iter().all(|v| v.is_finite()));
}

// ports numerics_test.go: TestFitARMARejectsNonFiniteInput
#[test]
fn fit_arma_rejects_non_finite_input() {
    let mut y: Vec<f64> = (0..40).map(|i| (i % 5) as f64).collect();
    y[17] = f64::NAN;
    if let Ok(a) = fit_arma(&y, 1, 1) {
        assert!(a.phi.iter().all(|v| !v.is_nan()));
        assert!(a.theta.iter().all(|v| !v.is_nan()));
    }
}

// ports numerics_test.go: TestNelderMeadOnADiscontinuousSurface
#[test]
fn nelder_mead_on_a_discontinuous_surface() {
    let f = |p: &[f64]| p.iter().map(|v| (v.abs() * 4.0).floor() / 4.0).sum::<f64>();
    let (got, v) = nelder_mead(f, &[3.7, -2.9], 3000, COLD_STEP);
    assert_eq!(got.len(), 2);
    assert!(got.iter().all(|p| p.is_finite()));
    assert!(v.is_finite());
    assert!(v <= f(&[3.7, -2.9]));
}

// ports numerics_test.go: TestNelderMeadOnAFlatSurface
#[test]
fn nelder_mead_on_a_flat_surface() {
    let (got, v) = nelder_mead(|_| 1.0, &[1.0, 2.0, 3.0], 500, COLD_STEP);
    assert!(got.len() == 3 && v == 1.0);
    assert!(got.iter().all(|p| !p.is_nan()));
}
