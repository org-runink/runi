// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use std::f64::consts::PI;

use super::super::{
    Error, Fourier, Options, changepoints, classical, decompose, fill, fit_fourier, period, solve,
};
use super::{GoRand, opts, series, stdev};

// ports season_test.go: TestPeriodRecoversAPlantedCycle
#[test]
fn period_recovers_a_planted_cycle() {
    for (p, slope) in [(7, 0.0), (7, 0.5), (12, 0.0), (12, -0.3), (24, 0.1)] {
        for seed in 1..=5 {
            let y = series(10 * p + 3, 50.0, slope, 3.0, p, 0.3, seed);
            assert_eq!(period(&y, 0), p, "period {p} slope {slope} seed {seed}");
        }
    }
}

// ports season_test.go: TestPeriodFindsNoneInNonSeasonalSeries
#[test]
fn period_finds_none_in_non_seasonal_series() {
    for seed in 1..=40 {
        assert_eq!(
            period(&series(200, 0.0, 0.0, 0.0, 0, 1.0, seed), 0),
            0,
            "white seed {seed}"
        );
        assert_eq!(
            period(&series(200, 10.0, 0.8, 0.0, 0, 1.0, seed), 0),
            0,
            "trend seed {seed}"
        );
    }
}

// ports season_test.go: TestPeriodRefusesShortOrFlatSeries
#[test]
fn period_refuses_short_or_flat_series() {
    assert_eq!(period(&[1.0, 2.0, 1.0, 2.0, 1.0, 2.0, 1.0], 0), 0);
    assert_eq!(period(&[0.0; 50], 0), 0);
    assert_ne!(period(&series(20, 0.0, 0.0, 3.0, 15, 0.01, 1), 0), 15);
}

// ports season_test.go: TestPeriodRespectsMaxPeriod
#[test]
fn period_respects_max_period() {
    let y = series(240, 0.0, 0.0, 3.0, 24, 0.2, 3);
    assert_ne!(period(&y, 12), 24);
}

// ports season_test.go: TestFitFourierRecoversAmplitudeWithin5Percent
#[test]
fn fit_fourier_recovers_amplitude_within_5_percent() {
    for n in [140usize, 143, 151] {
        let y = series(n, 10.0, 0.0, 3.0, 7, 0.3, n as u64);
        let f = fit_fourier(&y, 7, 3).expect("fit");
        assert!(
            (f.amplitude(1) - 3.0).abs() / 3.0 <= 0.05,
            "n={n}: amplitude {}",
            f.amplitude(1)
        );
        assert!((f.mean - 10.0).abs() <= 0.2, "n={n}: mean {}", f.mean);
        assert!(
            f.amplitude(2) <= 0.25 && f.amplitude(3) <= 0.25,
            "n={n}: spurious harmonics"
        );
    }
}

// ports season_test.go: TestFitFourierValidatesAndCapsHarmonics
#[test]
fn fit_fourier_validates_and_caps_harmonics() {
    let y = series(60, 0.0, 0.0, 1.0, 4, 0.0, 1);
    assert!(fit_fourier(&y, 1, 2).is_err());
    assert!(fit_fourier(&y, 4, 0).is_err());
    let f = fit_fourier(&y, 4, 9).expect("fit");
    assert_eq!(f.a.len(), 2);
    assert_eq!(
        fit_fourier(&[1.0, 2.0, 3.0], 4, 2).err(),
        Some(Error::TooShort)
    );
    assert!(f.amplitude(0) == 0.0 && f.amplitude(9) == 0.0);
    assert_eq!(Fourier::default().at(3), 0.0);
}

// ports season_test.go: TestFourierAtTracksTheCycle
#[test]
fn fourier_at_tracks_the_cycle() {
    let y = series(140, 0.0, 0.0, 2.0, 10, 0.0, 1);
    let f = fit_fourier(&y, 10, 2).expect("fit");
    for t in 0..20 {
        let want = 2.0 * (2.0 * PI * t as f64 / 10.0).sin();
        assert!((f.at(t) - want).abs() <= 1e-6, "At({t})");
    }
}

// ports season_test.go: TestChangepointsFindsAPlantedSlopeBreak
#[test]
fn changepoints_finds_a_planted_slope_break() {
    for seed in 1..=10 {
        let mut r = GoRand::new(seed, 1);
        let y: Vec<f64> = (0..120)
            .map(|i| {
                let base = if i < 60 {
                    0.5 * i as f64
                } else {
                    30.0 - 0.4 * (i - 60) as f64
                };
                base + 0.5 * r.norm_float64()
            })
            .collect();
        let cps = changepoints(&y, 3);
        assert!(
            cps.len() == 1 && cps[0].abs_diff(60) <= 3,
            "seed {seed}: {cps:?}"
        );
    }
}

// ports season_test.go: TestChangepointsFindsALevelShift
#[test]
fn changepoints_finds_a_level_shift() {
    let mut y = series(100, 10.0, 0.0, 0.0, 0, 0.3, 2);
    for v in &mut y[70..] {
        *v += 6.0;
    }
    let cps = changepoints(&y, 3);
    assert!(cps.len() == 1 && cps[0].abs_diff(70) <= 2, "{cps:?}");
}

// ports season_test.go: TestChangepointsInventsNoBreaks
#[test]
fn changepoints_invents_no_breaks() {
    for seed in 1..=40 {
        assert!(
            changepoints(&series(150, 5.0, 0.3, 0.0, 0, 1.0, seed), 5).is_empty(),
            "line {seed}"
        );
        assert!(
            changepoints(&series(150, 0.0, 0.0, 0.0, 0, 1.0, seed), 5).is_empty(),
            "noise {seed}"
        );
    }
    assert!(changepoints(&series(80, 1.0, 2.0, 0.0, 0, 0.0, 1), 5).is_empty());
}

// ports season_test.go: TestChangepointsShortOrDisabled
#[test]
fn changepoints_short_or_disabled() {
    assert!(changepoints(&[1.0, 2.0, 3.0, 10.0, 11.0, 12.0, 13.0], 3).is_empty());
    assert!(changepoints(&series(100, 0.0, 1.0, 0.0, 0, 0.1, 1), 0).is_empty());
}

// ports season_test.go: TestDecomposeSeparatesTrendAndSeason
#[test]
fn decompose_separates_trend_and_season() {
    let y = series(168, 100.0, 0.25, 5.0, 7, 0.4, 11);
    let d = decompose(&y, Options::default()).expect("decompose");
    assert_eq!(d.period, 7);
    assert!(d.changepoints.is_empty(), "{:?}", d.changepoints);
    for i in 0..y.len() {
        let s = d.trend[i] + d.seasonal[i] + d.residual[i];
        assert!((s - y[i]).abs() <= 1e-9, "at {i}");
    }
    assert!(
        stdev(&d.residual) <= 0.6,
        "residual sd {}",
        stdev(&d.residual)
    );
}

// ports season_test.go: TestForecastFollowsTheSignal
#[test]
fn forecast_follows_the_signal() {
    let (n, h) = (168, 14);
    let y = series(n, 100.0, 0.25, 5.0, 7, 0.4, 5);
    let d = decompose(&y, Options::default()).expect("decompose");
    let fc = d.forecast(h);
    assert_eq!(fc.len(), h);
    let mut mae = 0.0;
    for (i, v) in fc.iter().enumerate() {
        let tt = (n + i) as f64;
        mae += (v - (100.0 + 0.25 * tt + 5.0 * (2.0 * PI * tt / 7.0).sin())).abs();
    }
    mae /= h as f64;
    assert!(mae <= 1.0, "forecast MAE {mae:.3}");
    assert!(d.forecast(0).is_empty());
}

// ports season_test.go: TestForecastContinuesTheLastSegment
#[test]
fn forecast_continues_the_last_segment() {
    let y: Vec<f64> = (0..120)
        .map(|i| {
            if i < 60 {
                i as f64
            } else {
                60.0 - 2.0 * (i - 60) as f64
            }
        })
        .collect();
    let d = decompose(&y, opts(-1, 0, 0)).expect("decompose");
    assert_eq!(d.changepoints.len(), 1, "{:?}", d.changepoints);
    let fc = d.forecast(1)[0];
    assert!((fc - (60.0 - 2.0 * 60.0)).abs() <= 1e-6, "next {fc}");
}

// ports season_test.go: TestDecomposeOptionsAndEdges
#[test]
fn decompose_options_and_edges() {
    assert_eq!(
        decompose(&[1.0, 2.0, 3.0], Options::default()).err(),
        Some(Error::TooShort)
    );
    assert!(decompose(&[f64::NAN; 4], Options::default()).is_err());
    let d = decompose(&series(20, 1.0, 0.0, 2.0, 7, 0.1, 1), opts(15, 0, 0)).expect("ok");
    assert_eq!(d.period, 0);
    let mut y = series(100, 0.0, 1.0, 0.0, 0, 0.1, 1);
    for v in &mut y[50..] {
        *v += 20.0;
    }
    assert!(
        decompose(&y, opts(-1, 0, -1))
            .expect("ok")
            .changepoints
            .is_empty()
    );
    let d = decompose(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0], Options::default()).expect("ok");
    assert_eq!(d.period, 0);
}

// ports season_test.go: TestFillHandlesGaps
#[test]
fn fill_handles_gaps() {
    let nan = f64::NAN;
    assert_eq!(
        fill(&[nan, nan, 5.0, nan, 7.0]),
        vec![5.0, 5.0, 5.0, 5.0, 7.0]
    );
    assert_eq!(fill(&[nan, nan]), vec![0.0, 0.0]);
    let mut y = series(140, 50.0, 0.0, 3.0, 7, 0.2, 9);
    y[10] = nan;
    y[40] = nan;
    y[41] = nan;
    assert_eq!(period(&y, 0), 7);
}

// ports season_test.go: TestSolveReportsSingular
#[test]
fn solve_reports_singular() {
    assert!(solve(&[vec![1.0, 2.0], vec![2.0, 4.0]], &[1.0, 2.0]).is_none());
}

// ports season_test.go: TestPeriodFalseSeasonRateUnderOnePercent
#[test]
fn period_false_season_rate_under_one_percent() {
    const RUNS: u64 = 500;
    let found = (1000..1000 + RUNS)
        .filter(|&s| period(&series(200, 0.0, 0.0, 0.0, 0, 1.0, s), 0) != 0)
        .count();
    let rate = found as f64 / RUNS as f64;
    assert!(
        rate < 0.01,
        "white noise given a season in {found} of {RUNS}"
    );
}

// ports season_test.go: TestClassicalRefusals
// The -7 period row has no unsigned form; 0 and 1 remain.
#[test]
fn classical_refusals() {
    let y = series(200, 100.0, 0.05, 10.0, 24, 1.0, 5);
    for p in [0, 1] {
        assert!(classical(&y, p).is_err(), "period={p}");
    }
    assert_eq!(classical(&y[..47], 24).err(), Some(Error::TooShort));
    assert!(classical(&y[..48], 24).is_ok());
    assert!(classical(&[f64::NAN; 100], 12).is_err());
}

// ports season_test.go: TestClassicalMatchesTheDefinition
#[test]
fn classical_matches_the_definition() {
    for p in [2usize, 3, 4, 7, 12, 24, 25] {
        let y = series(10 * p + 5, 50.0, 0.3, 8.0, p, 0.7, p as u64);
        let d = classical(&y, p).expect("classical");
        let h = p / 2;
        for t0 in h..y.len() - h {
            let mut want = 0.0;
            if p % 2 == 0 {
                want += 0.5 * (y[t0 - h] + y[t0 + h]);
                for v in &y[t0 - h + 1..t0 + h] {
                    want += v;
                }
            } else {
                for v in &y[t0 - h..=t0 + h] {
                    want += v;
                }
            }
            want /= p as f64;
            assert!((d.trend[t0] - want).abs() <= 1e-9, "p={p}: trend[{t0}]");
        }
        for t0 in 0..h {
            assert_eq!(d.trend[t0], d.trend[h]);
        }
        let last = y.len() - 1 - h;
        for t0 in last + 1..y.len() {
            assert_eq!(d.trend[t0], d.trend[last]);
        }
    }
}

// ports season_test.go: TestClassicalSeasonIsOnePatternRepeated
#[test]
fn classical_season_is_one_pattern_repeated() {
    const P: usize = 18;
    let y = series(13 * P, 10.0, -0.2, 4.0, P, 0.5, 11);
    let d = classical(&y, P).expect("classical");
    for i in 0..y.len() - P {
        assert_eq!(d.seasonal[i], d.seasonal[i + P], "season[{i}]");
    }
}

// ports season_test.go: TestClassicalFillsHoles
#[test]
fn classical_fills_holes() {
    const P: usize = 12;
    let mut holed = series(8 * P, 30.0, 0.1, 5.0, P, 0.4, 13);
    let last = holed.len() - 1;
    for i in [0, 1, 40, last] {
        holed[i] = f64::NAN;
    }
    let d = classical(&holed, P).expect("classical");
    let filled = fill(&holed);
    for i in 0..filled.len() {
        let sum = d.trend[i] + d.seasonal[i] + d.residual[i];
        assert!((sum - filled[i]).abs() <= 1e-9, "point {i}");
    }
}
