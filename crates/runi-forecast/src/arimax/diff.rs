// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Differencing and its inverse.

/// d-th order differencing: the series of successive changes, d times. The
/// result has `len − d` elements; `None` when the series runs out first.
/// `difference(y, 0)` is a copy.
pub fn difference(y: &[f64], d: usize) -> Option<Vec<f64>> {
    let mut out = y.to_vec();
    for _ in 0..d {
        if out.len() < 2 {
            return None;
        }
        for i in 0..out.len() - 1 {
            out[i] = out[i + 1] - out[i];
        }
        out.pop();
    }
    Some(out)
}

/// One seasonal difference of period m: `y_t − y_{t−m}`. `None` when `m` is 0
/// or the series is not longer than `m`.
pub fn seasonal_difference(y: &[f64], m: usize) -> Option<Vec<f64>> {
    if m == 0 || y.len() <= m {
        return None;
    }
    Some((m..y.len()).map(|i| y[i] - y[i - m]).collect())
}

/// Converts forecasts of a d-times-differenced series back to levels. `tail`
/// holds the last d observations of the ORIGINAL series, oldest first; the
/// tail is differenced down to recover one base per level. `None` when the
/// tail is shorter than d.
pub(super) fn integrate(diffs: &[f64], tail: &[f64], d: usize) -> Option<Vec<f64>> {
    let mut out = diffs.to_vec();
    if d == 0 {
        return Some(out);
    }
    if tail.len() < d {
        return None;
    }
    let mut base = vec![0.0; d];
    let mut cur = tail.to_vec();
    base[0] = cur[cur.len() - 1];
    for b in base.iter_mut().skip(1) {
        for i in 0..cur.len() - 1 {
            cur[i] = cur[i + 1] - cur[i];
        }
        cur.pop();
        *b = cur[cur.len() - 1];
    }
    for &b in base.iter().rev() {
        let mut run = b;
        for o in out.iter_mut() {
            run += *o;
            *o = run;
        }
    }
    Some(out)
}
