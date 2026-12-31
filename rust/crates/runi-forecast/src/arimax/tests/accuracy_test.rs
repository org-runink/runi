// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::super::{fit, rmse};
use super::{Lcg, ord, synth};

// ports accuracy_test.go: TestParameterRecoveryAccuracy
#[test]
fn parameter_recovery_accuracy() {
    const TRIALS: u64 = 200;
    const N: usize = 500;
    const TRUE_PHI: f64 = 0.60;
    const TRUE_BETA: f64 = 2.50;
    let (mut sp, mut sb, mut sp2, mut sb2, mut ok) = (0.0, 0.0, 0.0, 0.0, 0u64);
    for s in 0..TRIALS {
        let (y, x) = synth(s + 1000, N, TRUE_PHI, TRUE_BETA);
        let Ok(m) = fit(&y, &x, 1, ord(1, 0, 0)) else {
            continue;
        };
        let dp = m.ar[0] - TRUE_PHI;
        let db = m.beta[0] - TRUE_BETA;
        sp += dp;
        sb += db;
        sp2 += dp * dp;
        sb2 += db * db;
        ok += 1;
    }
    assert!(ok >= TRIALS / 2, "only {ok}/{TRIALS} fits succeeded");
    let okf = ok as f64;
    let (bias_phi, bias_beta) = (sp / okf, sb / okf);
    let rmse_beta = (sb2 / okf).sqrt();
    let _rmse_phi = (sp2 / okf).sqrt();
    assert!(bias_beta.abs() <= 0.05, "beta bias {bias_beta:.4}");
    assert!(bias_phi.abs() <= 0.10, "AR(1) bias {bias_phi:.4}");
    assert!(rmse_beta <= 0.015, "beta rmse {rmse_beta:.4}");
}

// ports accuracy_test.go: TestIntervalCoverage
#[test]
fn interval_coverage() {
    const TRIALS: u64 = 300;
    const N: usize = 400;
    const H: usize = 6;
    let (mut inside, mut total) = (0, 0);
    for s in 0..TRIALS {
        let (y, x) = synth(s + 5000, N + H, 0.6, 2.5);
        let Ok(m) = fit(&y[..N], &x[..N], 1, ord(1, 0, 0)) else {
            continue;
        };
        let Ok(f) = m.forecast(H, &x[N..N + H], 0.05) else {
            continue;
        };
        for i in 0..H {
            total += 1;
            if y[N + i] >= f.lo[i] && y[N + i] <= f.hi[i] {
                inside += 1;
            }
        }
    }
    assert!(total > 0, "no forecasts produced");
    let cov = 100.0 * inside as f64 / total as f64;
    assert!(
        (85.0..=99.5).contains(&cov),
        "coverage {cov:.1}% outside 85-99.5%"
    );
}

// ports accuracy_test.go: TestForecastBeatsNaive
#[test]
fn forecast_beats_naive() {
    const TRIALS: u64 = 100;
    const N: usize = 400;
    const H: usize = 6;
    let (mut sm, mut sn, mut ok) = (0.0, 0.0, 0);
    for s in 0..TRIALS {
        let (y, x) = synth(s + 9000, N + H, 0.6, 2.5);
        let Ok(m) = fit(&y[..N], &x[..N], 1, ord(1, 0, 0)) else {
            continue;
        };
        let Ok(f) = m.forecast(H, &x[N..N + H], 0.05) else {
            continue;
        };
        let naive = vec![y[N - 1]; H];
        sm += rmse(&y[N..N + H], &f.point);
        sn += rmse(&y[N..N + H], &naive);
        ok += 1;
    }
    assert!(ok > 0, "no trials completed");
    let (mm, nn) = (sm / ok as f64, sn / ok as f64);
    assert!(mm < nn, "ARIMAX RMSE {mm:.4} does not beat naive {nn:.4}");
}

/// synthARMA11 from accuracy_test.go.
fn synth_arma11(seed: u64, n: usize, phi: f64, theta: f64, beta: f64) -> (Vec<f64>, Vec<f64>) {
    const UNIT: f64 = 1.7320508075688772;
    let mut g = Lcg(seed);
    let mut y = vec![0.0; n];
    let mut x = vec![0.0; n];
    let (mut nt, mut prev) = (0.0, 0.0);
    for i in 0..n {
        x[i] = g.next() * UNIT;
        let e = g.next() * UNIT;
        nt = phi * nt + e + theta * prev;
        prev = e;
        y[i] = 1.0 + beta * x[i] + nt;
    }
    (y, x)
}

// ports accuracy_test.go: TestBetaPrecisionUnderCorrelatedErrors
#[test]
fn beta_precision_under_correlated_errors() {
    const TRIALS: u64 = 200;
    const N: usize = 500;
    const MAX_RMSE: f64 = 0.042;
    const MAX_BIAS: f64 = 0.020;
    let (mut sum, mut sq, mut ok) = (0.0, 0.0, 0u64);
    for s in 0..TRIALS {
        let (y, x) = synth_arma11(s + 31000, N, 0.60, 0.30, 2.50);
        let Ok(m) = fit(&y, &x, 1, ord(1, 0, 1)) else {
            continue;
        };
        let d = m.beta[0] - 2.50;
        sum += d;
        sq += d * d;
        ok += 1;
    }
    assert_eq!(ok, TRIALS, "only {ok}/{TRIALS} fits succeeded");
    let bias = sum / ok as f64;
    let r = (sq / ok as f64).sqrt();
    assert!(r <= MAX_RMSE, "beta rmse {r:.5} exceeds {MAX_RMSE}");
    assert!(bias.abs() <= MAX_BIAS, "beta bias {bias:+.5}");
}
