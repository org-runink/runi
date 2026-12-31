// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Is it real? p-values, Benjamini–Hochberg, and the OLS trend test.

use crate::lgamma::ln_gamma;

/// The number of aligned observations [`correlate`] needs before it reports
/// anything.
///
/// Twenty is where a bare |r| >= 0.5 rule's false-positive rate on independent
/// noise falls to about the nominal two-sided 5% (roughly 50% at n = 4). With
/// df = 18 the t-test still detects a true |ρ| near 0.6 at α = 0.05 about 80%
/// of the time. Lowering it does not find more relationships; it invents them.
pub const MIN_CORRELATION_SAMPLES: usize = 20;

/// The conventional significance level and false discovery rate: 0.05.
pub const DEFAULT_ALPHA: f64 = 0.05;

/// A Pearson coefficient together with the evidence that makes it a finding
/// rather than a coincidence.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Correlation {
    /// Pearson r over the aligned window.
    pub r: f64,
    /// Aligned observations r was computed on.
    pub n: usize,
    /// Two-sided p-value of r against ρ = 0, n-2 df.
    pub p: f64,
    /// The Benjamini–Hochberg adjusted p-value, set by [`adjust`]. Zero until
    /// a family correction has been applied.
    pub q: f64,
    /// q <= alpha once [`adjust`] has run, otherwise p <= [`DEFAULT_ALPHA`].
    pub significant: bool,
}

/// The Pearson correlation of a and b over their overlapping leading window
/// (the first min(len(a), len(b)) values), with its sample size and two-sided
/// p-value.
///
/// `None` when the overlap is below [`MIN_CORRELATION_SAMPLES`], or when r is
/// undefined because either series is constant over the window.
pub fn correlate(a: &[f64], b: &[f64]) -> Option<Correlation> {
    let n = a.len().min(b.len());
    if n < MIN_CORRELATION_SAMPLES {
        return None;
    }
    let r = pearson_or_nan(&a[..n], &b[..n]);
    if !r.is_finite() {
        return None;
    }
    let p = correlation_p_value(r, n);
    Some(Correlation {
        r,
        n,
        p,
        q: 0.0,
        significant: p <= DEFAULT_ALPHA,
    })
}

/// Applies Benjamini–Hochberg at alpha across every correlation in cs, setting
/// each `q` and `significant` in place. Use it when one analysis tests many
/// pairs: k series give k(k-1)/2 tests, and a per-test 5% error rate compounds.
pub fn adjust(cs: &mut [Correlation], alpha: f64) {
    let p: Vec<f64> = cs.iter().map(|c| c.p).collect();
    let (q, keep) = benjamini_hochberg(&p, alpha);
    for ((c, q), keep) in cs.iter_mut().zip(q).zip(keep) {
        c.q = q;
        c.significant = keep;
    }
}

/// The two-sided p-value for a Pearson r on n paired observations, under the
/// null that the true correlation is zero: t = r·√(n-2)/√(1-r²), df = n-2.
///
/// 1 (no evidence) when n < 3 or r is NaN, and 0 for |r| >= 1.
pub fn correlation_p_value(r: f64, n: usize) -> f64 {
    if n < 3 || r.is_nan() {
        return 1.0;
    }
    let df = n - 2;
    let r = r.clamp(-1.0, 1.0);
    let denom = 1.0 - r * r;
    if denom <= 0.0 {
        return 0.0;
    }
    two_sided_p(r * (df as f64).sqrt() / denom.sqrt(), df)
}

/// P(|T| >= |t|) for T Student-t with df degrees of freedom, by the identity
/// P(|T| >= |t|) = I_{df/(df+t²)}(df/2, 1/2). 1 for df < 1 or a NaN t, and 0
/// for an infinite t.
pub fn two_sided_p(t: f64, df: usize) -> f64 {
    if df < 1 || t.is_nan() {
        return 1.0;
    }
    if t.is_infinite() {
        return 0.0;
    }
    let d = df as f64;
    incomplete_beta(d / 2.0, 0.5, d / (d + t * t))
}

/// Go's `min` for floats: NaN if either argument is NaN.
fn min_nan(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if b < a {
        b
    } else {
        a
    }
}

/// Controls the false discovery rate across a family of m tests at level
/// alpha. Returns, aligned with p, the adjusted q-values and whether each
/// hypothesis is rejected (q <= alpha).
///
/// Step-up form q(i) = min over j >= i of (m/j)·p(j), clamped to 1, which keeps
/// them monotone in p. An alpha outside (0, 1] is replaced by
/// [`DEFAULT_ALPHA`]. Ties keep their input order; a NaN p sorts last.
pub fn benjamini_hochberg(p: &[f64], alpha: f64) -> (Vec<f64>, Vec<bool>) {
    let m = p.len();
    let mut q = vec![0.0; m];
    if m == 0 {
        return (q, Vec::new());
    }
    let alpha = if alpha <= 0.0 || alpha > 1.0 || alpha.is_nan() {
        DEFAULT_ALPHA
    } else {
        alpha
    };
    let mut order: Vec<usize> = (0..m).collect();
    order.sort_by(|&a, &b| {
        let (x, y) = (p[a], p[b]);
        match (x.is_nan(), y.is_nan()) {
            (false, false) => x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal),
            (true, true) => std::cmp::Ordering::Equal,
            (true, false) => std::cmp::Ordering::Greater,
            (false, true) => std::cmp::Ordering::Less,
        }
    });
    let mut running = f64::INFINITY;
    for rank in (1..=m).rev() {
        let idx = order[rank - 1];
        running = min_nan(running, m as f64 / rank as f64 * p[idx]);
        q[idx] = min_nan(running, 1.0);
    }
    let reject = q.iter().map(|&v| v <= alpha).collect();
    (q, reject)
}

/// An ordinary-least-squares slope of a series against its index, with the
/// test of that slope against zero.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TrendTest {
    /// The fitted slope per step.
    pub slope: f64,
    /// Standard error of the slope: 0 when there is no residual variance to
    /// estimate it from (too few points, or an exact line), and NaN when the
    /// series contains a NaN.
    pub std_err: f64,
    /// The t statistic.
    pub t: f64,
    /// Two-sided p-value against slope = 0, n-2 df.
    pub p: f64,
    /// Points in the series.
    pub n: usize,
}

impl TrendTest {
    /// Whether the series rises significantly at alpha.
    pub fn rising(&self, alpha: f64) -> bool {
        self.slope > 0.0 && self.p <= alpha
    }

    /// Whether the series falls significantly at alpha.
    pub fn falling(&self, alpha: f64) -> bool {
        self.slope < 0.0 && self.p <= alpha
    }
}

/// Fits y against its index (0, 1, 2, …) by ordinary least squares and tests
/// the slope against zero.
///
/// P is 1 when the series is too short for a residual variance (n < 3) or is
/// constant; an exact non-flat line has P = 0 and an infinite t. A NaN anywhere
/// in y propagates: slope, std_err and t come back NaN and P is 1, so
/// [`TrendTest::rising`] and [`TrendTest::falling`] are both false. Trend does
/// not drop or interpolate missing values.
///
/// meanX = (n-1)/2 and sxx = n(n²-1)/12 are written down rather than summed,
/// and the slope pairs index i with n-1-i so any constant offset cancels in the
/// data difference before it is multiplied by anything.
pub fn trend(y: &[f64]) -> TrendTest {
    let n = y.len();
    let mut out = TrendTest {
        n,
        p: 1.0,
        ..TrendTest::default()
    };
    if n < 2 {
        return out;
    }
    let fn_ = n as f64;
    let mean_x = (fn_ - 1.0) * 0.5;
    let sxx = fn_ * (fn_ * fn_ - 1.0) / 12.0;

    let (mean_y, sxy) = trend_sums(y, mean_x, fn_);
    let b = sxy / sxx;
    out.slope = b;
    if n < 3 {
        return out;
    }
    let df = n - 2;
    let sse = trend_sse(y, mean_x, mean_y, b);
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

/// The least-squares slope of y against its index: the same number as
/// `trend(y).slope`, bit for bit, without the significance test. Fewer than
/// two values give 0, and a NaN anywhere gives NaN.
pub fn slope(y: &[f64]) -> f64 {
    let n = y.len();
    if n < 2 {
        return 0.0;
    }
    let fn_ = n as f64;
    let mean_x = (fn_ - 1.0) * 0.5;
    let (_, sxy) = trend_sums(y, mean_x, fn_);
    sxy / (fn_ * (fn_ * fn_ - 1.0) / 12.0)
}

/// The mean of y and sxy = Σ(i - meanX)(y_i - meanY) in one pass, as
/// Σ_{i < n/2} (meanX - i)·(y_{n-1-i} - y_i). Overflow, an infinity or a NaN
/// lands on the two-pass centred form, so those inputs keep the old answer.
fn trend_sums(y: &[f64], mean_x: f64, fn_: f64) -> (f64, f64) {
    let n = y.len();
    let half = n / 2;
    let (lo, hi) = (&y[..half], &y[n - half..]);
    let (mut s0, mut s1, mut s2, mut s3) = (0.0, 0.0, 0.0, 0.0);
    let (mut p0, mut p1, mut p2, mut p3) = (0.0, 0.0, 0.0, 0.0);
    let mut i = 0;
    while i + 3 < lo.len() && i + 3 < hi.len() {
        let k = hi.len() - 1 - i;
        let (a0, a1, a2, a3) = (lo[i], lo[i + 1], lo[i + 2], lo[i + 3]);
        let (c0, c1, c2, c3) = (hi[k], hi[k - 1], hi[k - 2], hi[k - 3]);
        let w = mean_x - i as f64;
        s0 += a0 + c0;
        s1 += a1 + c1;
        s2 += a2 + c2;
        s3 += a3 + c3;
        p0 += w * (c0 - a0);
        p1 += (w - 1.0) * (c1 - a1);
        p2 += (w - 2.0) * (c2 - a2);
        p3 += (w - 3.0) * (c3 - a3);
        i += 4;
    }
    while i < half {
        let (a, c) = (lo[i], hi[half - 1 - i]);
        s0 += a + c;
        p0 += (mean_x - i as f64) * (c - a);
        i += 1;
    }
    if n & 1 == 1 {
        s0 += y[half];
    }
    let sy = (s0 + s1) + (s2 + s3);
    let sxy = (p0 + p1) + (p2 + p3);
    if sy.is_finite() && sxy.is_finite() {
        return (sy / fn_, sxy);
    }
    let tot: f64 = y.iter().fold(0.0, |acc, &v| acc + v);
    let mean_y = tot / fn_;
    let mut sxy = 0.0;
    for (i, &v) in y.iter().enumerate() {
        sxy += (i as f64 - mean_x) * (v - mean_y);
    }
    (mean_y, sxy)
}

/// The residual sum of squares of the fitted line, four accumulators wide.
fn trend_sse(y: &[f64], mean_x: f64, mean_y: f64, b: f64) -> f64 {
    let n = y.len();
    let (mut e0, mut e1, mut e2, mut e3) = (0.0, 0.0, 0.0, 0.0);
    let mut i = 0;
    while i + 3 < n {
        let dx = i as f64 - mean_x;
        let r0 = y[i] - (mean_y + b * dx);
        let r1 = y[i + 1] - (mean_y + b * (dx + 1.0));
        let r2 = y[i + 2] - (mean_y + b * (dx + 2.0));
        let r3 = y[i + 3] - (mean_y + b * (dx + 3.0));
        e0 += r0 * r0;
        e1 += r1 * r1;
        e2 += r2 * r2;
        e3 += r3 * r3;
        i += 4;
    }
    while i < n {
        let r = y[i] - (mean_y + b * (i as f64 - mean_x));
        e0 += r * r;
        i += 1;
    }
    (e0 + e1) + (e2 + e3)
}

/// The regularised incomplete beta function I_x(a, b) by the modified Lentz
/// continued fraction. Callers pass a, b > 0 and 0 <= x <= 1.
pub(crate) fn incomplete_beta(a: f64, b: f64, x: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let front = (ln_gamma(a + b) - ln_gamma(a) - ln_gamma(b) + a * x.ln() + b * (-x).ln_1p()).exp();
    // The fraction converges quickly on one side of the symmetry point only;
    // reflect with I_x(a,b) = 1 - I_{1-x}(b,a) on the other.
    if x < (a + 1.0) / (a + b + 2.0) {
        return front * beta_fraction(a, b, x) / a;
    }
    1.0 - front * beta_fraction(b, a, 1.0 - x) / b
}

/// The incomplete beta continued fraction.
pub(crate) fn beta_fraction(a: f64, b: f64, x: f64) -> f64 {
    const MAX_ITER: u32 = 500;
    const EPSILON: f64 = 3e-16;
    const TINY: f64 = 1e-300;
    let guard = |v: f64| if v.abs() < TINY { TINY } else { v };
    let (qab, qap, qam) = (a + b, a + 1.0, a - 1.0);
    let mut c = 1.0;
    let mut d = 1.0 / guard(1.0 - qab * x / qap);
    let mut h = d;
    for m in 1..=MAX_ITER {
        let fm = f64::from(m);
        let m2 = 2.0 * fm;
        let aa = fm * (b - fm) * x / ((qam + m2) * (a + m2));
        d = 1.0 / guard(1.0 + aa * d);
        c = guard(1.0 + aa / c);
        h *= d * c;
        let aa = -(a + fm) * (qab + fm) * x / ((a + m2) * (qap + m2));
        d = 1.0 / guard(1.0 + aa * d);
        c = guard(1.0 + aa / c);
        let del = d * c;
        h *= del;
        if (del - 1.0).abs() < EPSILON {
            break;
        }
    }
    h
}

/// NaN, not 0, when r is undefined (mismatched or too-short input, or a
/// constant series): "no correlation" and "cannot say" differ.
pub(crate) fn pearson_or_nan(x: &[f64], y: &[f64]) -> f64 {
    let n = x.len();
    if n != y.len() || n < 2 {
        return f64::NAN;
    }
    let (mut sx, mut sy) = (0.0, 0.0);
    for (&a, &b) in x.iter().zip(y) {
        sx += a;
        sy += b;
    }
    let (mx, my) = (sx / n as f64, sy / n as f64);
    let (mut sxy, mut sxx, mut syy) = (0.0, 0.0, 0.0);
    for (&a, &b) in x.iter().zip(y) {
        let (dx, dy) = (a - mx, b - my);
        sxy += dx * dy;
        sxx += dx * dx;
        syy += dy * dy;
    }
    let den = (sxx * syy).sqrt();
    if den < 1e-12 {
        return f64::NAN;
    }
    sxy / den
}
