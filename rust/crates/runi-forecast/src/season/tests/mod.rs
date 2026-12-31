// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Ports of every season *_test.go, one module per Go file. Series are built
//! from [`GoRand`], Go's own PCG stream, on the Go tests' seeds; arguments Go's
//! `testing/quick` draws from an unseeded source come from [`SplitMix`].

mod changepoints_screen_test;
mod classical_perf_xyz_test;
mod classical_rolling_xyz_test;
mod coverage_test;
mod decompose_fourier_abc_test;
mod example_test;
mod outlier_test;
mod phase_test;
mod property_test;
mod season_test;

pub(super) use crate::gorand::{GoRand, SplitMix};

/// series from season_test.go: level + slope·t + amp·sin(2πt/period) + noise.
pub(super) fn series(
    n: usize,
    level: f64,
    slope: f64,
    amp: f64,
    period: usize,
    noise: f64,
    seed: u64,
) -> Vec<f64> {
    let mut r = GoRand::new(seed, 7);
    (0..n)
        .map(|t| {
            let mut y = level + slope * t as f64 + noise * r.norm_float64();
            if period > 0 {
                y += amp * (2.0 * std::f64::consts::PI * t as f64 / period as f64).sin();
            }
            y
        })
        .collect()
}

pub(super) fn stdev(v: &[f64]) -> f64 {
    let m = v.iter().sum::<f64>() / v.len() as f64;
    let s: f64 = v.iter().map(|x| (x - m) * (x - m)).sum();
    (s / v.len() as f64).sqrt()
}

pub(super) fn opts(period: i32, harmonics: i32, max_changepoints: i32) -> super::Options {
    super::Options {
        period,
        harmonics,
        max_changepoints,
    }
}

/// sin(2πi/p) term most series builders here share.
pub(super) fn wave(i: usize, p: usize) -> f64 {
    (2.0 * std::f64::consts::PI * i as f64 / p as f64).sin()
}
