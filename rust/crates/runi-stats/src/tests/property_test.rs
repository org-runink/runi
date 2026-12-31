// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

// ports property_test.go
//
// testing/quick is ported as a seeded loop over the same generator shape
// (quick's []float64: up to 50 values, uniform magnitude to f64::MAX with a
// random sign) and the same MaxCount.

use super::{QUICK_SIZE, Rng};
use crate::summary::{radix_sort_keys, sorted_copy};
use crate::*;

const QCFG_MAX_COUNT: usize = 2000;

fn paired(r: &mut Rng, n: usize) -> (Vec<f64>, Vec<f64>) {
    let mut x = Vec::with_capacity(n);
    let mut y = Vec::with_capacity(n);
    for _ in 0..n {
        x.push(r.norm() * 1000.0);
        y.push(r.norm() * 1000.0);
    }
    (x, y)
}

// ports property_test.go: TestPropertyPearsonIsBounded
#[test]
fn property_pearson_is_bounded() {
    let mut r = Rng::new(1, 2);
    for _ in 0..2000 {
        let n = 2 + r.intn(200);
        let (x, y) = paired(&mut r, n);
        let Ok(got) = pearson(&x, &y) else { continue };
        if got.is_nan() {
            continue;
        }
        assert!(
            (-1.0000001..=1.0000001).contains(&got),
            "n={n}: Pearson = {got}, outside [-1,1]"
        );
    }
}

// ports property_test.go: TestPropertyCorrelationIsSymmetric
#[test]
fn property_correlation_is_symmetric() {
    let mut r = Rng::new(3, 4);
    for _ in 0..2000 {
        let n = 2 + r.intn(100);
        let (x, y) = paired(&mut r, n);
        let (a, b) = (pearson(&x, &y), pearson(&y, &x));
        assert_eq!(a.is_ok(), b.is_ok(), "n={n}: errors disagree");
        let (Ok(a), Ok(b)) = (a, b) else { continue };
        if a.is_nan() && b.is_nan() {
            continue;
        }
        assert!(
            (a - b).abs() <= 1e-12,
            "n={n}: Pearson(x,y)={a} but Pearson(y,x)={b}"
        );
    }
}

// ports property_test.go: TestPropertyPearsonIgnoresScaleAndOffset
#[test]
fn property_pearson_ignores_scale_and_offset() {
    let mut r = Rng::new(5, 6);
    for _ in 0..1000 {
        let n = 3 + r.intn(100);
        let (x, y) = paired(&mut r, n);
        let scale = 1.0 + r.float64() * 100.0;
        let shift = r.norm() * 50.0;
        let xs: Vec<f64> = x.iter().map(|v| v * scale + shift).collect();
        let (Ok(a), Ok(b)) = (pearson(&x, &y), pearson(&xs, &y)) else {
            continue;
        };
        if a.is_nan() || b.is_nan() {
            continue;
        }
        assert!(
            (a - b).abs() <= 1e-9,
            "n={n} scale={scale} shift={shift}: {a} became {b}"
        );
    }
}

// ports property_test.go: TestPropertySpearmanIsRankOnly
#[test]
fn property_spearman_is_rank_only() {
    let mut r = Rng::new(7, 8);
    for _ in 0..1000 {
        let n = 3 + r.intn(100);
        let (x, y) = paired(&mut r, n);
        let mono: Vec<f64> = x.iter().map(|v| (v / 500.0).sinh()).collect();
        let (Ok(a), Ok(b)) = (spearman(&x, &y), spearman(&mono, &y)) else {
            continue;
        };
        if a.is_nan() || b.is_nan() {
            continue;
        }
        assert!(
            (a - b).abs() <= 1e-9,
            "n={n}: a monotone transform changed Spearman: {a} -> {b}"
        );
    }
}

// ports property_test.go: TestPropertyRanksSumIsInvariant
#[test]
fn property_ranks_sum_is_invariant() {
    let mut r = Rng::new(9, 10);
    for _ in 0..2000 {
        let n = 1 + r.intn(300);
        let x: Vec<f64> = (0..n).map(|_| r.intn(10) as f64).collect();
        let sum: f64 = super::spearman_sprk_test::ranks(&x).iter().sum();
        let want = n as f64 * (n + 1) as f64 / 2.0;
        assert!(
            (sum - want).abs() <= 1e-6,
            "n={n}: ranks sum to {sum}, want {want}"
        );
    }
}

// ports property_test.go: TestPropertyBenjaminiHochbergIsMonotone
#[test]
fn property_benjamini_hochberg_is_monotone() {
    let mut r = Rng::new(11, 12);
    for _ in 0..2000 {
        let n = 1 + r.intn(200);
        let p: Vec<f64> = (0..n).map(|_| r.float64()).collect();
        let (_, reject) = benjamini_hochberg(&p, 0.05);
        for a in 0..n {
            for b in 0..n {
                assert!(
                    !(p[a] < p[b] && reject[b] && !reject[a]),
                    "p={} rejected but smaller p={} was not",
                    p[b],
                    p[a]
                );
            }
        }
    }
}

// ports property_test.go: TestPropertyMeanLiesWithinTheData
#[test]
fn property_mean_lies_within_the_data() {
    let mut r = Rng::new(13, 14);
    for _ in 0..QCFG_MAX_COUNT {
        let n = r.intn(QUICK_SIZE);
        let xs: Vec<f64> = (0..n).map(|_| r.quick_float64()).collect();
        let (clean, _) = drop_nan(&xs);
        if clean.is_empty() || clean.iter().any(|v| v.is_infinite()) {
            continue;
        }
        let m = mean(&clean);
        assert!(
            m >= min(&clean) - 1e-9 && m <= max(&clean) + 1e-9,
            "mean {m} outside the data {clean:?}"
        );
    }
}

/// testing/quick's float generator never produces a value this test needs;
/// the awkward ones are listed explicitly, as in the Go test.
fn awkward() -> [f64; 14] {
    [
        0.0,
        -0.0,
        1.0,
        -1.0,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::from_bits(1),
        -f64::from_bits(1),
        f64::MAX,
        -f64::MAX,
        1e-308,
        -1e-308,
        0.1,
        -0.1,
    ]
}

/// The total order sort.Float64s gives non-NaN input, as values.
fn sort_floats(v: &mut [f64]) {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
}

// ports property_test.go: TestPropertyRadixOrderingMatchesComparisonOrdering
#[test]
fn property_radix_ordering_matches_comparison_ordering() {
    let mut r = Rng::new(501, 502);
    let aw = awkward();
    for _ in 0..3000 {
        let n = 1 + r.intn(300);
        let x: Vec<f64> = (0..n)
            .map(|_| match r.intn(3) {
                0 => aw[r.intn(aw.len())],
                1 => r.norm() * 10f64.powi(r.intn(60) as i32 - 30),
                _ => (r.intn(20) as i64 - 10) as f64,
            })
            .collect();
        let mut want = x.clone();
        sort_floats(&mut want);
        let before = x.clone();
        let got = sorted_copy(&x).expect("sortedCopy reported a NaN in input that has none");
        for j in 0..n {
            assert!(
                got[j] == want[j],
                "n={n} position {j}: radix gave {}, comparison gave {}",
                got[j],
                want[j]
            );
        }
        for j in 1..got.len() {
            assert!(got[j] >= got[j - 1], "n={n}: out of order at {j}");
        }
        assert!(
            same_multiset(&before, &got),
            "n={n}: the sorted copy is not a permutation of the input"
        );
        for j in 0..n {
            assert_eq!(
                x[j].to_bits(),
                before[j].to_bits(),
                "input was modified at {j}"
            );
        }
    }
}

// ports property_test.go: TestPropertyQuantilesAgreeWithQuantile
#[test]
fn property_quantiles_agree_with_quantile() {
    let mut r = Rng::new(503, 504);
    for _ in 0..2000 {
        let n = 1 + r.intn(200);
        let x: Vec<f64> = (0..n).map(|_| r.norm() * 100.0).collect();
        let qs: Vec<f64> = (0..1 + r.intn(6)).map(|_| r.float64()).collect();
        let got = quantiles(&x, &qs);
        assert_eq!(got.len(), qs.len());
        for (j, &q) in qs.iter().enumerate() {
            let want = quantile(&x, q);
            assert!(
                got[j] == want,
                "q={q}: Quantiles gave {}, Quantile gave {want}",
                got[j]
            );
        }
    }
}

// ports property_test.go: TestPropertyQuantilesNaNAndRangeRules
#[test]
fn property_quantiles_nan_and_range_rules() {
    let x = [1.0, 2.0, 3.0, 4.0];
    for q in quantiles(&[1.0, 2.0, 3.0, 4.0, f64::NAN], &[0.5, 0.9]) {
        assert!(q.is_nan(), "a NaN in the data gave a quantile of {q}");
    }
    let got = quantiles(&x, &[-0.1, 0.5, 1.1, f64::NAN]);
    assert!(
        got[0].is_nan() && got[2].is_nan() && got[3].is_nan(),
        "out-of-range q gave {got:?}"
    );
    assert!(
        !got[1].is_nan(),
        "a valid q beside an invalid one came back NaN"
    );
    let e = quantiles(&[], &[0.5]);
    assert!(
        e.len() == 1 && e[0].is_nan(),
        "empty input should give one NaN"
    );
}

/// Same values with the same multiplicities, compared by bits.
fn same_multiset(a: &[f64], b: &[f64]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut x: Vec<u64> = a.iter().map(|v| v.to_bits()).collect();
    let mut y: Vec<u64> = b.iter().map(|v| v.to_bits()).collect();
    x.sort_unstable();
    y.sort_unstable();
    x == y
}

// ports property_test.go: TestZeroSignInOrdering
#[test]
fn zero_sign_in_ordering() {
    let got = sorted_copy(&[1.0, -0.0, 0.0, -1.0]).unwrap();
    assert_eq!(got.len(), 4);
    assert!(
        got[0] == -1.0 && got[3] == 1.0,
        "the extremes moved: {got:?}"
    );
    assert!(
        got[1] == 0.0 && got[2] == 0.0,
        "zeroes not in the middle: {got:?}"
    );
    assert!(
        got[1].is_sign_negative() && !got[2].is_sign_negative(),
        "expected -0 then +0, got {got:?}"
    );
}

/// The naive oracle: sort with the standard library, then interpolate.
fn reference_quantile(x: &[f64], q: f64) -> f64 {
    if x.is_empty() || !(0.0..=1.0).contains(&q) || x.iter().any(|v| v.is_nan()) {
        return f64::NAN;
    }
    let mut s = x.to_vec();
    sort_floats(&mut s);
    if s.len() == 1 {
        return s[0];
    }
    let pos = q * (s.len() - 1) as f64;
    let (lo, hi) = (pos.floor() as usize, pos.ceil() as usize);
    if lo == hi {
        return s[lo];
    }
    let frac = pos - lo as f64;
    s[lo] * (1.0 - frac) + s[hi] * frac
}

// ports property_test.go: TestPropertyQuantilesMatchASortedReference
#[test]
fn property_quantiles_match_a_sorted_reference() {
    let mut r = Rng::new(505, 506);
    for i in 0..4000 {
        let n = 1 + r.intn(400);
        let case = r.intn(4);
        let x: Vec<f64> = match case {
            0 => vec![r.norm(); n],
            1 => (0..n).map(|j| j as f64).collect(),
            2 => (0..n).map(|j| (n - j) as f64).collect(),
            _ => (0..n).map(|_| r.norm() * 1000.0).collect(),
        };
        let mut count = 1 + r.intn(3);
        if r.intn(4) == 0 {
            count = 17 + r.intn(8);
        }
        let qs: Vec<f64> = (0..count).map(|_| r.float64()).collect();
        let got = quantiles(&x, &qs);
        for (j, &q) in qs.iter().enumerate() {
            let want = reference_quantile(&x, q);
            assert!(
                (got[j] - want).abs() <= 1e-9 * (1.0 + want.abs()),
                "case {case} (iter {i}) n={n} q={q}: got {}, a sorted reference gives {want}",
                got[j]
            );
        }
    }
}

// ports property_test.go: TestQuantilesFallBackOnADegenerateColumn
#[test]
fn quantiles_fall_back_on_a_degenerate_column() {
    let n = 5000;
    let mut x = vec![7.0; n];
    for q in quantiles(&x, &[0.0, 0.25, 0.5, 0.99, 1.0]) {
        assert_eq!(q, 7.0, "every value is 7");
    }
    x[0] = -1.0;
    x[1] = -1.0;
    x[n - 1] = 100.0;
    assert_eq!(quantiles(&x, &[0.0])[0], -1.0, "min");
    assert_eq!(quantiles(&x, &[1.0])[0], 100.0, "max");
}

// ports property_test.go: TestManyQuantilesTakeTheSortPath
#[test]
fn many_quantiles_take_the_sort_path() {
    let mut r = Rng::new(507, 508);
    let x: Vec<f64> = (0..2000).map(|_| r.norm()).collect();
    let qs: Vec<f64> = (0..25).map(|i| f64::from(i) / 24.0).collect(); // > selectCutoff
    let got = quantiles(&x, &qs);
    for (i, &q) in qs.iter().enumerate() {
        let want = reference_quantile(&x, q);
        assert!(
            (got[i] - want).abs() <= 1e-9,
            "q={q}: got {}, want {want}",
            got[i]
        );
    }
    for w in got.windows(2) {
        assert!(
            w[1] >= w[0],
            "quantiles are not monotone: {} then {}",
            w[0],
            w[1]
        );
    }
}

// ports property_test.go: TestSortedCopyRejectsNaN
#[test]
fn sorted_copy_rejects_nan() {
    assert!(sorted_copy(&[1.0, f64::NAN, 2.0]).is_none());
    assert_eq!(sorted_copy(&[1.0]), Some(vec![1.0]));
    assert_eq!(sorted_copy(&[]), Some(vec![]));
}

// ports property_test.go: TestRadixSortKeysShortInput
#[test]
fn radix_sort_keys_short_input() {
    for input in [vec![], vec![42u64]] {
        let mut got = input.clone();
        radix_sort_keys(&mut got);
        assert_eq!(got, input, "a {}-element slice was reordered", input.len());
    }
}
