// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The first ten minutes of a data problem: look at the numbers, split them,
//! scale them, and check whether two columns move together.
//!
//! Nothing here is novel; all of it is textbook. The value is that it is
//! correct, documented about its edges, and has no dependencies.
//!
//! # The one opinion
//!
//! Scalers are FITTED and then APPLIED. [`Standardiser`] and [`MinMaxScaler`]
//! are computed from training data and then applied, unchanged, to validation
//! and test data:
//!
//! ```
//! # use runi_stats::Standardiser;
//! # let train = [1.0, 2.0, 3.0];
//! # let test = [4.0, 5.0];
//! let sc = Standardiser::fit(&train);
//! let train_z = sc.transform(&train)?; // Error::NotFitted if train was empty
//! let test_z = sc.transform(&test)?;   // the TRAINING mean and sd, deliberately
//! # let _ = (train_z, test_z);
//! # Ok::<(), runi_stats::Error>(())
//! ```
//!
//! Re-fitting on the test set leaks its distribution into the model and makes
//! every score that follows too optimistic. There is no function that scales a
//! slice in one step.
//!
//! # NaN
//!
//! Functions here do NOT silently skip NaN. A NaN in the input produces a NaN
//! in the output, because quietly dropping values changes the denominator and
//! the caller is rarely told. Use [`drop_nan`] when that is what you mean.
//!
//! # Is it real?
//!
//! A correlation or a slope is an effect size, not evidence. So the effect
//! sizes here come with their evidence: [`correlate`] gives r, n and the
//! two-sided p-value; [`trend`] gives the OLS slope, standard error, t and p;
//! [`benjamini_hochberg`] and [`adjust`] correct across a whole family of tests.
//!
//! [`correlate`] refuses (`None`) below [`MIN_CORRELATION_SAMPLES`] aligned
//! points. Every "not enough evidence" case returns p = 1, never 0 or NaN, so
//! a caller that forgets to check still does the conservative thing.
//!
//! These are tests against zero under the usual Pearson and OLS assumptions,
//! including independent observations. Two series that both trend will
//! correlate whether or not they are related: detrend before you correlate
//! them. Nothing here tests causation. The Student-t tail comes from the
//! regularised incomplete beta function, pinned by the tests to published
//! critical values and to reference values within a relative error of 1e-9.
//!
//! # Threads
//!
//! Every function is a pure function of its arguments and is safe to call from
//! any number of threads at once. [`spearman`] reuses per-thread scratch
//! buffers, so repeated calls on one thread do not reallocate.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod error;
mod lgamma;
mod prep;
mod rank;
mod significance;
mod summary;

pub use error::Error;
pub use prep::{Fold, MinMaxScaler, Standardiser, rolling_folds, split, split_index};
pub use rank::spearman;
pub use significance::{
    Correlation, DEFAULT_ALPHA, MIN_CORRELATION_SAMPLES, TrendTest, adjust, benjamini_hochberg,
    correlate, correlation_p_value, slope, trend, two_sided_p,
};
pub use summary::{
    Summary, describe, drop_nan, iqr, mad, max, mean, median, min, pearson, pop_std_dev,
    pop_variance, quantile, quantiles, std_dev, variance,
};

#[cfg(test)]
mod tests;
