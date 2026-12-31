// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Least squares by Householder QR.

use super::Error;

/// Solves `min ||y − Xb||` by Householder QR and returns b.
///
/// QR rather than the normal equations on purpose: forming X'X squares the
/// condition number, and exogenous regressors here are routinely
/// near-collinear. `x` is row-major, `n` rows by `p` columns, and is
/// overwritten. `p == 0` returns an empty solution.
pub(super) fn ols_qr(x: &mut [f64], y: &[f64], n: usize, p: usize) -> Result<Vec<f64>, Error> {
    if p == 0 {
        return Ok(Vec::new());
    }
    if n < p {
        return Err(Error::Singular);
    }
    let mut b = y.to_vec();
    let mut v = vec![0.0; n];
    for k in 0..p {
        let mut norm = 0.0;
        for i in k..n {
            let e = x[i * p + k];
            norm += e * e;
        }
        let norm = f64::sqrt(norm);
        if norm == 0.0 || norm.is_nan() {
            return Err(Error::Singular);
        }
        let alpha = if x[k * p + k] < 0.0 { norm } else { -norm };
        for i in k..n {
            v[i] = x[i * p + k];
        }
        v[k] -= alpha;
        let mut vnorm = 0.0;
        for &e in &v[k..n] {
            vnorm += e * e;
        }
        if vnorm < 1e-300 {
            continue;
        }
        for j in k..p {
            let mut dot = 0.0;
            for i in k..n {
                dot += v[i] * x[i * p + j];
            }
            let f = 2.0 * dot / vnorm;
            for i in k..n {
                x[i * p + j] -= f * v[i];
            }
        }
        let mut dot = 0.0;
        for i in k..n {
            dot += v[i] * b[i];
        }
        let f = 2.0 * dot / vnorm;
        for i in k..n {
            b[i] -= f * v[i];
        }
    }
    let mut out = vec![0.0; p];
    for i in (0..p).rev() {
        let mut s = b[i];
        for j in i + 1..p {
            s -= x[i * p + j] * out[j];
        }
        let d = x[i * p + i];
        if d.abs() < 1e-12 {
            return Err(Error::Singular);
        }
        out[i] = s / d;
    }
    Ok(out)
}

pub(super) fn mean(v: &[f64]) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    let mut s = 0.0;
    for &x in v {
        s += x;
    }
    s / v.len() as f64
}
