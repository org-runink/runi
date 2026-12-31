// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Feasible generalised least squares for the regression block.
//!
//! OLS stays unbiased under autocorrelated errors but is no longer efficient:
//! with ARMA(1,1) errors at φ=0.6, θ=0.3 its coefficient variance is about four
//! times the GLS one. The fit therefore alternates the blocks — prewhiten with
//! the ARMA just fitted, re-solve the regression on the whitened data, refit
//! the ARMA — descending on the one conditional-sum-of-squares objective.

use super::arma::{Arma, css_fit, css_residuals};
use super::diff::difference;
use super::linalg::ols_qr;
use super::{Error, Order};

/// Caps the alternation; measured identical to five decimals at two and at
/// eight passes on the benchmark series.
pub(super) const MAX_REFINE: usize = 4;
/// Relative coefficient movement below which another pass cannot matter.
pub(super) const REFINE_TOL: f64 = 1e-8;
/// Simplex offset for a WARM-started ARMA refit: a tenth of the cold one.
pub(super) const REFINE_STEP: f64 = 0.01;

/// d differences, then the whitening recursion with zero pre-sample errors.
/// LINEAR in its input, which is what makes the GLS step exact.
pub(super) fn css_filter(z: &[f64], d: usize, phi: &[f64], theta: &[f64]) -> Vec<f64> {
    css_residuals(&difference(z, d).unwrap_or_default(), phi, theta)
}

/// Re-solves the regression coefficients on prewhitened data and returns the
/// replacement for the last `cols − skip` of them. `design` is not modified.
/// [`Error::TooShort`] when the filtered design has no more rows than columns.
#[allow(clippy::too_many_arguments)]
pub(super) fn gls_step(
    y: &[f64],
    design: &[f64],
    n: usize,
    cols: usize,
    skip: usize,
    d: usize,
    phi: &[f64],
    theta: &[f64],
) -> Result<Vec<f64>, Error> {
    let w = cols - skip;
    let fy = css_filter(y, d, phi, theta);
    let rows = fy.len();
    if rows <= w {
        return Err(Error::TooShort);
    }
    let mut fd = vec![0.0; rows * w];
    let mut col = vec![0.0; n];
    for j in 0..w {
        for (i, c) in col.iter_mut().enumerate() {
            *c = design[i * cols + skip + j];
        }
        let fc = css_filter(&col, d, phi, theta);
        for i in 0..rows {
            fd[i * w + j] = fc[i];
        }
    }
    ols_qr(&mut fd, &fy, rows, w)
}

/// n_t = y_t − c − β'X_t, intercept first in `coef`.
pub(super) fn regress_errors(y: &[f64], x: &[f64], n: usize, k: usize, coef: &[f64]) -> Vec<f64> {
    let mut e = vec![0.0; n];
    for i in 0..n {
        let mut fit = coef[0];
        for j in 0..k {
            fit += coef[1 + j] * x[i * k + j];
        }
        e[i] = y[i] - fit;
    }
    e
}

/// The working set of one fit.
pub(super) struct FitState<'a> {
    pub y: &'a [f64],
    pub x: &'a [f64],
    pub design: &'a [f64],
    pub n: usize,
    pub k: usize,
    pub cols: usize,
    pub skip: usize,
    pub ord: Order,
    pub coef: Vec<f64>,
    pub errs: Vec<f64>,
    pub arma: Arma,
}

impl FitState<'_> {
    /// Block coordinate descent on the conditional sum of squares: GLS for the
    /// coefficients at fixed φ, θ, then a warm-started ARMA refit, until the
    /// coefficients settle or [`MAX_REFINE`] passes have run. No runtime check
    /// that the objective fell: a property test measures it instead.
    pub fn refine(&mut self) {
        if self.ord.p == 0 && self.ord.q == 0 {
            return;
        }
        self.skip = usize::from(self.ord.d > 0);
        if self.cols == self.skip {
            return;
        }
        for _ in 0..MAX_REFINE {
            let Ok(g) = gls_step(
                self.y,
                self.design,
                self.n,
                self.cols,
                self.skip,
                self.ord.d,
                &self.arma.phi,
                &self.arma.theta,
            ) else {
                return;
            };
            let mut cand = self.coef.clone();
            cand[self.skip..].copy_from_slice(&g);
            let (mut mv, mut scale) = (0.0_f64, 0.0_f64);
            for (c, o) in cand.iter().zip(&self.coef) {
                let d = (c - o).abs();
                if d > mv {
                    mv = d;
                }
                let a = c.abs();
                if a > scale {
                    scale = a;
                }
            }
            let mut start = Vec::with_capacity(self.ord.p + self.ord.q);
            start.extend_from_slice(&self.arma.phi);
            start.extend_from_slice(&self.arma.theta);
            self.errs = regress_errors(self.y, self.x, self.n, self.k, &cand);
            self.coef = cand;
            self.arma = css_fit(
                &difference(&self.errs, self.ord.d).unwrap_or_default(),
                self.ord.p,
                self.ord.q,
                &start,
                REFINE_STEP,
            );
            if mv <= REFINE_TOL * (1.0 + scale) {
                return;
            }
        }
    }
}
