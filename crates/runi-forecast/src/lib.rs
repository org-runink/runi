// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Forecasting with the standard library only.
//!
//! - [`arimax`]: ARIMA with exogenous regressors, fitted by conditional least
//!   squares with a generalised-least-squares regression block, forecast with
//!   psi-weight prediction intervals.
//! - [`season`]: period detection, Fourier seasonality, trend changepoints,
//!   the full decomposition and the classical moving-average one.
//!
//! Everything is deterministic and shares no state: models and
//! decompositions are plain `Send + Sync` data, so callers can fan series out
//! over all cores.
#![forbid(unsafe_code)]
// The numerical ports index slices exactly as their Go originals do, so that
// every floating-point sum is formed in the same order; iterator rewrites of
// those loops would obscure that, not improve it.
#![allow(clippy::needless_range_loop)]

pub mod arimax;
pub mod season;

#[cfg(test)]
mod gorand;
