// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Ported on the same `rand.NewPCG` seeds through [`GoRand`], which reproduces
//! Go's stream bit for bit, so each property runs on its original data.

use crate::gorand::GoRand;

use super::super::arma::{Arma, fit_arma, sum_squares};
use super::super::gls::{FitState, regress_errors};
use super::super::linalg::ols_qr;
use super::super::{Order, acf, difference, fit, mae, mape, pacf, rmse};
use super::ord;

// ports property_test.go: TestPropertyDifferenceShortensByExactlyD
#[test]
fn property_difference_shortens_by_exactly_d() {
    let mut r = GoRand::new(201, 202);
    for _ in 0..5000 {
        let n = r.int_n(60);
        let d = r.int_n(5);
        let y: Vec<f64> = (0..n).map(|_| r.norm_float64()).collect();
        let got = difference(&y, d).map_or(0, |v| v.len());
        assert_eq!(got, n.saturating_sub(d), "n={n} d={d}");
    }
}

// ports property_test.go: TestPropertyDifferencingAPolynomialLeavesAConstant
#[test]
fn property_differencing_a_polynomial_leaves_a_constant() {
    for d in 1..=3 {
        let y: Vec<f64> = (0..40).map(|j| (j as f64).powi(d as i32)).collect();
        let got = difference(&y, d).expect("nothing left");
        let first = got[0];
        for (j, v) in got.iter().enumerate() {
            assert!(
                (v - first).abs() <= 1e-6 * (1.0 + first.abs()),
                "d={d}: {v} at {j}"
            );
        }
    }
}

// ports property_test.go: TestPropertyACFIsBoundedAndStartsAtOne
#[test]
fn property_acf_is_bounded_and_starts_at_one() {
    let mut r = GoRand::new(203, 204);
    for _ in 0..3000 {
        let n = 4 + r.int_n(200);
        let y: Vec<f64> = (0..n).map(|_| r.norm_float64()).collect();
        let max_lag = 1 + r.int_n(n - 2);
        let got = acf(&y, max_lag);
        assert_eq!(got.len(), max_lag + 1);
        assert!((got[0] - 1.0).abs() <= 1e-12);
        for (lag, v) in got.iter().enumerate() {
            assert!(
                !v.is_nan() && (-1.0000001..=1.0000001).contains(v),
                "n={n}: ACF[{lag}] = {v}"
            );
        }
    }
}

// ports property_test.go: TestPropertyPACFIsBounded
#[test]
fn property_pacf_is_bounded() {
    let mut r = GoRand::new(205, 206);
    for _ in 0..3000 {
        let n = 8 + r.int_n(200);
        let phi = -0.9 + 1.8 * r.float64();
        let mut y = vec![0.0; n];
        for j in 0..n {
            y[j] = if j == 0 {
                r.norm_float64()
            } else {
                phi * y[j - 1] + r.norm_float64()
            };
        }
        let max_lag = 1 + r.int_n(10);
        for (lag, v) in pacf(&y, max_lag).iter().enumerate() {
            assert!(
                !v.is_nan() && (-1.0000001..=1.0000001).contains(v),
                "n={n} phi={phi:.2}: PACF[{lag}] = {v}"
            );
        }
    }
}

// ports property_test.go: TestPropertyForecastsAreWellFormed
#[test]
fn property_forecasts_are_well_formed() {
    let mut r = GoRand::new(207, 208);
    for _ in 0..1000 {
        let n = 40 + r.int_n(200);
        let mut y = vec![0.0; n];
        for j in 0..n {
            y[j] = if j == 0 {
                r.norm_float64()
            } else {
                0.6 * y[j - 1] + r.norm_float64() + 0.02 * j as f64
            };
        }
        let o = Order {
            p: r.int_n(3),
            d: r.int_n(2),
            q: r.int_n(3),
        };
        let Ok(m) = fit(&y, &[], 0, o) else {
            continue;
        };
        let h = 1 + r.int_n(20);
        let Ok(f) = m.forecast(h, &[], 0.05) else {
            continue;
        };
        assert_eq!((f.point.len(), f.lo.len(), f.hi.len()), (h, h, h));
        for j in 0..h {
            assert!(
                !f.point[j].is_nan() && !f.lo[j].is_nan() && !f.hi[j].is_nan(),
                "{o:?}: NaN at {j}"
            );
            assert!(
                f.lo[j] <= f.point[j] && f.point[j] <= f.hi[j],
                "{o:?} horizon {j}"
            );
        }
        let Ok(f99) = m.forecast(h, &[], 0.01) else {
            continue;
        };
        for j in 0..h {
            assert!(
                f99.lo[j] <= f.lo[j] + 1e-9 && f99.hi[j] >= f.hi[j] - 1e-9,
                "{o:?} horizon {j}: 99% band inside 95%"
            );
        }
    }
}

// ports property_test.go: TestPropertyFitRecoversAnExactSlope
#[test]
fn property_fit_recovers_an_exact_slope() {
    let mut r = GoRand::new(209, 210);
    for _ in 0..500 {
        let n = 60 + r.int_n(100);
        let beta = -5.0 + 10.0 * r.float64();
        let intercept = -3.0 + 6.0 * r.float64();
        let mut x = vec![0.0; n];
        let mut y = vec![0.0; n];
        for j in 0..n {
            x[j] = r.norm_float64() * 3.0;
            y[j] = intercept + beta * x[j];
        }
        let m = fit(&y, &x, 1, Order::default()).expect("fit");
        assert_eq!(m.beta.len(), 1);
        assert!((m.beta[0] - beta).abs() <= 1e-6 * (1.0 + beta.abs()));
        assert!((m.intercept - intercept).abs() <= 1e-6 * (1.0 + intercept.abs()));
    }
}

// ports property_test.go: TestPropertyMetricsMatchTheirDefinitions
#[test]
fn property_metrics_match_their_definitions() {
    let mut r = GoRand::new(211, 212);
    for _ in 0..3000 {
        let n = 1 + r.int_n(50);
        let mut a = vec![0.0; n];
        let mut p = vec![0.0; n];
        let mut zeros = 0;
        for j in 0..n {
            if r.int_n(6) == 0 {
                a[j] = 0.0;
                zeros += 1;
            } else {
                a[j] = r.norm_float64() * 10.0;
            }
            p[j] = a[j] + r.norm_float64();
        }
        let (mut sum_abs, mut sum_sq) = (0.0, 0.0);
        for j in 0..n {
            let d = a[j] - p[j];
            sum_abs += d.abs();
            sum_sq += d * d;
        }
        assert!((mae(&a, &p) - sum_abs / n as f64).abs() <= 1e-9);
        assert!((rmse(&a, &p) - (sum_sq / n as f64).sqrt()).abs() <= 1e-9);
        let (pct, skipped) = mape(&a, &p);
        assert_eq!(skipped, zeros);
        assert!(!(skipped < n && pct.is_nan()));
        assert!(rmse(&a, &p) >= mae(&a, &p) - 1e-9);
    }
}

fn level_design(x: &[f64], n: usize, k: usize) -> Vec<f64> {
    let cols = k + 1;
    let mut design = vec![0.0; n * cols];
    for i in 0..n {
        design[i * cols] = 1.0;
        for j in 0..k {
            design[i * cols + 1 + j] = x[i * k + j];
        }
    }
    design
}

/// stagedFitCSS from property_test.go: one OLS solve, one ARMA fit.
fn staged_fit_css(y: &[f64], x: &[f64], n: usize, k: usize, o: Order) -> Option<f64> {
    let mut design = level_design(x, n, k);
    let coef = ols_qr(&mut design, y, n, k + 1).ok()?;
    let e = regress_errors(y, x, n, k, &coef);
    let a = fit_arma(&difference(&e, o.d).unwrap_or_default(), o.p, o.q).ok()?;
    Some(sum_squares(&a.resid))
}

fn random_exog_series(r: &mut GoRand) -> (Vec<f64>, Vec<f64>, usize, usize) {
    let n = 40 + r.int_n(200);
    let k = r.int_n(3);
    let x: Vec<f64> = (0..n * k).map(|_| r.norm_float64()).collect();
    let mut y = vec![0.0; n];
    let mut nt = 0.0;
    for j in 0..n {
        nt = 0.7 * nt + r.norm_float64();
        y[j] = 0.5 + nt + 0.03 * j as f64;
        for c in 0..k {
            y[j] += (c + 1) as f64 * x[j * k + c];
        }
    }
    (y, x, n, k)
}

// ports property_test.go: TestPropertyRefineNeverRaisesTheConditionalSumOfSquares
#[test]
fn property_refine_never_raises_the_conditional_sum_of_squares() {
    let mut r = GoRand::new(901, 902);
    let mut cases = 0;
    for _ in 0..400 {
        let (y, x, n, k) = random_exog_series(&mut r);
        let o = Order {
            p: r.int_n(3),
            d: r.int_n(2),
            q: r.int_n(3),
        };
        let Ok(m) = fit(&y, &x, k, o) else {
            continue;
        };
        let Some(staged) = staged_fit_css(&y, &x, n, k, o) else {
            continue;
        };
        let got = sum_squares(&m.residuals);
        cases += 1;
        let rise = (got - staged) / (staged + 1e-300);
        assert!(
            rise <= 1e-9,
            "{o:?} n={n} k={k}: CSS rose from {staged:.10} to {got:.10}"
        );
    }
    assert!(cases >= 200, "only {cases} cases fitted");
}

// ports property_test.go: TestPropertyRefinePreservesAnExactFit
#[test]
fn property_refine_preserves_an_exact_fit() {
    let mut r = GoRand::new(213, 214);
    let orders = [ord(1, 0, 0), ord(0, 0, 1), ord(1, 0, 1), ord(2, 0, 1)];
    for _ in 0..200 {
        let n = 60 + r.int_n(100);
        let beta = -5.0 + 10.0 * r.float64();
        let intercept = -3.0 + 6.0 * r.float64();
        let mut x = vec![0.0; n];
        let mut y = vec![0.0; n];
        for j in 0..n {
            x[j] = r.norm_float64() * 3.0;
            y[j] = intercept + beta * x[j];
        }
        for o in orders {
            let m = fit(&y, &x, 1, o).expect("fit");
            let eb = (m.beta[0] - beta).abs() / (1.0 + beta.abs());
            let ec = (m.intercept - intercept).abs() / (1.0 + intercept.abs());
            assert!(eb <= 1e-9 && ec <= 1e-9, "n={n} {o:?}");
        }
    }
}

// ports property_test.go: TestPropertyRefineSettlesOnAWellSpecifiedSeries
#[test]
fn property_refine_settles_on_a_well_specified_series() {
    const BOUND: f64 = 0.05;
    let mut r = GoRand::new(777, 778);
    let mut cases = 0;
    for _ in 0..300 {
        let n = 120 + r.int_n(300);
        let k = 1 + r.int_n(2);
        let phi = -0.8 + 1.6 * r.float64();
        let theta = -0.8 + 1.6 * r.float64();
        let x: Vec<f64> = (0..n * k).map(|_| r.norm_float64()).collect();
        let mut y = vec![0.0; n];
        let (mut nt, mut prev) = (0.0, 0.0);
        for j in 0..n {
            let e = r.norm_float64();
            nt = phi * nt + e + theta * prev;
            prev = e;
            y[j] = 2.0 + nt;
            for c in 0..k {
                y[j] += (c + 1) as f64 * x[j * k + c];
            }
        }
        let o = ord(1, 0, 1);
        let Ok(m) = fit(&y, &x, k, o) else {
            continue;
        };
        cases += 1;
        let mut coef = vec![m.intercept];
        coef.extend_from_slice(&m.beta);
        let design = level_design(&x, n, k);
        let mut st = FitState {
            y: &y,
            x: &x,
            design: &design,
            n,
            k,
            cols: k + 1,
            skip: 0,
            ord: o,
            coef: coef.clone(),
            errs: m.errs.clone().expect("fitted"),
            arma: Arma {
                phi: m.ar.clone(),
                theta: m.ma.clone(),
                ..Arma::default()
            },
        };
        st.refine();
        let (mut mv, mut scale) = (0.0_f64, 0.0_f64);
        for j in 0..coef.len() {
            mv = mv.max((st.coef[j] - coef[j]).abs());
            scale = scale.max(coef[j].abs());
        }
        let rel = mv / (1.0 + scale);
        assert!(
            rel <= BOUND,
            "n={n} k={k} phi={phi:.2} theta={theta:.2}: moved {rel:.3}"
        );
    }
    assert!(cases >= 200, "only {cases} cases fitted");
}
