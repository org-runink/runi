// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! ports welford_test.go

use super::{Rng, rel_err};
use crate::Welford;

/// The textbook reference: the mean first, then the squared deviations.
pub(crate) fn two_pass(xs: &[f64]) -> (f64, f64) {
    let mut mean = 0.0;
    for &x in xs {
        mean += x;
    }
    mean /= xs.len() as f64;
    let mut v = 0.0;
    for &x in xs {
        v += (x - mean) * (x - mean);
    }
    (mean, v / (xs.len() - 1) as f64)
}

// ports welford_test.go: TestWelfordKnownAnswer
#[test]
fn welford_known_answer() {
    // 2 4 4 4 5 5 7 9: mean 5, Σ squared deviations 32, sample variance
    // 32/7, population variance 4. After 2 4 4 4: mean 3.5, m2 3.
    let mut w = Welford::default();
    for (i, x) in [2.0, 4.0, 4.0, 4.0].into_iter().enumerate() {
        w.add(x);
        if i == 3 {
            assert!(w.mean() == 3.5 && (w.m2 - 3.0).abs() <= 1e-15, "{w:?}");
        }
    }
    for x in [5.0, 5.0, 7.0, 9.0] {
        w.add(x);
    }
    assert!(w.n() == 8 && w.mean() == 5.0);
    assert!(rel_err(w.variance(), 32.0 / 7.0) <= 1e-15 && rel_err(w.pop_variance(), 4.0) <= 1e-15);
    assert!(rel_err(w.std_dev(), (32.0f64 / 7.0).sqrt()) <= 1e-15);
}

// ports welford_test.go: TestWelfordEmptyAndSingle
#[test]
fn welford_empty_and_single() {
    let mut w = Welford::default();
    assert!(
        w.mean().is_nan()
            && w.variance().is_nan()
            && w.pop_variance().is_nan()
            && w.std_dev().is_nan()
    );
    w.add(42.0);
    assert!(
        w.mean() == 42.0
            && w.pop_variance() == 0.0
            && w.variance().is_nan()
            && w.std_dev().is_nan()
    );
}

// ports welford_test.go: TestWelfordMatchesTwoPass
#[test]
fn welford_matches_two_pass() {
    let mut r = Rng::new(11, 12);
    for trial in 0..50 {
        let n = 2 + r.intn(5000);
        let mut w = Welford::default();
        let xs: Vec<f64> = (0..n).map(|_| 100.0 * r.norm() + 37.0).collect();
        for &x in &xs {
            w.add(x);
        }
        let (m, v) = two_pass(&xs);
        assert!(
            rel_err(w.mean(), m) <= 1e-12 && rel_err(w.variance(), v) <= 1e-12,
            "trial {trial}"
        );
    }
}

// ports welford_test.go: TestWelfordLargeOffset
#[test]
fn welford_large_offset() {
    let offset = 1e9;
    let mut r = Rng::new(13, 14);
    let mut w = Welford::default();
    let (mut sum, mut sum_sq) = (0.0f64, 0.0f64);
    let xs: Vec<f64> = (0..1000).map(|_| offset + r.norm()).collect();
    for &x in &xs {
        w.add(x);
        sum += x;
        sum_sq += x * x;
    }
    let (_, want) = two_pass(&xs);
    let n = xs.len() as f64;
    let naive = (sum_sq - sum * sum / n) / (n - 1.0);
    assert!(
        rel_err(naive, want) >= 0.5,
        "naive {naive} against {want}: no cancellation exposed"
    );
    assert!(
        rel_err(w.variance(), want) <= 1e-6,
        "welford {} two-pass {want}",
        w.variance()
    );
    assert!(rel_err(w.mean(), offset) <= 1e-9);
}

// ports welford_test.go: TestWelfordMergeAnySplit
#[test]
fn welford_merge_any_split() {
    let mut r = Rng::new(15, 16);
    for trial in 0..2000 {
        let n = r.intn(300);
        let scale = 10f64.powi(r.intn(12) as i32 - 4);
        let mut whole = Welford::default();
        let mut parts = [Welford::default(); 3];
        let cut1 = r.intn(n + 1);
        let cut2 = cut1 + r.intn(n - cut1 + 1);
        for i in 0..n {
            let x = scale * (r.norm() + r.intn(3) as f64);
            whole.add(x);
            parts[if i < cut1 {
                0
            } else if i < cut2 {
                1
            } else {
                2
            }]
            .add(x);
        }
        let mut a = parts[0];
        a.merge(&parts[1]);
        a.merge(&parts[2]);
        let mut b = parts[2];
        b.merge(&parts[0]);
        b.merge(&parts[1]);
        for m in [a, b] {
            assert_eq!(m.n(), whole.n(), "trial {trial}");
            if n == 0 {
                continue;
            }
            assert!(
                (m.mean() - whole.mean()).abs() <= 1e-12 * (whole.mean().abs() + scale),
                "trial {trial}"
            );
            if n > 1 {
                assert!(
                    rel_err(m.variance(), whole.variance()) <= 1e-10,
                    "trial {trial}"
                );
            }
        }
    }
}

// ports welford_test.go: TestWelfordMergeEdges
#[test]
fn welford_merge_edges() {
    let (mut w, mut o) = (Welford::default(), Welford::default());
    o.add(f64::NAN);
    w.merge(&o); // empty into empty carries the skip count
    assert!(w.n() == 0 && w.skipped() == 1);
    o.add(3.0);
    o.add(5.0);
    w.merge(&o); // non-empty into empty is a copy
    assert!(w.n() == 2 && w.mean() == 4.0 && w.variance() == 2.0 && w.skipped() == 2);
    w.merge(&Welford::default());
    assert!(w.n() == 2 && w.mean() == 4.0 && w.variance() == 2.0);
    // {3,5} with {6,10}: mean 6, sample variance 26/3.
    let mut p = Welford::default();
    p.add(6.0);
    p.add(10.0);
    w.merge(&p);
    assert!(w.mean() == 6.0 && rel_err(w.variance(), 26.0 / 3.0) <= 1e-15);
}

// ports welford_test.go: TestWelfordSkipsNonFinite
#[test]
fn welford_skips_non_finite() {
    let mut w = Welford::default();
    for x in [1.0, f64::NAN, f64::INFINITY, 3.0, f64::NEG_INFINITY] {
        w.add(x);
    }
    assert!(w.n() == 2 && w.skipped() == 3 && w.mean() == 2.0);
    w.reset();
    assert_eq!(w, Welford::default());
}

// ports welford_test.go: TestWelfordNearFloatLimit
#[test]
fn welford_near_float_limit() {
    let (mut w, mut a, mut b) = (Welford::default(), Welford::default(), Welford::default());
    w.add(f64::MAX);
    w.add(-f64::MAX);
    a.add(f64::MAX);
    b.add(-f64::MAX);
    a.merge(&b);
    for (name, s) in [("add", w), ("merge", a)] {
        assert!(
            s.mean() == 0.0 && s.variance() == f64::INFINITY,
            "{name}: {s:?}"
        );
    }
    // The unguarded update, for comparison: it is what the guard prevents.
    let (mut mean, mut m2) = (f64::MAX, 0.0f64);
    let d = -f64::MAX - mean;
    mean += d / 2.0;
    m2 += d * (-f64::MAX - mean);
    assert!(m2 < 0.0, "unguarded m2 {m2}: the inputs no longer overflow");
}
