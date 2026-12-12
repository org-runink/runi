// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

// ports significance_test.go

use super::Rng;
use crate::significance::{beta_fraction, incomplete_beta, pearson_or_nan};
use crate::*;

// ports significance_test.go: TestTwoSidedPAgainstPublishedCriticalValues
#[test]
fn two_sided_p_against_published_critical_values() {
    for (df, crit, alpha) in [
        (1, 12.706, 0.05),
        (10, 2.228, 0.05),
        (18, 2.101, 0.05),
        (20, 2.086, 0.05),
        (30, 2.042, 0.05),
        (60, 2.000, 0.05),
        (120, 1.980, 0.05),
        (1, 63.657, 0.01),
        (10, 3.169, 0.01),
        (18, 2.878, 0.01),
        (20, 2.845, 0.01),
        (30, 2.750, 0.01),
        (60, 2.660, 0.01),
        (120, 2.617, 0.01),
    ] {
        let got = two_sided_p(crit, df);
        let rel = (got - alpha).abs() / alpha;
        assert!(
            rel <= 0.01,
            "TwoSidedP({crit}, df={df}) = {got:.10}, want ≈ {alpha}"
        );
    }
}

// ports significance_test.go: TestTwoSidedPAgainstReferenceValues
// (scipy.stats.t.sf * 2, copied from the Go test).
#[test]
fn two_sided_p_against_reference_values() {
    for (t, df, want) in [
        (1.0, 5, 0.363217467649),
        (0.5, 18, 0.623132457297),
        (3.0, 18, 0.00768541214031),
        (2.228, 10, 0.0500117718171),
        (2.086, 20, 0.0499963544574),
        (2.750, 30, 0.00999989452693),
        (25.9408190555, 18, 1.0375193824e-15),
    ] {
        let got = two_sided_p(t, df);
        let rel = (got - want).abs() / want;
        assert!(
            rel <= 1e-9,
            "TwoSidedP({t}, df={df}) = {got:.12e}, want {want:.12e}"
        );
    }
}

// ports significance_test.go: TestTwoSidedPProperties
#[test]
fn two_sided_p_properties() {
    let got = two_sided_p(0.0, 18);
    assert!((got - 1.0).abs() <= 1e-12, "P(|T| >= 0) = {got}, want 1");
    for tv in [0.25, 1.0, 2.5, 7.0] {
        for df in [1, 5, 18, 200] {
            let (a, b) = (two_sided_p(tv, df), two_sided_p(-tv, df));
            assert!(
                (a - b).abs() <= 1e-15,
                "not symmetric at t={tv} df={df}: {a} vs {b}"
            );
        }
    }
    let mut prev = 1.0;
    let mut tv = 0.0;
    while tv < 8.0 {
        let p = two_sided_p(tv, 18);
        assert!(p <= prev + 1e-15, "tail increased with |t| at t={tv}");
        prev = p;
        tv += 0.1;
    }
    let got = two_sided_p(1.959964, 1_000_000);
    assert!(
        (got - 0.05).abs() <= 1e-5,
        "at large df the t tail must approach the normal tail; got {got}"
    );
    for (t, df, want) in [
        (5.0, 0, 1.0),
        (f64::NAN, 18, 1.0),
        (f64::INFINITY, 18, 0.0),
        (f64::NEG_INFINITY, 3, 0.0),
    ] {
        assert_eq!(two_sided_p(t, df), want, "TwoSidedP({t}, {df})");
    }
}

// ports significance_test.go: TestIncompleteBeta
#[test]
fn incomplete_beta_identities() {
    for x in [0.1, 0.25, 0.5, 0.75, 0.9] {
        let got = incomplete_beta(1.0, 1.0, x);
        assert!((got - x).abs() <= 1e-14, "I_{x}(1,1) = {got}, want {x}");
    }
    for x in [0.2, 0.6, 0.95] {
        let got = incomplete_beta(2.0, 1.0, x);
        assert!((got - x * x).abs() <= 1e-13, "I_{x}(2,1) = {got}");
        let (got, want) = (incomplete_beta(1.0, 2.0, x), 2.0 * x - x * x);
        assert!(
            (got - want).abs() <= 1e-13,
            "I_{x}(1,2) = {got}, want {want}"
        );
    }
    for a in [0.5, 1.0, 3.0, 9.0, 50.0] {
        let got = incomplete_beta(a, a, 0.5);
        assert!((got - 0.5).abs() <= 1e-13, "I_0.5({a},{a}) = {got}");
    }
    for x in [0.05, 0.3, 0.7, 0.99] {
        let (l, r) = (
            incomplete_beta(3.0, 7.0, x),
            1.0 - incomplete_beta(7.0, 3.0, 1.0 - x),
        );
        assert!(
            (l - r).abs() <= 1e-13,
            "reflection disagrees at x={x}: {l} vs {r}"
        );
    }
    assert!(
        incomplete_beta(2.0, 3.0, 0.0) == 0.0 && incomplete_beta(2.0, 3.0, 1.0) == 1.0,
        "I_0 must be 0 and I_1 must be 1"
    );
}

// ports significance_test.go: TestBenjaminiHochbergAgainstReference
// (scipy.stats.false_discovery_control, copied from the Go test).
#[test]
fn benjamini_hochberg_against_reference() {
    type Case = (&'static str, Vec<f64>, Vec<f64>, Vec<bool>);
    let cases: [Case; 4] = [
        (
            "ten-hypothesis family",
            vec![
                0.001, 0.008, 0.039, 0.041, 0.042, 0.06, 0.074, 0.205, 0.212, 0.216,
            ],
            vec![
                0.01,
                0.04,
                0.084,
                0.084,
                0.084,
                0.1,
                0.105714285714,
                0.216,
                0.216,
                0.216,
            ],
            vec![
                true, true, false, false, false, false, false, false, false, false,
            ],
        ),
        (
            "monotone downward",
            vec![0.01, 0.02, 0.03, 0.9],
            vec![0.04, 0.04, 0.04, 0.9],
            vec![true, true, true, false],
        ),
        ("ties", vec![0.04; 5], vec![0.04; 5], vec![true; 5]),
        (
            "clamped to one",
            vec![0.9, 0.95],
            vec![0.95, 0.95],
            vec![false, false],
        ),
    ];
    for (name, p, wq, wrej) in cases {
        let (q, rej) = benjamini_hochberg(&p, 0.05);
        for i in 0..p.len() {
            assert!(
                (q[i] - wq[i]).abs() <= 1e-10 && rej[i] == wrej[i],
                "{name} [{i}] q={:.12} reject={}, want q={:.12} reject={}",
                q[i],
                rej[i],
                wq[i],
                wrej[i]
            );
        }
    }
}

// ports significance_test.go: TestBenjaminiHochbergIsMonotoneAndBounded
#[test]
fn benjamini_hochberg_is_monotone_and_bounded() {
    let mut rng = Rng::new(7, 0);
    let p: Vec<f64> = (0..200).map(|_| rng.float64()).collect();
    let (q, _) = benjamini_hochberg(&p, 0.05);
    for i in 0..p.len() {
        assert!(
            q[i] >= p[i] - 1e-12 && q[i] <= 1.0,
            "q[{i}]={} out of [p, 1] for p={}",
            q[i],
            p[i]
        );
        for j in 0..p.len() {
            assert!(
                !(p[i] < p[j] && q[i] > q[j] + 1e-12),
                "not monotone: p={}→{} but p={}→{}",
                p[i],
                q[i],
                p[j],
                q[j]
            );
        }
    }
    let (q, rej) = benjamini_hochberg(&[], 0.05);
    assert!(
        q.is_empty() && rej.is_empty(),
        "an empty family must give empty output"
    );
    assert!(
        benjamini_hochberg(&[0.01], 0.0).1[0],
        "alpha 0 must mean DefaultAlpha"
    );
    assert!(
        !benjamini_hochberg(&[0.06], 2.0).1[0],
        "alpha 2 must mean DefaultAlpha"
    );
}

// ports significance_test.go: TestBenjaminiHochbergHoldsTheFDRUnderTheNull
#[test]
fn benjamini_hochberg_holds_the_fdr_under_the_null() {
    let mut rng = Rng::new(20260912, 0);
    const FAMILIES: usize = 2000;
    const M: usize = 45;
    let (mut raw, mut corrected) = (0, 0);
    for _ in 0..FAMILIES {
        let p: Vec<f64> = (0..M).map(|_| rng.float64()).collect();
        if p.iter().any(|&v| v <= 0.05) {
            raw += 1;
        }
        let (_, rej) = benjamini_hochberg(&p, 0.05);
        if rej.iter().any(|&r| r) {
            corrected += 1;
        }
    }
    assert!(
        raw as f64 / FAMILIES as f64 >= 0.8,
        "fixture not exercising the problem: raw flagged {raw}/{FAMILIES}"
    );
    let rate = corrected as f64 / FAMILIES as f64;
    assert!(
        rate <= 0.10,
        "BH flagged {:.1}% of all-null families; want near 5%",
        rate * 100.0
    );
}

// ports significance_test.go: TestTrendAgainstReferenceValues
// (scipy.stats.linregress, copied from the Go test).
#[test]
fn trend_against_reference_values() {
    let rising = [
        2.0, 4.0, 5.0, 4.0, 5.0, 7.0, 8.0, 9.0, 8.0, 10.0, 12.0, 11.0, 13.0, 14.0, 13.0, 16.0,
        17.0, 16.0, 19.0, 20.0,
    ];
    let got = trend(&rising);
    for (name, g, want) in [
        ("slope", got.slope, 0.886466165414),
        ("stderr", got.std_err, 0.034172635934),
        ("t", got.t, 25.9408190555),
        ("p", got.p, 1.0375193824e-15),
    ] {
        let rel = (g - want).abs() / want.abs();
        assert!(rel <= 1e-9, "{name} = {g:.12e}, want {want:.12e}");
    }
    assert!(
        got.rising(DEFAULT_ALPHA) && !got.falling(DEFAULT_ALPHA),
        "a significant rise must be Rising and not Falling"
    );

    let flat = trend(&[
        5.0, 4.0, 6.0, 5.0, 6.0, 4.0, 5.0, 6.0, 4.0, 5.0, 6.0, 5.0, 4.0, 6.0, 5.0, 4.0, 6.0, 5.0,
        4.0, 5.0,
    ]);
    assert!(
        (flat.slope - (-0.0105263157895)).abs() <= 1e-12 && (flat.p - 0.742624967433).abs() <= 1e-9,
        "flat series: slope {:.12} p {:.12}",
        flat.slope,
        flat.p
    );
    assert!(
        !flat.rising(DEFAULT_ALPHA) && !flat.falling(DEFAULT_ALPHA),
        "a non-zero slope with no evidence must be neither rising nor falling"
    );
    let falling = trend(&[9.0, 8.0, 8.0, 7.0, 6.0, 6.0, 5.0, 4.0, 4.0, 3.0]);
    assert!(
        falling.falling(DEFAULT_ALPHA),
        "a clear fall must be Falling: {falling:?}"
    );
}

// ports significance_test.go: TestTrendDegenerateInputs
#[test]
fn trend_degenerate_inputs() {
    let got = trend(&[]);
    assert!(got.p == 1.0 && got.slope == 0.0, "empty: {got:?}");
    let got = trend(&[1.0, 2.0]);
    assert_eq!(
        got.p, 1.0,
        "two points have no residual to test against: {got:?}"
    );
    let got = trend(&[3.0; 6]);
    assert!(got.slope == 0.0 && got.p == 1.0, "constant: {got:?}");
    let got = trend(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
    assert!(
        got.p == 0.0 && got.slope == 1.0 && got.t == f64::INFINITY,
        "exact rising line: {got:?}"
    );
    let got = trend(&[6.0, 5.0, 4.0, 3.0]);
    assert!(
        got.p == 0.0 && got.t == f64::NEG_INFINITY,
        "exact falling line: {got:?}"
    );
}

// ports significance_test.go: TestCorrelateRefusesWhatItCannotAnswer
#[test]
fn correlate_refuses_what_it_cannot_answer() {
    let short = [1.0, 2.0, 3.0, 4.0, 5.0];
    assert!(
        correlate(&short, &short).is_none(),
        "below MinCorrelationSamples must be refused"
    );
    let constant = [0.0; 30];
    let ramp: Vec<f64> = (0..30).map(f64::from).collect();
    assert!(
        correlate(&constant, &ramp).is_none(),
        "a constant series has no correlation to report"
    );
    assert!(
        pearson_or_nan(&[1.0, 2.0], &[1.0]).is_nan() && pearson_or_nan(&[], &[]).is_nan(),
        "mismatched or too-short input must be NaN"
    );
}

// ports significance_test.go: TestCorrelateAlignsOnTheLeadingWindow
#[test]
fn correlate_aligns_on_the_leading_window() {
    let b: Vec<f64> = (0..40).map(|i| f64::from(i % 7)).collect();
    let a: Vec<f64> = b[..25].iter().map(|v| 2.0 * v + 1.0).collect();
    let c = correlate(&a, &b);
    let ok = matches!(c, Some(c) if c.n == 25 && (c.r - 1.0).abs() <= 1e-12 && c.p == 0.0 && c.significant);
    assert!(ok, "perfect linear relation over 25 aligned points: {c:?}");
}

// ports significance_test.go: TestCorrelationPValue
#[test]
fn correlation_p_value_table() {
    for (r, n, want) in [
        (0.5, 2, 1.0),
        (f64::NAN, 30, 1.0),
        (1.0, 30, 0.0),
        (-1.2, 30, 0.0),
        (0.0, 30, 1.0),
    ] {
        let got = correlation_p_value(r, n);
        assert!(
            (got - want).abs() <= 1e-12,
            "CorrelationPValue({r}, {n}) = {got}, want {want}"
        );
    }
    let want = two_sided_p(0.5 * 18f64.sqrt() / 0.75f64.sqrt(), 18);
    let got = correlation_p_value(0.5, 20);
    assert!(
        (got - want).abs() <= 1e-15 && (got - 0.0247696).abs() <= 1e-6,
        "r=0.5 n=20: p = {got}, want {want}"
    );
}

// ports significance_test.go: TestAdjustKeepsRealPairsAndDropsNoise
#[test]
fn adjust_keeps_real_pairs_and_drops_noise() {
    let mut rng = Rng::new(3, 0);
    const N: usize = 60;
    let mut series: Vec<Vec<f64>> = (0..10)
        .map(|_| (0..N).map(|_| rng.norm()).collect())
        .collect();
    let (head, tail) = series.split_at_mut(1);
    for (s1, &s0) in tail[0].iter_mut().zip(&head[0]) {
        *s1 = s0 + 0.3 * rng.norm(); // planted
    }
    let mut cs = Vec::new();
    let mut planted = 0;
    for i in 0..series.len() {
        for k in i + 1..series.len() {
            let c = correlate(&series[i], &series[k]).expect("unexpected refusal");
            if i == 0 && k == 1 {
                planted = cs.len();
            }
            cs.push(c);
        }
    }
    adjust(&mut cs, DEFAULT_ALPHA);
    let mut kept = 0;
    for (i, c) in cs.iter().enumerate() {
        assert!(c.q >= c.p - 1e-12, "q below p at {i}");
        if c.significant {
            kept += 1;
        }
    }
    assert!(
        cs[planted].significant,
        "the planted relationship did not survive: {:?}",
        cs[planted]
    );
    assert!(
        kept <= 2,
        "{kept} of {} pairs kept; only the planted one is real",
        cs.len()
    );
}

// ports significance_test.go: TestBetaFractionGuardsAZeroDenominator
#[test]
fn beta_fraction_guards_a_zero_denominator() {
    let got = beta_fraction(1.0, 1.0, 1.0);
    assert!(got.is_finite(), "betaFraction(1,1,1) = {got}, want finite");
}

// ports significance_test.go: TestTrendNaNPropagates
#[test]
fn trend_nan_propagates() {
    let y = [1.0, 2.0, f64::NAN, 4.0, 5.0, 6.0];
    let got = trend(&y);
    assert!(got.slope.is_nan(), "Slope = {}, want NaN", got.slope);
    assert!(
        got.std_err.is_nan(),
        "StdErr = {}, want NaN (not a defined 0)",
        got.std_err
    );
    assert!(got.t.is_nan(), "T = {}, want NaN", got.t);
    assert_eq!(got.p, 1.0, "P");
    assert_eq!(got.n, y.len(), "N");
    assert!(
        !got.rising(0.05) && !got.falling(0.05),
        "an unmeasurable series reported a direction"
    );
}
