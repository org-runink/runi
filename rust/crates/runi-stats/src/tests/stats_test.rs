// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

// ports stats_test.go

use super::approx;
use crate::rank::{RankWork, rank_key};
use crate::summary::{mean_scaled, sortable_bits};
use crate::*;

// ports stats_test.go: TestMean
#[test]
fn mean_basic() {
    approx(mean(&[1.0, 2.0, 3.0, 4.0]), 2.5, 1e-12, "Mean");
    approx(mean(&[5.0]), 5.0, 1e-12, "Mean of one");
    approx(mean(&[]), f64::NAN, 0.0, "Mean of nothing");
    approx(mean(&[1.0, f64::NAN, 3.0]), f64::NAN, 0.0, "Mean with NaN");
}

// ports stats_test.go: TestMeanIsCompensated
#[test]
fn mean_is_compensated() {
    let mut x = vec![1.0; 10001];
    x[0] = 1e16;
    let want = (1e16 + 10000.0) / x.len() as f64;
    let got = mean(&x);
    assert!(
        (got - want).abs() <= 1e-3,
        "Mean = {got:.6}; want {want:.6} — the small values were lost"
    );
}

// ports stats_test.go: TestVarianceAndStdDev
#[test]
fn variance_and_std_dev() {
    let x = [2.0, 4.0, 4.0, 4.0, 5.0, 5.0, 7.0, 9.0];
    approx(variance(&x), 4.571428571428571, 1e-9, "sample Variance");
    approx(pop_variance(&x), 4.0, 1e-9, "PopVariance");
    approx(std_dev(&x), 2.138089935299395, 1e-9, "StdDev");
    approx(pop_std_dev(&x), 2.0, 1e-9, "PopStdDev");

    approx(variance(&[7.0]), f64::NAN, 0.0, "Variance of one");
    approx(variance(&[]), f64::NAN, 0.0, "Variance of nothing");
    approx(pop_variance(&[]), f64::NAN, 0.0, "PopVariance of nothing");
}

// ports stats_test.go: TestMinMax
#[test]
fn min_max() {
    let x = [3.0, -1.0, 7.0, 0.0];
    approx(min(&x), -1.0, 0.0, "Min");
    approx(max(&x), 7.0, 0.0, "Max");
    approx(min(&[]), f64::NAN, 0.0, "Min of nothing");
    approx(max(&[]), f64::NAN, 0.0, "Max of nothing");
    approx(min(&[1.0, f64::NAN]), f64::NAN, 0.0, "Min with NaN");
    approx(max(&[1.0, f64::NAN]), f64::NAN, 0.0, "Max with NaN");
    approx(min(&[4.0]), 4.0, 0.0, "Min of one");
}

// ports stats_test.go: TestQuantileMatchesNumPyDefault
#[test]
fn quantile_matches_numpy_default() {
    let x = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0];
    for (q, want) in [
        (0.0, 1.0),
        (0.25, 3.25),
        (0.5, 5.5),
        (0.75, 7.75),
        (1.0, 10.0),
        (0.1, 1.9),
        (0.9, 9.1),
    ] {
        approx(quantile(&x, q), want, 1e-12, "Quantile");
    }
    approx(median(&x), 5.5, 1e-12, "Median");
    approx(iqr(&x), 4.5, 1e-12, "IQR");
}

// ports stats_test.go: TestQuantileGuards
#[test]
fn quantile_guards() {
    let x = [1.0, 2.0, 3.0];
    for q in [-0.1, 1.1, f64::NAN] {
        approx(quantile(&x, q), f64::NAN, 0.0, "Quantile out of range");
    }
    approx(quantile(&[], 0.5), f64::NAN, 0.0, "Quantile of nothing");
    approx(quantile(&[9.0], 0.3), 9.0, 0.0, "Quantile of one value");
    approx(
        quantile(&[1.0, f64::NAN], 0.5),
        f64::NAN,
        0.0,
        "Quantile with NaN",
    );
}

// ports stats_test.go: TestQuantileDoesNotModifyInput
#[test]
fn quantile_does_not_modify_input() {
    let x = [5.0, 1.0, 4.0, 2.0, 3.0];
    let orig = x;
    quantile(&x, 0.5);
    assert_eq!(x, orig, "Quantile sorted the caller's slice in place");
}

// ports stats_test.go: TestDescribe
#[test]
fn describe_basic() {
    let x = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0];
    let s = describe(&x);
    assert!(
        s.n == 10 && s.nan == 0,
        "N/NaN = {}/{}; want 10/0",
        s.n,
        s.nan
    );
    approx(s.mean, 5.5, 1e-12, "Describe.Mean");
    approx(s.median, 5.5, 1e-12, "Describe.Median");
    approx(s.min, 1.0, 0.0, "Describe.Min");
    approx(s.max, 10.0, 0.0, "Describe.Max");
    approx(s.q1, 3.25, 1e-12, "Describe.Q1");
    approx(s.q3, 7.75, 1e-12, "Describe.Q3");
}

// ports stats_test.go: TestDescribeReportsNaNCountRatherThanHidingIt
#[test]
fn describe_reports_nan_count_rather_than_hiding_it() {
    let s = describe(&[1.0, f64::NAN, 3.0, f64::NAN, 5.0]);
    assert_eq!(s.nan, 2, "Describe.NaN");
    assert_eq!(s.n, 3, "Describe.N — N counts values actually used");
    approx(s.mean, 3.0, 1e-12, "Describe.Mean over the non-NaN values");
}

// ports stats_test.go: TestDescribeOfNothing
#[test]
fn describe_of_nothing() {
    let s = describe(&[]);
    assert!(s.n == 0 && s.nan == 0, "N/NaN = {}/{}", s.n, s.nan);
    for (name, v) in [
        ("Mean", s.mean),
        ("StdDev", s.std_dev),
        ("Min", s.min),
        ("Q1", s.q1),
        ("Median", s.median),
        ("Q3", s.q3),
        ("Max", s.max),
    ] {
        assert!(v.is_nan(), "Describe(nil).{name} = {v}; want NaN");
    }
    let s = describe(&[f64::NAN, f64::NAN]);
    assert!(
        s.n == 0 && s.nan == 2 && s.mean.is_nan(),
        "all-NaN Describe = {s:?}; want N=0 NaN=2 Mean=NaN"
    );
}

// ports stats_test.go: TestDropNaN
#[test]
fn drop_nan_basic() {
    let (clean, removed) = drop_nan(&[1.0, f64::NAN, 2.0, f64::NAN, 3.0]);
    assert_eq!(removed, 2);
    assert_eq!(clean, vec![1.0, 2.0, 3.0]);
    let (clean, removed) = drop_nan(&[]);
    assert!(clean.is_empty() && removed == 0);
}

// ports stats_test.go: TestPearson
#[test]
fn pearson_basic() {
    let x = [1.0, 2.0, 3.0, 4.0, 5.0];
    let perfect = pearson(&x, &[2.0, 4.0, 6.0, 8.0, 10.0]).unwrap();
    approx(perfect, 1.0, 1e-12, "Pearson of a perfect positive");
    let inverse = pearson(&x, &[10.0, 8.0, 6.0, 4.0, 2.0]).unwrap();
    approx(inverse, -1.0, 1e-12, "Pearson of a perfect negative");
    // Checked against numpy.corrcoef.
    let mixed = pearson(&x, &[2.0, 1.0, 4.0, 3.0, 5.0]).unwrap();
    approx(mixed, 0.8, 1e-9, "Pearson");
}

// ports stats_test.go: TestPearsonErrorsAndUndefinedCases
#[test]
fn pearson_errors_and_undefined_cases() {
    assert_eq!(pearson(&[1.0, 2.0], &[1.0]), Err(Error::LengthMismatch));
    assert_eq!(pearson(&[1.0], &[1.0]), Err(Error::Empty));
    let got = pearson(&[1.0, 1.0, 1.0], &[1.0, 2.0, 3.0]).unwrap();
    assert!(
        got.is_nan(),
        "Pearson against a constant column = {got}; want NaN, not 0"
    );
}

// ports stats_test.go: TestPearsonMissesANonLinearRelationship
#[test]
fn pearson_misses_a_non_linear_relationship() {
    let x = [-3.0, -2.0, -1.0, 0.0, 1.0, 2.0, 3.0];
    let y: Vec<f64> = x.iter().map(|v| v * v).collect();
    let p = pearson(&x, &y).unwrap();
    assert!(p.abs() <= 1e-9, "Pearson on a parabola = {p}; want ~0");
    let s = spearman(&x, &y).unwrap();
    assert!(s.abs() <= 1e-9, "Spearman on a parabola = {s}; want ~0");
}

// ports stats_test.go: TestSpearmanFindsMonotonicNonLinear
#[test]
fn spearman_finds_monotonic_non_linear() {
    let x = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
    let y: Vec<f64> = x.iter().map(|v| v * v * v).collect();
    let s = spearman(&x, &y).unwrap();
    approx(s, 1.0, 1e-12, "Spearman of a monotonic relationship");
    let p = pearson(&x, &y).unwrap();
    assert!(
        p < 0.99,
        "Pearson = {p}; expected it to be visibly below Spearman's 1"
    );
}

// ports stats_test.go: TestSpearmanAveragesTiedRanks
#[test]
fn spearman_averages_tied_ranks() {
    let r = super::spearman_sprk_test::ranks(&[1.0, 2.0, 2.0, 3.0]);
    for (got, want) in r.iter().zip([1.0, 2.5, 2.5, 4.0]) {
        approx(*got, want, 1e-12, "rank");
    }
    let s = spearman(&[1.0, 2.0, 2.0, 3.0], &[1.0, 2.0, 2.0, 3.0]).unwrap();
    approx(s, 1.0, 1e-12, "Spearman of identical tied series");
}

// ports stats_test.go: TestSpearmanErrors
#[test]
fn spearman_errors() {
    assert_eq!(spearman(&[1.0, 2.0], &[1.0]), Err(Error::LengthMismatch));
    assert_eq!(spearman(&[1.0], &[1.0]), Err(Error::Empty));
}

// ports stats_test.go: TestRadixSortDegenerateLengths
#[test]
fn radix_sort_degenerate_lengths() {
    for n in [0usize, 1] {
        let x = vec![42.0; n];
        let mut w = RankWork::default();
        w.prepare(n);
        let (skeys, packed) = w.sort_by_value_for_test(&x); // must not panic
        assert!(skeys.len() == n && packed.len() == n, "n={n}");
        if n == 1 {
            assert!(
                skeys[0] == rank_key(42.0) && packed[0] as u32 == 0,
                "n=1: skeys={skeys:?} packed={packed:?}"
            );
        }
    }
}

// ports stats_test.go: TestSortableBitsOrdersLikeFloats
#[test]
fn sortable_bits_orders_like_floats() {
    let vals = [
        f64::NEG_INFINITY,
        -1e308,
        -1.0,
        -0.5,
        -f64::from_bits(1),
        0.0,
        f64::from_bits(1),
        0.5,
        1.0,
        1e308,
        f64::INFINITY,
    ];
    for w in vals.windows(2) {
        let (a, b) = (sortable_bits(w[0]), sortable_bits(w[1]));
        assert!(
            a < b,
            "{} ({a:#x}) should sort below {} ({b:#x})",
            w[0],
            w[1]
        );
    }
    assert!(
        sortable_bits(f64::NAN) > sortable_bits(f64::INFINITY),
        "NaN did not sort above +Inf"
    );
    // -0 and +0 land on different keys here (the Go test only logs this);
    // the ranking's own key folds them, see rank_key.
    let _ = sortable_bits(-0.0) == sortable_bits(0.0);
}

// ports stats_test.go: TestMeanScaledGuards
#[test]
fn mean_scaled_guards() {
    const FAST: f64 = 1234.5;
    for (name, input) in [
        (
            "a NaN cannot be rescued by rescaling",
            vec![1.0, f64::NAN, 2.0],
        ),
        ("nor can an infinity", vec![1.0, f64::INFINITY, 2.0]),
        (
            "an all-zero series has no scale to divide by",
            vec![0.0, 0.0, 0.0],
        ),
    ] {
        let got = mean_scaled(&input, FAST);
        assert_eq!(got, FAST, "{name}: meanScaled returned {got}");
    }
}

// ports stats_test.go: TestMeanDoesNotOverflow
#[test]
fn mean_does_not_overflow() {
    let x = vec![f64::MAX / 2.0; 32];
    let got = mean(&x);
    let want = f64::MAX / 2.0;
    assert!(
        (got - want).abs() <= want * 1e-12,
        "Mean of 32 copies of MaxFloat64/2 = {got}, want {want}"
    );
    let y = [f64::MAX, f64::MAX, -f64::MAX, -f64::MAX];
    assert_eq!(mean(&y), 0.0, "Mean of two pairs that cancel");
}
