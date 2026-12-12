// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Sample autocorrelation, partial autocorrelation and the Ljung–Box statistic.

use super::linalg::mean;

/// The sample autocorrelation function of `y` for lags `0..=max_lag`.
///
/// Index 0 is always 1. `max_lag` beyond the series is clamped to `len − 1`.
/// A constant series has zero variance: lag 0 is reported as 1 and every later
/// lag as 0 ("no structure") rather than NaN. Empty input returns empty.
pub fn acf(y: &[f64], max_lag: usize) -> Vec<f64> {
    let n = y.len();
    if n == 0 {
        return Vec::new();
    }
    let max_lag = max_lag.min(n - 1);
    let m = mean(y);
    let mut c0 = 0.0;
    for &v in y {
        let d = v - m;
        c0 += d * d;
    }
    let mut out = vec![0.0; max_lag + 1];
    if c0 == 0.0 {
        out[0] = 1.0;
        return out;
    }
    for (k, o) in out.iter_mut().enumerate() {
        let mut ck = 0.0;
        for i in k..n {
            ck += (y[i] - m) * (y[i - k] - m);
        }
        *o = ck / c0;
    }
    out
}

/// The sample partial autocorrelation function for lags `0..=max_lag`, by the
/// Durbin–Levinson recursion. Index 0 is 1. An AR(p) series has a PACF that
/// cuts off after lag p. The recursion runs over the lags [`acf`] could supply.
pub fn pacf(y: &[f64], max_lag: usize) -> Vec<f64> {
    let r = acf(y, max_lag);
    if r.is_empty() {
        return r;
    }
    let l = r.len() - 1;
    levinson(&r, l)
}

/// The Durbin–Levinson recursion over an autocorrelation sequence. It stops
/// when the prediction variance has collapsed (a degenerate sequence such as
/// `[1, 1, 1, …]`), leaving the further lags at 0.
pub(super) fn levinson(r: &[f64], max_lag: usize) -> Vec<f64> {
    let mut out = vec![0.0; r.len()];
    out[0] = 1.0;
    if max_lag == 0 {
        return out;
    }
    let mut phi = vec![0.0; max_lag + 1];
    let mut prev = vec![0.0; max_lag + 1];
    phi[1] = r[1];
    out[1] = r[1];
    let mut v = 1.0 - r[1] * r[1];
    for k in 2..=max_lag {
        prev.copy_from_slice(&phi);
        let mut num = r[k];
        for j in 1..k {
            num -= prev[j] * r[k - j];
        }
        if v.abs() < 1e-300 {
            break;
        }
        let pk = num / v;
        phi[k] = pk;
        for j in 1..k {
            phi[j] = prev[j] - pk * prev[k - j];
        }
        out[k] = pk;
        v *= 1.0 - pk * pk;
    }
    out
}

/// The Ljung–Box Q statistic on the first `h` residual autocorrelations, with
/// `dof` degrees of freedom consumed by the model (p+q). Returns Q and the
/// degrees of freedom (at least 1). No p-value on purpose: compare Q against a
/// chi-squared table with the returned dof.
pub fn ljung_box(resid: &[f64], h: usize, dof: usize) -> (f64, usize) {
    let n = resid.len();
    if n == 0 || h == 0 {
        return (0.0, 0);
    }
    let r = acf(resid, h);
    let mut q = 0.0;
    let mut k = 1;
    while k <= h && k < r.len() {
        q += r[k] * r[k] / (n - k) as f64;
        k += 1;
    }
    q *= n as f64 * (n + 2) as f64;
    let df = if h > dof { h - dof } else { 1 };
    (q, df.max(1))
}
