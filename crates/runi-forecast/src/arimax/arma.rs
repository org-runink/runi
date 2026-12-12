// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The ARMA block: conditional sum of squares, Nelder–Mead fit, psi-weights.

use super::Error;
use super::linalg::mean;
use super::optimize::nelder_mead;

/// A fitted ARMA(p,q) for a zero-mean series.
#[derive(Debug, Clone, Default)]
pub(super) struct Arma {
    pub phi: Vec<f64>,
    pub theta: Vec<f64>,
    pub sigma2: f64,
    pub resid: Vec<f64>,
}

/// The ARMA recursion's residuals, conditioning on the first p observations
/// with zero pre-sample errors. Returns `len − p` residuals.
pub(super) fn css_residuals(y: &[f64], phi: &[f64], theta: &[f64]) -> Vec<f64> {
    let mut e = Vec::new();
    css_residuals_into(y, phi, theta, &mut e);
    e
}

/// [`css_residuals`] into a reusable buffer, for the optimiser's inner loop.
pub(super) fn css_residuals_into(y: &[f64], phi: &[f64], theta: &[f64], e: &mut Vec<f64>) {
    let (p, q) = (phi.len(), theta.len());
    let n = y.len();
    e.clear();
    e.resize(n, 0.0);
    for t in p..n {
        let mut pred = 0.0;
        for i in 0..p {
            pred += phi[i] * y[t - 1 - i];
        }
        for j in 0..q {
            if t > j {
                pred += theta[j] * e[t - 1 - j];
            }
        }
        e[t] = y[t] - pred;
    }
    e.drain(..p.min(n));
}

/// The cheap sufficient stationarity check Σ|φ| < 0.999.
fn stationary(phi: &[f64]) -> bool {
    let mut s = 0.0;
    for v in phi {
        s += v.abs();
    }
    s < 0.999
}

/// The conditional sum of squares — the one objective the whole fit
/// minimises.
pub(super) fn sum_squares(v: &[f64]) -> f64 {
    let mut s = 0.0;
    for &x in v {
        s += x * x;
    }
    s
}

/// Minimises the CSS from `start`, no length checks.
pub(super) fn css_fit(y: &[f64], p: usize, q: usize, start: &[f64], step: f64) -> Arma {
    let mut buf = Vec::with_capacity(y.len());
    let objective = |par: &[f64]| {
        let (phi, theta) = par.split_at(p);
        if !stationary(phi) {
            return f64::INFINITY;
        }
        css_residuals_into(y, phi, theta, &mut buf);
        let s = sum_squares(&buf);
        if s.is_nan() { f64::INFINITY } else { s }
    };
    let (best, _) = nelder_mead(objective, start, 2000, step);
    let phi = best[..p].to_vec();
    let theta = best[p..p + q].to_vec();
    let e = css_residuals(y, &phi, &theta);
    Arma {
        sigma2: variance(&e),
        phi,
        theta,
        resid: e,
    }
}

/// Estimates φ and θ from a cold start. Needs at least p+q+3 points, so a fit
/// keeps a degree of freedom.
pub(super) fn fit_arma(y: &[f64], p: usize, q: usize) -> Result<Arma, Error> {
    if y.len() <= p + q + 2 {
        return Err(Error::TooShort);
    }
    if p == 0 && q == 0 {
        let e = y.to_vec();
        return Ok(Arma {
            sigma2: variance(&e),
            resid: e,
            ..Arma::default()
        });
    }
    let mut start = vec![0.0; p + q];
    for s in start.iter_mut().take(p) {
        *s = 0.1;
    }
    Ok(css_fit(y, p, q, &start, COLD_STEP))
}

/// The initial simplex offset with no information about the optimum.
pub(super) const COLD_STEP: f64 = 0.10;

pub(super) fn variance(e: &[f64]) -> f64 {
    if e.len() < 2 {
        return 0.0;
    }
    let m = mean(e);
    let mut s = 0.0;
    for &v in e {
        let d = v - m;
        s += d * d;
    }
    s / (e.len() - 1) as f64
}

/// The first h MA(∞) coefficients: Var(error at h) = sigma2 · Σ_{j<h} psi_j².
pub(super) fn psi_weights(a: &Arma, h: usize) -> Vec<f64> {
    let mut psi = vec![0.0; h];
    if h == 0 {
        return psi;
    }
    psi[0] = 1.0;
    for j in 1..h {
        let mut v = if j - 1 < a.theta.len() {
            a.theta[j - 1]
        } else {
            0.0
        };
        let mut i = 0;
        while i < a.phi.len() && i < j {
            v += a.phi[i] * psi[j - 1 - i];
            i += 1;
        }
        psi[j] = v;
    }
    psi
}
