// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

// ports fastpath_test.go (TestQuantileAllocations lives in
// tests/allocations.rs, which needs its own counting global allocator).

use super::{Rng, same_or_both_nan};
use crate::summary::SMALL_QUANTILE;
use crate::*;

// ports fastpath_test.go: TestSlopeIsTrendsSlopeBitForBit
#[test]
fn slope_is_trends_slope_bit_for_bit() {
    let mut r = Rng::new(41, 42);
    let same = |y: &[f64]| {
        let (got, want) = (slope(y), trend(y).slope);
        assert!(
            got.to_bits() == want.to_bits() || (got.is_nan() && want.is_nan()),
            "n={}: Slope={got} Trend.Slope={want}",
            y.len()
        );
    };
    for n in 0..4 {
        same(&vec![0.0; n]);
    }
    same(&[1.0, f64::NAN, 3.0]);
    same(&[f64::MAX, -f64::MAX, f64::MAX, -f64::MAX]); // the overflow fallback
    for _ in 0..5000 {
        let n = 2 + r.intn(400);
        let off = [0.0, 1e9, -1e15][r.intn(3)];
        let y: Vec<f64> = (0..n)
            .map(|j| off + j as f64 * (r.float64() - 0.5) + r.norm())
            .collect();
        same(&y);
    }
}

// ports fastpath_test.go: TestQuantileMatchesQuantiles
#[test]
fn quantile_matches_quantiles() {
    let mut r = Rng::new(43, 44);
    let qs = [0.0, 0.25, 0.5, 0.75, 1.0, 0.1, 0.999, -0.1, 1.1, f64::NAN];
    for _ in 0..20000 {
        let n = r.intn(2 * SMALL_QUANTILE);
        let mut x: Vec<f64> = (0..n).map(|_| (r.norm() * 4.0).round() / 2.0).collect();
        if n > 0 && r.intn(20) == 0 {
            let at = r.intn(n);
            x[at] = f64::NAN;
        }
        let mut q = qs[r.intn(qs.len())];
        if r.intn(3) == 0 {
            q = r.float64();
        }
        let (got, want) = (quantile(&x, q), quantiles(&x, &[q])[0]);
        assert!(
            same_or_both_nan(got, want),
            "n={n} q={q}: Quantile={got} Quantiles={want}"
        );
    }
    for n in [5, 3 * SMALL_QUANTILE] {
        let x: Vec<f64> = (0..n).map(|j| (n - j) as f64).collect();
        median(&x);
        for (j, &v) in x.iter().enumerate() {
            assert_eq!(v, (n - j) as f64, "n={n}: Median reordered its input");
        }
    }
}
