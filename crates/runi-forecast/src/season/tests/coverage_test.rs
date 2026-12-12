// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::super::{
    Error, Options, changepoints, classical, decompose, fit_fourier, fit_lines, median, median_of,
    period,
};
use super::series;

// ports coverage_test.go: TestPeriodMaxPeriodTooSmall
#[test]
fn period_max_period_too_small() {
    assert_eq!(period(&series(40, 10.0, 0.0, 5.0, 7, 0.5, 1), 1), 0);
}

// ports coverage_test.go: TestFitFourierCannotIdentifyPeriod
#[test]
fn fit_fourier_cannot_identify_period() {
    for (n, p, h) in [(8, 1000, 3), (10, 10000, 4), (20, 1000, 3)] {
        let y = series(n, 10.0, 0.5, 0.0, 0, 1.0, 1);
        assert!(fit_fourier(&y, p, h).is_err(), "n={n} period={p}");
    }
}

// ports coverage_test.go: TestChangepointsStopsAtUnsplittableSegments
#[test]
fn changepoints_stops_at_unsplittable_segments() {
    let y: Vec<f64> = (0..24).map(|i| ((i / 4) * 20) as f64).collect();
    let cps = changepoints(&y, 8);
    assert_eq!(cps.len(), 5, "{cps:?}");
    assert!(cps.iter().all(|c| c % 4 == 0), "{cps:?}");
}

// ports coverage_test.go: TestFitLinesSinglePoint
#[test]
fn fit_lines_single_point() {
    let got = fit_lines(&[7.0], &[]);
    assert_eq!(got.len(), 1);
    assert!(got[0].a == 7.0 && got[0].b == 0.0);
}

// ports coverage_test.go: TestMedianEvenLength
#[test]
fn median_even_length() {
    assert_eq!(median(&[1.0, 2.0, 3.0, 4.0]), 2.5);
    assert_eq!(median(&[5.0]), 5.0);
}

// ports coverage_test.go: TestPeriodTwoHasNoShorterNeighbour
#[test]
fn period_two_has_no_shorter_neighbour() {
    let y: Vec<f64> = (0..60).map(|i| (i % 2) as f64 * 10.0).collect();
    assert_eq!(period(&y, 0), 2);
}

// ports coverage_test.go: TestPeriodAtMaxLagHasNoLongerNeighbour
#[test]
fn period_at_max_lag_has_no_longer_neighbour() {
    assert_eq!(period(&series(60, 10.0, 0.0, 6.0, 7, 0.4, 3), 7), 7);
}

// ports coverage_test.go: TestMedianOfEvenLength
#[test]
fn median_of_even_length() {
    let v = [4.0, 1.0, 3.0, 2.0];
    assert_eq!(median_of(&v), 2.5);
    assert_eq!(v[0], 4.0);
    assert_eq!(median_of(&[9.0, 1.0, 5.0]), 5.0);
}

// ports coverage_test.go: TestArgumentErrorsWrapErrInvalid
#[test]
fn argument_errors_wrap_err_invalid() {
    let nan = f64::NAN;
    let e = [
        fit_fourier(&[0.0; 20], 1, 1).err(),
        fit_fourier(&[0.0; 20], 4, 0).err(),
        fit_fourier(&[0.0; 3], 4, 2).err(),
        decompose(&[1.0, 2.0], Options::default()).err(),
        decompose(&[nan; 5], Options::default()).err(),
        classical(&[0.0; 20], 1).err(),
        classical(&[0.0; 5], 4).err(),
        classical(&[nan; 4], 2).err(),
        fit_fourier(&series(8, 10.0, 0.5, 0.0, 0, 1.0, 1), 1000, 3).err(),
    ];
    for (i, err) in e.iter().enumerate() {
        assert!(
            err.is_some_and(Error::is_invalid),
            "case {}: {err:?}",
            i + 1
        );
    }
    for i in [2, 3, 6] {
        assert_eq!(e[i], Some(Error::TooShort), "short case {i}");
    }
    assert_eq!(Error::TooShort.to_string(), "season: series too short");
}
