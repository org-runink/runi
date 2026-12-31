// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

// ports trend_closedform_test.go
//
// The Go test's exact reference is math/big at 300 bits. Rust's std has no
// big float, so the exact slope here is computed in double-double arithmetic
// (error-free TwoSum/TwoProd, about 106 bits): the slope is
// 6·Σ(2i-n+1)·y_i / (n(n²-1)), whose integer weights and denominator are
// exact, so the reference is ~1e-30 relative -- fourteen orders below the
// 1e-16 errors being measured and the 1e-12 bound being enforced.

use super::{QUICK_SIZE, Rng};
use crate::significance::two_sided_p;
use crate::*;

/// Trend before the closed-form rewrite: three passes, meanX and sxx summed.
fn trend_reference(y: &[f64]) -> TrendTest {
    let n = y.len();
    let mut out = TrendTest {
        n,
        p: 1.0,
        ..TrendTest::default()
    };
    if n < 2 {
        return out;
    }
    let (mut sx, mut sy) = (0.0, 0.0);
    for (i, &v) in y.iter().enumerate() {
        sx += i as f64;
        sy += v;
    }
    let (mean_x, mean_y) = (sx / n as f64, sy / n as f64);
    let (mut sxx, mut sxy) = (0.0, 0.0);
    for (i, &v) in y.iter().enumerate() {
        let dx = i as f64 - mean_x;
        sxx += dx * dx;
        sxy += dx * (v - mean_y);
    }
    let b = sxy / sxx;
    out.slope = b;
    if n < 3 {
        return out;
    }
    let df = n - 2;
    let mut sse = 0.0;
    for (i, &v) in y.iter().enumerate() {
        let resid = v - (mean_y + b * (i as f64 - mean_x));
        sse += resid * resid;
    }
    if sse <= 0.0 {
        if b != 0.0 {
            out.t = f64::INFINITY.copysign(b);
            out.p = 0.0;
        }
        return out;
    }
    let se = ((sse / df as f64) / sxx).sqrt();
    out.std_err = se;
    out.t = b / se;
    out.p = two_sided_p(out.t, df);
    out
}

/// NaN matches only NaN and an infinity only the same infinity.
fn close_enough(got: f64, want: f64, rel: f64, abs: f64) -> bool {
    if got.is_nan() || want.is_nan() {
        return got.is_nan() && want.is_nan();
    }
    if got.is_infinite() || want.is_infinite() {
        return got == want;
    }
    (got - want).abs() <= rel * want.abs() + abs
}

fn max_abs(y: &[f64]) -> f64 {
    y.iter()
        .fold(0.0, |m, v| if v.abs() > m { v.abs() } else { m })
}

/// Whether Trend and the pre-rewrite algorithm agree on y; on failure, the
/// field that differs and both answers.
fn agrees_with_reference(
    y: &[f64],
    slope_tol: f64,
    p_tol: f64,
) -> Result<(), (&'static str, TrendTest, TrendTest)> {
    let want = trend_reference(y);
    let got = trend(y);
    if got.n != want.n {
        return Err(("n", got, want));
    }
    let floor = 1e-12 * max_abs(y);
    for (name, a, b) in [
        ("slope", got.slope, want.slope),
        ("stderr", got.std_err, want.std_err),
    ] {
        if !close_enough(a, b, slope_tol, floor) {
            return Err((name, got, want));
        }
    }
    // Where the standard errors only matched through the floor, they are
    // rounding dust in both, and T and P are ratios of dust.
    if !close_enough(got.std_err, want.std_err, slope_tol, 0.0) {
        return Ok(());
    }
    for (name, a, b, rel, flr) in [
        ("t", got.t, want.t, slope_tol, 1e-9),
        ("p", got.p, want.p, p_tol, 0.0),
    ] {
        if !close_enough(a, b, rel, flr) {
            return Err((name, got, want));
        }
    }
    Ok(())
}

/// trendSeriesXYZ.Generate: constant, exact line, line under noise, or pure
/// noise, at a scale drawn across forty orders of magnitude.
fn trend_series(r: &mut Rng) -> Vec<f64> {
    let n = r.intn(QUICK_SIZE + 3);
    let spread = 10f64.powi(r.intn(41) as i32 - 20);
    let mut offset = spread * r.float64() * 1e3;
    if r.intn(2) == 0 {
        offset = -offset;
    }
    let slope = spread * r.norm();
    match r.intn(4) {
        0 => vec![offset; n],
        1 => (0..n).map(|i| offset + slope * i as f64).collect(),
        2 => (0..n)
            .map(|i| offset + slope * i as f64 + spread * r.norm())
            .collect(),
        _ => (0..n).map(|_| offset + spread * r.norm()).collect(),
    }
}

// ports trend_closedform_test.go: TestTrendClosedFormAgreesWithReferenceXYZ
#[test]
fn trend_closed_form_agrees_with_reference() {
    let mut r = Rng::new(0x7E2D, 0);
    for _ in 0..20000 {
        let y = trend_series(&mut r);
        if let Err((field, got, want)) = agrees_with_reference(&y, 1e-9, 1e-6) {
            panic!(
                "n={}: {field} disagrees\n new {got:?}\n old {want:?}",
                y.len()
            );
        }
    }
}

// ports trend_closedform_test.go: TestTrendClosedFormEdgeCasesXYZ
#[test]
fn trend_closed_form_edge_cases() {
    let mut r = Rng::new(20261010, 0);
    let long: Vec<f64> = (0..100003).map(|i| 0.001 * i as f64 + r.norm()).collect();
    let long_flat: Vec<f64> = (0..65536).map(|_| r.norm()).collect();
    let tiny: Vec<f64> = (0..1000).map(|_| 1e-300 * (1.0 + 0.5 * r.norm())).collect();
    let huge: Vec<f64> = (0..1000).map(|_| 1e300 * (1.0 + 0.5 * r.norm())).collect();
    let (nan, inf) = (f64::NAN, f64::INFINITY);
    let cases: Vec<(&str, Vec<f64>)> = vec![
        ("nil", vec![]),
        ("n=0", Vec::new()),
        ("n=1", vec![42.0]),
        ("n=2", vec![1.0, 2.0]),
        ("n=3", vec![1.0, 2.0, 4.0]),
        ("n=5 tail", vec![3.0, 1.0, 4.0, 1.0, 5.0]),
        ("constant", vec![3.0; 6]),
        ("constant huge", vec![1e300; 5]),
        ("constant at the ceiling", vec![1.7e308; 5]),
        ("constant tiny", vec![1e-300; 5]),
        ("constant zero", vec![0.0; 64]),
        ("exact line up", vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0]),
        ("exact line down", vec![6.0, 5.0, 4.0, 3.0]),
        (
            "exact line offset",
            vec![1e6 + 1.0, 1e6 + 2.0, 1e6 + 3.0, 1e6 + 4.0, 1e6 + 5.0],
        ),
        (
            "exact line tiny",
            vec![1e-300, 2e-300, 3e-300, 4e-300, 5e-300, 6e-300, 7e-300],
        ),
        ("exact line huge", vec![1e300, 2e300, 3e300, 4e300, 5e300]),
        ("huge magnitudes", huge),
        ("tiny magnitudes", tiny),
        ("nan first", vec![nan, 2.0, 3.0, 4.0, 5.0]),
        ("nan middle", vec![1.0, 2.0, nan, 4.0, 5.0, 6.0]),
        ("nan last", vec![1.0, 2.0, 3.0, 4.0, nan]),
        ("all nan", vec![nan; 4]),
        ("+inf", vec![1.0, 2.0, inf, 4.0, 5.0]),
        ("-inf", vec![1.0, 2.0, -inf, 4.0, 5.0]),
        ("inf first", vec![inf, 2.0, 3.0, 4.0, 5.0]),
        ("both infs", vec![-inf, 2.0, 3.0, inf]),
        ("overflowing products", vec![0.0, 0.0, 1.7e308, 1.7e308]),
        ("long trending", long),
        ("long flat", long_flat),
    ];
    for (name, y) in cases {
        let (slope_tol, p_tol) = if name.starts_with("long") {
            (1e-8, 1e-3)
        } else {
            (1e-9, 1e-6)
        };
        if let Err((field, got, want)) = agrees_with_reference(&y, slope_tol, p_tol) {
            panic!("{name}: {field} disagrees\n new {got:?}\n old {want:?}");
        }
    }
}

// ports trend_closedform_test.go: TestTrendClosedFormKeepsContractXYZ
#[test]
fn trend_closed_form_keeps_contract() {
    let got = trend(&[]);
    assert!(
        got.n == 0 && got.p == 1.0 && got.slope == 0.0,
        "empty: {got:?}"
    );
    let got = trend(&[7.0]);
    assert!(got.n == 1 && got.p == 1.0, "single point: {got:?}");
    let got = trend(&[1.0, 2.0]);
    assert!(
        got.p == 1.0 && got.std_err == 0.0 && got.slope == 1.0,
        "two points: {got:?}"
    );
    let got = trend(&[3.0; 6]);
    assert!(
        got.slope == 0.0 && got.p == 1.0 && got.std_err == 0.0,
        "constant: {got:?}"
    );
    for y in [
        vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0],
        vec![6.0, 5.0, 4.0, 3.0],
        vec![0.0, 2.0, 4.0, 6.0, 8.0, 10.0, 12.0, 14.0, 16.0],
        vec![1e6 + 1.0, 1e6 + 2.0, 1e6 + 3.0, 1e6 + 4.0],
    ] {
        let got = trend(&y);
        assert!(
            got.std_err == 0.0 && got.p == 0.0 && got.t.is_infinite(),
            "exact line {y:?}: {got:?}"
        );
    }
    let got = trend(&[1.0, 2.0, f64::NAN, 4.0, 5.0, 6.0]);
    assert!(
        got.slope.is_nan() && got.std_err.is_nan() && got.t.is_nan() && got.p == 1.0,
        "NaN must propagate: {got:?}"
    );
    assert!(
        !got.rising(DEFAULT_ALPHA) && !got.falling(DEFAULT_ALPHA),
        "an unmeasurable series is neither rising nor falling"
    );
}

/// A double-double value hi + lo.
#[derive(Clone, Copy)]
struct Dd {
    hi: f64,
    lo: f64,
}

fn two_sum(a: f64, b: f64) -> (f64, f64) {
    let s = a + b;
    let bb = s - a;
    (s, (a - (s - bb)) + (b - bb))
}

fn two_prod(a: f64, b: f64) -> (f64, f64) {
    let p = a * b;
    (p, a.mul_add(b, -p))
}

/// The OLS slope of y against its index to ~106 bits.
fn trend_slope_exact(y: &[f64]) -> Dd {
    let n = y.len();
    let (mut s, mut c) = (0.0, 0.0);
    for (i, &v) in y.iter().enumerate() {
        let w = 2.0 * i as f64 - (n as f64 - 1.0); // exact integer weight
        let (p, ep) = two_prod(w, v);
        let (t, es) = two_sum(s, p);
        s = t;
        c += es + ep;
    }
    let (s, c) = two_sum(s, c);
    // times 6, exactly as a double-double
    let (p, e) = two_prod(s, 6.0);
    let (hi, lo) = two_sum(p, e + c * 6.0);
    // divided by the exact integer n(n²-1)
    let nf = n as f64;
    let d = nf * (nf * nf - 1.0);
    let q1 = hi / d;
    let r = (-q1).mul_add(d, hi) + lo;
    let q2 = r / d;
    let (hi, lo) = two_sum(q1, q2);
    Dd { hi, lo }
}

fn relative_to_exact(got: f64, want: Dd) -> f64 {
    (((got - want.hi) - want.lo) / want.hi).abs()
}

// ports trend_closedform_test.go: TestTrendClosedFormIsNoLessAccurateXYZ
#[test]
fn trend_closed_form_is_no_less_accurate() {
    const REPS: usize = 60;
    type Make = fn(&mut Rng, usize) -> f64;
    let regimes: [(&str, usize, Make); 5] = [
        ("trending under noise", 2048, |r, i| {
            0.001 * i as f64 + r.norm()
        }),
        ("a 1e9 offset", 2048, |r, i| 1e9 + 0.5 * i as f64 + r.norm()),
        ("nearly flat", 2048, |r, i| 1e-9 * i as f64 + r.norm()),
        ("a steep line under light noise", 2048, |r, i| {
            1e4 * i as f64 + 1e-6 * r.norm()
        }),
        ("long and trending", 20000, |r, i| {
            0.001 * i as f64 + r.norm()
        }),
    ];
    for (name, len, make) in regimes {
        let mut r = Rng::new(99991, 0);
        let reps = if len > 10000 { 4 } else { REPS };
        let (mut new_sq, mut old_sq) = (0.0, 0.0);
        let mut y = vec![0.0; len];
        for _ in 0..reps {
            for (i, v) in y.iter_mut().enumerate() {
                *v = make(&mut r, i);
            }
            let exact = trend_slope_exact(&y);
            let ne = relative_to_exact(trend(&y).slope, exact);
            let oe = relative_to_exact(trend_reference(&y).slope, exact);
            new_sq += ne * ne;
            old_sq += oe * oe;
        }
        let new_rms = (new_sq / reps as f64).sqrt();
        let old_rms = (old_sq / reps as f64).sqrt();
        assert!(
            new_rms <= 2.0 * old_rms,
            "{name}: the rewrite is systematically less accurate: {new_rms:.3e} vs {old_rms:.3e}"
        );
        assert!(
            new_rms <= 1e-12,
            "{name}: closed form off by {new_rms:.3e}, want <= 1e-12"
        );
    }
}

// The double-double reference must itself be exact where the answer is
// known: an exact line has slope exactly 3.
#[test]
fn trend_slope_exact_reference_is_exact_on_a_line() {
    let y: Vec<f64> = (0..2048).map(|i| 1e9 + 3.0 * f64::from(i)).collect();
    let e = trend_slope_exact(&y);
    assert!(e.hi == 3.0 && e.lo.abs() < 1e-25, "{} + {}", e.hi, e.lo);
}

// ports trend_closedform_test.go: TestTrendClosedFormFallsBackIntactXYZ
#[test]
fn trend_closed_form_falls_back_intact() {
    for y in [
        vec![1.7e308; 5],
        vec![0.0, 0.0, 1.7e308, 1.7e308],
        vec![-1.7e308, 1.0, 1.0, 1.7e308],
    ] {
        assert!(
            !trend_reference(&y).slope.is_finite(),
            "fixture no longer exercises the overflow: {y:?}"
        );
        if let Err((field, got, want)) = agrees_with_reference(&y, 0.0, 0.0) {
            panic!("{y:?}: {field} differs after the fallback\n new {got:?}\n old {want:?}");
        }
    }
}
