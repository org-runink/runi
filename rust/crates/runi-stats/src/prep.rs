// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Fitted scalers and ordered splits.

use crate::Error;
use crate::summary::{max, mean, min, std_dev};

/// Rescales a column to zero mean and unit standard deviation,
/// z = (x − mean) / sd.
///
/// Fit it on training data and apply it, unchanged, everywhere else. The
/// fields are public so a fitted scaler can be stored alongside a model; to
/// reload one, pass the stored fields to [`Standardiser::new`]. A value built
/// any other way (including [`Default`]) is unfitted and its methods return
/// [`Error::NotFitted`].
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Standardiser {
    /// The fitted mean.
    pub mean: f64,
    /// The fitted sample standard deviation (1 for a constant column).
    pub std_dev: f64,
    pub(crate) fitted: bool,
}

impl Standardiser {
    /// Computes the mean and sample standard deviation of x.
    ///
    /// A constant column (or a single value) has no spread; its scaler keeps
    /// sd = 1 so the column becomes zeros after centring instead of NaNs. An
    /// empty x gives an unfitted scaler.
    pub fn fit(x: &[f64]) -> Standardiser {
        if x.is_empty() {
            return Standardiser::default();
        }
        let mut sd = std_dev(x);
        if sd.is_nan() || sd == 0.0 {
            sd = 1.0; // deliberate, not a fallback for an error
        }
        Standardiser {
            mean: mean(x),
            std_dev: sd,
            fitted: true,
        }
    }

    /// Rebuilds a fitted scaler from a stored mean and sd. mean must be finite
    /// and sd finite and positive; anything else is [`Error::Invalid`].
    pub fn new(mean: f64, sd: f64) -> Result<Standardiser, Error> {
        if !mean.is_finite() {
            return Err(Error::Invalid(format!("mean = {mean}, want finite")));
        }
        if sd.is_nan() || sd <= 0.0 || sd.is_infinite() {
            return Err(Error::Invalid(format!("sd = {sd}, want finite and > 0")));
        }
        Ok(Standardiser {
            mean,
            std_dev: sd,
            fitted: true,
        })
    }

    /// Whether this scaler was fitted or rebuilt through [`Standardiser::new`].
    pub fn is_fitted(&self) -> bool {
        self.fitted
    }

    /// Applies the fitted scaling into a new vector; x is not modified.
    pub fn transform(&self, x: &[f64]) -> Result<Vec<f64>, Error> {
        if !self.fitted {
            return Err(Error::NotFitted);
        }
        Ok(x.iter().map(|&v| (v - self.mean) / self.std_dev).collect())
    }

    /// Undoes [`Standardiser::transform`], back to the original units.
    pub fn inverse(&self, z: &[f64]) -> Result<Vec<f64>, Error> {
        if !self.fitted {
            return Err(Error::NotFitted);
        }
        Ok(z.iter().map(|&v| v * self.std_dev + self.mean).collect())
    }
}

/// Rescales a column onto [0,1] by its observed range.
///
/// Values outside the fitted range map outside [0,1] rather than being
/// clipped: clipping would hide that new data does not look like the training
/// data. Reload a stored one with [`MinMaxScaler::new`]; a [`Default`] value is
/// unfitted. The fields alone cannot say whether a scaler was fitted, because
/// fitting a column of zeros gives min = max = 0.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct MinMaxScaler {
    /// The fitted minimum.
    pub min: f64,
    /// The fitted maximum.
    pub max: f64,
    pub(crate) fitted: bool,
}

impl MinMaxScaler {
    /// Computes the range of x. A constant column maps to zero. An empty x
    /// gives an unfitted scaler.
    pub fn fit(x: &[f64]) -> MinMaxScaler {
        if x.is_empty() {
            return MinMaxScaler::default();
        }
        MinMaxScaler {
            min: min(x),
            max: max(x),
            fitted: true,
        }
    }

    /// Rebuilds a fitted scaler from a stored min and max. Both must be finite
    /// and min must not exceed max (min == max is how a constant column is
    /// stored); anything else is [`Error::Invalid`].
    pub fn new(min: f64, max: f64) -> Result<MinMaxScaler, Error> {
        if !min.is_finite() || !max.is_finite() {
            return Err(Error::Invalid(format!(
                "min = {min}, max = {max}, want finite"
            )));
        }
        if min > max {
            return Err(Error::Invalid(format!("min = {min} > max = {max}")));
        }
        Ok(MinMaxScaler {
            min,
            max,
            fitted: true,
        })
    }

    /// Whether this scaler was fitted or rebuilt through [`MinMaxScaler::new`].
    pub fn is_fitted(&self) -> bool {
        self.fitted
    }

    /// Maps x onto [0,1] using the fitted range.
    pub fn transform(&self, x: &[f64]) -> Result<Vec<f64>, Error> {
        if !self.fitted {
            return Err(Error::NotFitted);
        }
        let span = self.max - self.min;
        if span == 0.0 {
            return Ok(vec![0.0; x.len()]); // constant column: all zeros
        }
        Ok(x.iter().map(|&v| (v - self.min) / span).collect())
    }

    /// Maps scaled values back to the original units.
    pub fn inverse(&self, z: &[f64]) -> Result<Vec<f64>, Error> {
        if !self.fitted {
            return Err(Error::NotFitted);
        }
        let span = self.max - self.min;
        Ok(z.iter().map(|&v| v * span + self.min).collect())
    }
}

/// The index at which to cut a series of n so that `frac` of it is training
/// data, for an ORDERED split. Never shuffle a time series before splitting.
///
/// 0 when there is not enough data to leave at least one observation on each
/// side, or frac is not strictly inside (0, 1).
pub fn split_index(n: usize, frac: f64) -> usize {
    if n < 2 || frac <= 0.0 || frac >= 1.0 || frac.is_nan() {
        return 0;
    }
    let k = (frac * n as f64).round() as usize;
    k.clamp(1, n - 1)
}

/// Cuts x into a training and a test part at [`split_index`], preserving
/// order. `None` when [`split_index`] is 0. The parts borrow x.
pub fn split(x: &[f64], frac: f64) -> Option<(&[f64], &[f64])> {
    match split_index(x.len(), frac) {
        0 => None,
        k => Some(x.split_at(k)),
    }
}

/// One split of a cross-validation: the index ranges to train on and to
/// validate against.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Fold {
    /// Start of the training window (inclusive).
    pub train_start: usize,
    /// End of the training window (exclusive).
    pub train_end: usize,
    /// Start of the test window (inclusive).
    pub test_start: usize,
    /// End of the test window (exclusive).
    pub test_end: usize,
}

/// k expanding-window folds over n ordered observations: train on everything
/// up to a point, validate on what comes next, then move the point forward.
/// Each fold only ever trains on data that precedes its validation window.
///
/// Empty when n is too small to make k folds that each have something to
/// train on and something to test (n < 2, k < 1 or k >= n).
pub fn rolling_folds(n: usize, k: usize) -> Vec<Fold> {
    if n < 2 || k < 1 || k >= n {
        return Vec::new();
    }
    // 1 <= k <= n-1 gives size >= 1, and the last fold's test window is
    // non-empty, so every fold is valid by construction.
    let size = n / (k + 1);
    (1..=k)
        .map(|i| {
            let train_end = size * i;
            let test_end = if i == k { n } else { size * (i + 1) };
            Fold {
                train_start: 0,
                train_end,
                test_start: train_end,
                test_end,
            }
        })
        .collect()
}
