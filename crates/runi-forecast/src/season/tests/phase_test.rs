// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use std::borrow::Cow;

use super::super::{Options, decompose, lag_sigma, phase_hampel, phase_line};
use super::{GoRand, opts};

const PATTERN: [f64; 7] = [-12.0, -4.0, 2.0, 5.0, 8.0, 14.0, -13.0];

/// weekly from phase_test.go.
fn weekly(pattern: &[f64], n: usize) -> Vec<f64> {
    (0..n)
        .map(|i| 100.0 + 0.5 * i as f64 + pattern[i % pattern.len()])
        .collect()
}

fn pattern_mean() -> f64 {
    let mut m = 0.0;
    for v in PATTERN {
        m += v / 7.0;
    }
    m
}

// ports phase_test.go: TestSharpRecurringSeasonIsKept
#[test]
fn sharp_recurring_season_is_kept() {
    let x = weekly(&PATTERN, 56);
    let mean = pattern_mean();
    for p in [7, 0] {
        let d = decompose(&x, opts(p, 3, 0)).expect("decompose");
        assert!(
            d.period == 7 && d.changepoints.is_empty(),
            "opt {p}: {} {:?}",
            d.period,
            d.changepoints
        );
        for (i, want) in PATTERN.iter().enumerate() {
            assert!(
                (d.seasonal[i] - (want - mean)).abs() <= 1e-9,
                "opt {p}: season[{i}]"
            );
        }
        for (i, r) in d.residual.iter().enumerate() {
            assert!(r.abs() <= 1e-9, "opt {p}: residual[{i}] = {r}");
        }
    }
}

// ports phase_test.go: TestSharpSeasonWithNoiseAndASpike
#[test]
fn sharp_season_with_noise_and_a_spike() {
    let mut x = weekly(&PATTERN, 91);
    let mut r = GoRand::new(3, 9);
    for v in x.iter_mut() {
        *v += r.norm_float64() * 0.5;
    }
    x[40] += 80.0;
    let d = decompose(&x, Options::default()).expect("decompose");
    assert!(d.period == 7 && d.changepoints.is_empty());
    let mean = pattern_mean();
    for (i, want) in PATTERN.iter().enumerate() {
        assert!((d.seasonal[i] - (want - mean)).abs() <= 0.5, "season[{i}]");
    }
    assert!(d.residual[40] >= 70.0, "residual[40] = {}", d.residual[40]);
}

// ports phase_test.go: TestCleanSeasonGetsNoPhantomBreaks
#[test]
fn clean_season_gets_no_phantom_breaks() {
    let d = decompose(
        &weekly(&[-8.0, -2.0, 3.0, 5.0, 6.0, 4.0, -8.0], 56),
        opts(7, 0, 0),
    )
    .expect("decompose");
    assert!(d.changepoints.is_empty(), "{:?}", d.changepoints);
}

// ports phase_test.go: TestPhaseLineIgnoresSeasonAndSpike
#[test]
fn phase_line_ignores_season_and_spike() {
    let mut x = weekly(&PATTERN, 91);
    assert!((phase_line(&x, 7).0[0].b - 0.5).abs() <= 1e-12);
    x[40] += 1000.0;
    assert!((phase_line(&x, 7).0[0].b - 0.5).abs() <= 1e-12);
}

// ports phase_test.go: TestPhaseHampel
#[test]
fn phase_hampel_cases() {
    // fewer than three cycles are left alone (Go: same backing array)
    let v = [0.0, 0.0, 0.0, 50.0, 0.0, 0.0];
    assert!(matches!(
        phase_hampel(&v, 3, lag_sigma(&v, 3)),
        Cow::Borrowed(_)
    ));
    // a zero scale disables the filter
    let mut v = weekly(&PATTERN, 28);
    for (i, x) in v.iter_mut().enumerate() {
        *x -= 0.5 * i as f64;
    }
    assert!(matches!(
        phase_hampel(&v, 7, lag_sigma(&v, 7)),
        Cow::Borrowed(_)
    ));
    // an even number of same-phase points takes the middle two
    let v = [10.0, 1.0, 11.0, 4.0, 12.0, 2.0, 90.0, 6.0];
    let got = phase_hampel(&v, 2, lag_sigma(&v, 2));
    assert_eq!(got[6], 11.5);
    for (i, w) in [10.0, 1.0, 11.0, 4.0, 12.0, 2.0, 0.0, 6.0]
        .iter()
        .enumerate()
    {
        if i != 6 {
            assert_eq!(got[i], *w, "point {i}");
        }
    }
}
