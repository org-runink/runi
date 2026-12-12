// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::super::acf::levinson;
use super::super::gls::gls_step;
use super::super::linalg::ols_qr;
use super::super::{Error, fit};
use super::{Lcg, ord};

// ports coverage_test.go: TestLevinsonVarianceCollapse
#[test]
fn levinson_variance_collapse() {
    let got = levinson(&[1.0; 5], 4);
    assert_eq!((got[0], got[1]), (1.0, 1.0));
    for (k, v) in got.iter().enumerate().skip(2) {
        assert_eq!(*v, 0.0, "lag {k}: the recursion should have stopped");
    }
    let got = levinson(&[1.0, -1.0, 1.0, -1.0], 3);
    assert!(got[2] == 0.0 && got[3] == 0.0, "negative collapse: {got:?}");
}

// ports coverage_test.go: TestLevinsonMaxLagZero
#[test]
fn levinson_max_lag_zero() {
    assert_eq!(levinson(&[1.0], 0), vec![1.0]);
}

// ports coverage_test.go: TestFitARMAStageTooShort
#[test]
fn fit_arma_stage_too_short() {
    let y: Vec<f64> = (0..14).map(|i| (i as f64).sin() + i as f64).collect();
    assert_eq!(fit(&y, &[], 0, ord(5, 3, 5)).err(), Some(Error::TooShort));
}

// ports coverage_test.go: TestOLSQRZeroColumn
#[test]
fn ols_qr_zero_column() {
    const N: usize = 6;
    const P: usize = 3;
    let mut x = vec![0.0; N * P];
    let mut b = vec![0.0; N];
    for i in 0..N {
        x[i * P] = 1.0;
        x[i * P + 2] = i as f64;
        b[i] = i as f64 * 2.0;
    }
    assert_eq!(ols_qr(&mut x, &b, N, P), Err(Error::Singular));
}

// ports coverage_test.go: TestOLSQRUnderflowingColumn
#[test]
fn ols_qr_underflowing_column() {
    const N: usize = 6;
    const P: usize = 3;
    let mut x = vec![0.0; N * P];
    let mut b = vec![0.0; N];
    for i in 0..N {
        x[i * P] = 1e-160;
        x[i * P + 1] = 1.0;
        x[i * P + 2] = i as f64;
        b[i] = i as f64;
    }
    if let Ok(sol) = ols_qr(&mut x, &b, N, P) {
        for (i, v) in sol.iter().enumerate() {
            assert!(v.is_finite(), "coefficient {i} = {v}");
        }
    }
}

// ports coverage_test.go: TestFitSeriesTooShortForDifferencing
#[test]
fn fit_series_too_short_for_differencing() {
    assert_eq!(
        fit(&[1.0, 2.0, 3.0, 4.0], &[], 0, ord(0, 5, 0)).err(),
        Some(Error::TooShort)
    );
}

// ports coverage_test.go: TestGLSStepRefusesAnOverDeterminedWhitenedDesign
#[test]
fn gls_step_refuses_an_over_determined_whitened_design() {
    const N: usize = 6;
    const K: usize = 4;
    let cols = K + 1;
    let mut y = vec![0.0; N];
    let mut x = vec![0.0; N * K];
    let mut g = Lcg(4242);
    for i in 0..N {
        for j in 0..K {
            x[i * K + j] = g.next();
        }
        y[i] = 1.0 + i as f64 + g.next();
    }
    let mut design = vec![0.0; N * cols];
    for i in 0..N {
        design[i * cols] = 1.0;
        for j in 0..K {
            design[i * cols + 1 + j] = x[i * K + j];
        }
    }
    assert_eq!(
        gls_step(&y, &design, N, cols, 0, 0, &[0.5], &[0.2]),
        Err(Error::TooShort)
    );
    let m = fit(&y, &x, K, ord(1, 0, 1)).expect("Fit");
    let mut scratch = design.clone();
    let want = ols_qr(&mut scratch, &y, N, cols).expect("olsQR");
    let mut got = vec![m.intercept];
    got.extend_from_slice(&m.beta);
    for i in 0..want.len() {
        assert_eq!(got[i].to_bits(), want[i].to_bits(), "coefficient {i}");
    }
}
