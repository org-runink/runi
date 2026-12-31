// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! ARIMAX models — ARIMA with exogenous regressors — fitted and forecast with
//! the standard library only.
//!
//! # The model
//!
//! ```text
//! Y_t = c + Σ φ_i·Y_{t−i} + Σ θ_j·ε_{t−j} + Σ β_k·X_{t,k} + ε_t
//! ```
//!
//! φ are the autoregressive parameters, θ the moving-average parameters, β the
//! coefficients on the exogenous regressors X, and ε white noise.
//!
//! # How it is fitted
//!
//! The regression-with-ARIMA-errors formulation, `Y_t = β'X_t + n_t` where
//! `n_t` follows an ARIMA(p,d,q). Both blocks are fitted against ONE
//! objective, the conditional sum of squares (CSS) of the ARIMA errors, by
//! block coordinate descent:
//!
//! 1. Ordinary least squares (Householder QR) gives a starting β, and an ARMA
//!    fit (Nelder–Mead on the CSS) to the regression errors gives starting φ
//!    and θ.
//! 2. Those φ and θ define a linear whitening filter with zero pre-sample
//!    values. Applied to y and to every column of `[1, X]`, a least-squares
//!    solve on the filtered data is the exact minimiser of the CSS over β at
//!    those φ and θ — feasible generalised least squares.
//! 3. Refit the ARMA warm started and repeat until the coefficients stop
//!    moving or four passes have run.
//!
//! Neither half-step can raise the objective. It is NOT exact maximum
//! likelihood: it conditions on the first p observations and on zero
//! pre-sample shocks. Where d > 0 the intercept differences to zero, so it is
//! left at its least-squares value; there is no drift parameter.
//!
//! # Forecasting needs future X
//!
//! An ARIMAX forecast h steps ahead needs the exogenous values for those h
//! steps: [`Model::forecast`] takes them and returns [`Error::NoFutureX`] when
//! they are missing. Where X is itself a forecast, the intervals UNDERSTATE the
//! true uncertainty, because they condition on X being correct.
//!
//! # Numerical choices
//!
//! - OLS by Householder QR, never by inverting X'X.
//! - The AR polynomial is held inside Σ|φ| < 0.999; a fit parked on that bound
//!   wanted a unit root, and its Sigma2 (so its intervals) can collapse.
//! - Prediction intervals come from the MA(∞) psi-weights, assume Gaussian
//!   errors and known parameters.
//!
//! Everything is deterministic: same input, same output, no randomness, no
//! clock. A [`Model`] is plain data (`Send + Sync`), so callers fit many series
//! on many threads at once.

mod acf;
mod arma;
mod diff;
mod gls;
mod linalg;
mod metrics;
mod optimize;

#[cfg(test)]
mod tests;

use std::fmt;

pub use acf::{acf, ljung_box, pacf};
pub use diff::{difference, seasonal_difference};
pub use metrics::{mae, mape, rmse};

/// Solves `min ||y − Xb||` by Householder QR, the solver the fit uses. `x` is
/// row-major, `n` rows by `p` columns, and is overwritten; [`Error::Singular`]
/// when it has no full-rank solution.
pub fn least_squares(x: &mut [f64], y: &[f64], n: usize, p: usize) -> Result<Vec<f64>, Error> {
    ols_qr(x, y, n, p)
}

use arma::{Arma, fit_arma, psi_weights};
use diff::integrate;
use gls::{FitState, regress_errors};
use linalg::ols_qr;

/// Errors from fitting and forecasting.
///
/// [`Error::is_invalid`] is the Rust form of Go's `errors.Is(err, ErrInvalid)`:
/// true for every argument error. [`Error::NotFitted`] and [`Error::Singular`]
/// stand alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The series has too few points for the requested order.
    TooShort,
    /// Exogenous rows do not match the series length.
    ExogLen,
    /// The model has regressors and `x_future` lacks a row for some step.
    NoFutureX,
    /// The model did not come from [`fit`].
    NotFitted,
    /// The design matrix has no full-rank solution.
    Singular,
}

impl Error {
    /// Reports whether this is an argument error (Go's `ErrInvalid`).
    pub fn is_invalid(self) -> bool {
        matches!(self, Error::TooShort | Error::ExogLen | Error::NoFutureX)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Error::TooShort => "arimax: series too short for the requested order",
            Error::ExogLen => "arimax: exogenous rows do not match the series length",
            Error::NoFutureX => {
                "arimax: forecasting with exogenous regressors requires future X for every step"
            }
            Error::NotFitted => "arimax: model has not been fitted",
            Error::Singular => "arimax: design matrix is rank deficient",
        })
    }
}

impl std::error::Error for Error {}

/// The (p,d,q) specification: autoregressive terms, differences, and
/// moving-average terms. Unsigned, so a negative order cannot be expressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Order {
    /// Number of autoregressive terms.
    pub p: usize,
    /// Number of differences taken before fitting.
    pub d: usize,
    /// Number of moving-average terms.
    pub q: usize,
}

/// A fitted ARIMAX. Build one with [`fit`]; a `Model::default()` holds none of
/// the fitted state and [`Model::forecast`] returns [`Error::NotFitted`].
#[derive(Debug, Clone, Default)]
pub struct Model {
    /// The (p,d,q) order the model was fitted with.
    pub order: Order,
    /// Exogenous coefficients, one per column of X; empty without regressors.
    pub beta: Vec<f64>,
    /// Intercept of the regression stage.
    pub intercept: f64,
    /// Fitted ARMA parameters of the regression errors.
    pub ar: Vec<f64>,
    /// Fitted moving-average parameters of the regression errors.
    pub ma: Vec<f64>,
    /// Residual variance of the ARMA stage.
    pub sigma2: f64,
    /// Residuals of the fitted model, for diagnostics ([`ljung_box`]).
    pub residuals: Vec<f64>,
    y: Vec<f64>,
    /// Regression errors n_t, undifferenced; `None` until fitted.
    errs: Option<Vec<f64>>,
}

/// A forecast: point predictions and their (1−alpha) interval.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Forecast {
    /// The point predictions, one per step ahead.
    pub point: Vec<f64>,
    /// The lower bound of the interval, per step.
    pub lo: Vec<f64>,
    /// The upper bound of the interval, per step.
    pub hi: Vec<f64>,
}

/// Estimates an ARIMAX model of `y` with optional exogenous regressors.
///
/// `x` is row-major with one row per observation and `k` columns; pass `&[]`
/// and `k = 0` for a plain ARIMA. See the module docs for the estimator.
pub fn fit(y: &[f64], x: &[f64], k: usize, ord: Order) -> Result<Model, Error> {
    let n = y.len();
    if n <= ord.d + 2 {
        return Err(Error::TooShort);
    }
    if k > 0 && x.len() != n * k {
        return Err(Error::ExogLen);
    }
    let cols = k + 1;
    let mut design = vec![0.0; n * cols];
    for i in 0..n {
        design[i * cols] = 1.0;
        for j in 0..k {
            design[i * cols + 1 + j] = x[i * k + j];
        }
    }
    let mut scratch = design.clone();
    let coef = ols_qr(&mut scratch, y, n, cols)?;
    let errs = regress_errors(y, x, n, k, &coef);
    let a = fit_arma(&difference(&errs, ord.d).unwrap_or_default(), ord.p, ord.q)?;

    let mut st = FitState {
        y,
        x,
        design: &design,
        n,
        k,
        cols,
        skip: 0,
        ord,
        coef,
        errs,
        arma: a,
    };
    st.refine();

    let beta = if k > 0 {
        st.coef[1..].to_vec()
    } else {
        Vec::new()
    };
    Ok(Model {
        order: ord,
        beta,
        intercept: st.coef[0],
        ar: st.arma.phi,
        ma: st.arma.theta,
        sigma2: st.arma.sigma2,
        residuals: st.arma.resid,
        y: y.to_vec(),
        errs: Some(st.errs),
    })
}

impl Model {
    /// Predicts `h` steps beyond the fitted series.
    ///
    /// `x_future` is row-major with `h` rows and the fit's column count, or
    /// `&[]` without regressors. It is REQUIRED with regressors: missing or
    /// short returns [`Error::NoFutureX`] rather than assuming zero or flat.
    /// The intervals assume Gaussian errors and KNOWN parameters, and
    /// condition on `x_future` being correct. `h == 0` returns empty vectors.
    pub fn forecast(&self, h: usize, x_future: &[f64], alpha: f64) -> Result<Forecast, Error> {
        let Some(errs) = self.errs.as_ref() else {
            return Err(Error::NotFitted);
        };
        if h == 0 {
            return Ok(Forecast::default());
        }
        let k = self.beta.len();
        if k > 0 && x_future.len() != h * k {
            return Err(Error::NoFutureX);
        }
        let d = difference(errs, self.order.d).unwrap_or_default();
        let a = Arma {
            phi: self.ar.clone(),
            theta: self.ma.clone(),
            sigma2: self.sigma2,
            resid: self.residuals.clone(),
        };
        let df = arma_forecast(&d, &a, h);
        let tail: &[f64] = if self.order.d > 0 {
            &errs[errs.len() - self.order.d..]
        } else {
            errs
        };
        let nf = integrate(&df, tail, self.order.d).unwrap_or_default();

        let mut point = Vec::with_capacity(h);
        for i in 0..h {
            let mut v = self.intercept + nf[i];
            for j in 0..k {
                v += self.beta[j] * x_future[i * k + j];
            }
            point.push(v);
        }
        let z = z_critical(alpha);
        let psi = psi_weights(&a, h);
        let mut lo = Vec::with_capacity(h);
        let mut hi = Vec::with_capacity(h);
        let mut cum = 0.0;
        for i in 0..h {
            cum += psi[i] * psi[i];
            let se = (self.sigma2 * cum).sqrt();
            lo.push(point[i] - z * se);
            hi.push(point[i] + z * se);
        }
        Ok(Forecast { point, lo, hi })
    }

    /// The series the model was fitted to.
    pub fn series(&self) -> &[f64] {
        &self.y
    }
}

/// Extends a zero-mean ARMA series h steps.
fn arma_forecast(y: &[f64], a: &Arma, h: usize) -> Vec<f64> {
    let (p, q) = (a.phi.len(), a.theta.len());
    let mut hist = Vec::with_capacity(y.len() + h);
    hist.extend_from_slice(y);
    let mut errs = vec![0.0; y.len()];
    errs.reserve(h);
    let off = y.len() - a.resid.len();
    errs[off..].copy_from_slice(&a.resid);
    let mut out = Vec::with_capacity(h);
    for _ in 0..h {
        let mut v = 0.0;
        for i in 0..p {
            if let Some(idx) = hist.len().checked_sub(1 + i) {
                v += a.phi[i] * hist[idx];
            }
        }
        for j in 0..q {
            if let Some(idx) = errs.len().checked_sub(1 + j) {
                v += a.theta[j] * errs[idx];
            }
        }
        out.push(v);
        hist.push(v);
        errs.push(0.0);
    }
    out
}

/// The two-sided normal critical value; alpha outside (0, 1), NaN included,
/// falls back to 0.05.
fn z_critical(alpha: f64) -> f64 {
    let alpha = if alpha > 0.0 && alpha < 1.0 {
        alpha
    } else {
        0.05
    };
    -inv_norm_cdf(alpha / 2.0)
}

/// Acklam's rational approximation to the inverse normal CDF. The
/// coefficients are Acklam's published digits, kept as written.
#[allow(clippy::excessive_precision)]
fn inv_norm_cdf(p: f64) -> f64 {
    const A: [f64; 6] = [
        -3.969683028665376e+01,
        2.209460984245205e+02,
        -2.759285104469687e+02,
        1.383577518672690e+02,
        -3.066479806614716e+01,
        2.506628277459239e+00,
    ];
    const B: [f64; 5] = [
        -5.447609879822406e+01,
        1.615858368580409e+02,
        -1.556989798598866e+02,
        6.680131188771972e+01,
        -1.328068155288572e+01,
    ];
    const C: [f64; 6] = [
        -7.784894002430293e-03,
        -3.223964580411365e-01,
        -2.400758277161838e+00,
        -2.549732539343734e+00,
        4.374664141464968e+00,
        2.938163982698783e+00,
    ];
    const D: [f64; 4] = [
        7.784695709041462e-03,
        3.224671290700398e-01,
        2.445134137142996e+00,
        3.754408661907416e+00,
    ];
    const PLOW: f64 = 0.02425;
    if p < PLOW {
        let q = (-2.0 * p.ln()).sqrt();
        (((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5])
            / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    } else if p > 1.0 - PLOW {
        let q = (-2.0 * (1.0 - p).ln()).sqrt();
        -(((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5])
            / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    } else {
        let q = p - 0.5;
        let r = q * q;
        (((((A[0] * r + A[1]) * r + A[2]) * r + A[3]) * r + A[4]) * r + A[5]) * q
            / (((((B[0] * r + B[1]) * r + B[2]) * r + B[3]) * r + B[4]) * r + 1.0)
    }
}
