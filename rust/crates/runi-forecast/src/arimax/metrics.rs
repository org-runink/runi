// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Forecast error metrics over the common prefix of two slices.

/// Mean absolute error; NaN when either slice is empty.
pub fn mae(actual: &[f64], pred: &[f64]) -> f64 {
    let n = actual.len().min(pred.len());
    if n == 0 {
        return f64::NAN;
    }
    let mut s = 0.0;
    for i in 0..n {
        s += (actual[i] - pred[i]).abs();
    }
    s / n as f64
}

/// Root mean squared error; NaN when either slice is empty.
pub fn rmse(actual: &[f64], pred: &[f64]) -> f64 {
    let n = actual.len().min(pred.len());
    if n == 0 {
        return f64::NAN;
    }
    let mut s = 0.0;
    for i in 0..n {
        let d = actual[i] - pred[i];
        s += d * d;
    }
    (s / n as f64).sqrt()
}

/// Mean absolute percentage error, in percent, and the number of points
/// SKIPPED because the actual was zero (undefined there). Check the count
/// before quoting the figure. NaN when nothing is usable.
pub fn mape(actual: &[f64], pred: &[f64]) -> (f64, usize) {
    let n = actual.len().min(pred.len());
    if n == 0 {
        return (f64::NAN, 0);
    }
    let (mut s, mut used, mut skipped) = (0.0, 0usize, 0usize);
    for i in 0..n {
        if actual[i] == 0.0 {
            skipped += 1;
            continue;
        }
        s += ((actual[i] - pred[i]) / actual[i]).abs();
        used += 1;
    }
    if used == 0 {
        return (f64::NAN, skipped);
    }
    (100.0 * s / used as f64, skipped)
}
