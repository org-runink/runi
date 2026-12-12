// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::super::{HAMPEL_HALF, Options, changepoints, decompose, hampel, period};
use super::{GoRand, series, wave};

/// spiked from outlier_test.go.
fn spiked(amp: f64) -> Vec<f64> {
    let mut r = GoRand::new(1, 7);
    let mut x: Vec<f64> = (0..91)
        .map(|i| 100.0 + 0.5 * i as f64 + 10.0 * wave(i, 7) + r.norm_float64() * 0.5)
        .collect();
    x[40] += amp;
    x
}

// ports outlier_test.go: TestOneBadReadingChangesNothing
#[test]
fn one_bad_reading_changes_nothing() {
    for amp in [0.0, 20.0, 60.0, 200.0, 1000.0] {
        let x = spiked(amp);
        assert_eq!(period(&x, 0), 7, "amp={amp}");
        assert_eq!(period(&x, 14), 7, "amp={amp} maxLag=14");
        assert!(changepoints(&x, 5).is_empty(), "amp={amp}");
        let d = decompose(&x, Options::default()).expect("decompose");
        assert_eq!(d.period, 7, "amp={amp}");
        assert!(d.changepoints.is_empty(), "amp={amp}: {:?}", d.changepoints);
    }
}

// ports outlier_test.go: TestOutlierSurvivesInResidual
#[test]
fn outlier_survives_in_residual() {
    const AMP: f64 = 60.0;
    let d = decompose(&spiked(AMP), Options::default()).expect("decompose");
    let (mut worst, mut at) = (0.0, usize::MAX);
    for (i, r) in d.residual.iter().enumerate() {
        if r.abs() > worst {
            worst = r.abs();
            at = i;
        }
    }
    assert_eq!(at, 40);
    assert!(worst >= AMP / 2.0, "largest residual {worst:.1}");
}

// ports outlier_test.go: TestSustainedShiftSurvivesTheFilter
#[test]
fn sustained_shift_survives_the_filter() {
    for run in [4usize, 6, 10, 30] {
        let mut y = series(100, 10.0, 0.0, 0.0, 0, 1.0, 3);
        for v in &mut y[60..60 + run] {
            *v += 8.0;
        }
        let cps = changepoints(&y, 4);
        assert!(
            cps.iter().any(|c| c.abs_diff(60) <= 2),
            "run {run}: {cps:?}"
        );
    }
}

// ports outlier_test.go: TestHampelLeavesCleanDataAlone
#[test]
fn hampel_leaves_clean_data_alone() {
    type Mk = fn(u64) -> Vec<f64>;
    let cases: [(&str, Mk); 3] = [
        ("noisy line", |s| series(150, 5.0, 0.3, 0.0, 0, 1.0, s)),
        ("pure noise", |s| series(150, 0.0, 0.0, 0.0, 0, 1.0, s)),
        ("seasonal", |s| series(150, 10.0, 0.0, 6.0, 7, 0.5, s)),
    ];
    for (name, mk) in cases {
        let (mut moved, mut total, mut worst) = (0, 0, 0);
        for seed in 1..=200 {
            let y = mk(seed);
            let m = hampel(&y).iter().zip(&y).filter(|(f, v)| f != v).count();
            moved += m;
            total += y.len();
            worst = worst.max(m);
        }
        let rate = moved as f64 / total as f64;
        assert!(rate <= 0.005, "{name}: moved {moved} of {total}");
        assert!(worst <= 4, "{name}: moved {worst} in one series");
    }
}

// ports outlier_test.go: TestHampelNoiselessSeries
#[test]
fn hampel_noiseless_series() {
    let y: Vec<f64> = (0..60)
        .map(|i| {
            if i >= 30 {
                (30 + 3 * (i - 30)) as f64
            } else {
                i as f64
            }
        })
        .collect();
    assert_eq!(&*hampel(&y), &y[..]);
}

// ports outlier_test.go: TestHampelShortSeries
#[test]
fn hampel_short_series() {
    for n in 0..=2 * HAMPEL_HALF + 1 {
        let mut y: Vec<f64> = (0..n).map(|i| (i % 3) as f64).collect();
        if n > 3 {
            y[n / 2] = 500.0;
        }
        assert_eq!(&*hampel(&y), &y[..], "n={n}");
    }
}
