// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The repeating pattern in a series, the points where its trend breaks, and
//! the split into trend, season and residual.
//!
//! The classical additive decomposition `y(t) = trend(t) + season(t) +
//! residual(t)`, with a piecewise-linear trend and a Fourier-series season.
//! Each piece is usable alone: [`period`] answers "does this repeat, and how
//! often?", [`fit_fourier`] models one known season, [`changepoints`] finds
//! trend breaks, and [`decompose`] runs all three and can extend the result
//! forward ([`Decomposition::forecast`]).
//!
//! [`classical`] is the cheaper entry point when the period is known: the
//! textbook moving-average decomposition (what statsmodels'
//! `seasonal_decompose` computes) in one pass. No period detection, no breaks,
//! no forecast.
//!
//! Isolated outliers are filtered out of what the estimators MEASURE, not out
//! of what they return: [`period`], [`changepoints`] and [`decompose`] score on
//! a copy with isolated spikes replaced by their local median (a Hampel filter
//! with a global robust scale), while the components they report are fitted to
//! the series as given, so a bad reading still shows up as a large residual. A
//! shift in level that LASTS is a break and survives the filter. [`classical`]
//! does not filter, because there the moving average IS the estimate.
//!
//! Limits: one seasonality; the trend is independent least-squares lines
//! between changepoints (it may jump at one) and a forecast extends the last;
//! short series are refused rather than guessed at ([`MIN_PERIOD_LENGTH`] = 28
//! points and two full cycles for [`period`], 4 points for [`decompose`], two
//! cycles for [`classical`]); a spike only a few times the noise is neither
//! filtered nor reliably detected; no uncertainty intervals.
//!
//! NaN values are forward-filled everywhere, leading NaNs taking the first
//! real value. Every function is pure and allocation-bounded, so callers can
//! decompose many series in parallel.

#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::f64::consts::{PI, SQRT_2};
use std::fmt;

/// The shortest series [`period`] will look for a cycle in. Below 28 points
/// the autocorrelation bar a lag must clear sits above the most the estimator
/// can report, so no series of any shape clears it.
pub const MIN_PERIOD_LENGTH: usize = 28;

/// Argument errors. Every variant is an argument error (Go's `ErrInvalid`);
/// [`Error::TooShort`] is also Go's `ErrTooShort`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The series has too few points to model.
    TooShort,
    /// A period below 2.
    PeriodTooSmall,
    /// Zero harmonics.
    NoHarmonics,
    /// The series cannot identify the requested period (singular design).
    Unidentifiable,
    /// Every value is NaN.
    NoValues,
}

impl Error {
    /// Go's `errors.Is(err, ErrInvalid)`: always true.
    pub fn is_invalid(self) -> bool {
        true
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Error::TooShort => "season: series too short",
            Error::PeriodTooSmall => "season: period must be at least 2",
            Error::NoHarmonics => "season: harmonics must be at least 1",
            Error::Unidentifiable => "season: series cannot identify this period",
            Error::NoValues => "season: series has no values",
        })
    }
}

impl std::error::Error for Error {}

/// The dominant seasonal period of `x`, or 0 when there is none.
///
/// The highest PEAK in the autocorrelation of the once-differenced,
/// Hampel-cleaned series, counted only if it clears a bar that rises as the
/// series shortens and is raised for the number of lags tried (white noise
/// yields a season under 1% of the time; never below 0.2), and only if two full
/// cycles fit. The winner is checked against its neighbours by seasonal fit.
/// `max_period` caps the search; 0 means half the series.
pub fn period(x: &[f64], max_period: usize) -> usize {
    let x = fill_alias(x);
    let n = x.len();
    if n < MIN_PERIOD_LENGTH {
        return 0;
    }
    let d: Vec<f64> = (1..n).map(|i| x[i] - x[i - 1]).collect();
    let m = d.len();
    let d = hampel(&d);
    let mut mean = 0.0;
    for &v in d.iter() {
        mean += v;
    }
    mean /= m as f64;
    let mut var0 = 0.0;
    for &v in d.iter() {
        var0 += (v - mean) * (v - mean);
    }
    if var0 == 0.0 {
        return 0;
    }
    let mut max_lag = m / 2;
    if max_period > 0 && max_period < max_lag {
        max_lag = max_period;
    }
    if max_lag < 2 {
        return 0;
    }
    let mut r = vec![0.0; max_lag + 2];
    let dc: Vec<f64> = d.iter().map(|&v| v - mean).collect();
    autocovariances(&dc, (max_lag + 1).min(m - 1), var0, &mut r);
    let (mut best, mut best_r) = (0, period_threshold(m, max_lag - 1));
    for lag in 2..=max_lag {
        if r[lag] <= best_r {
            continue;
        }
        if r[lag] < r[lag - 1] || r[lag] < r[lag + 1] {
            continue;
        }
        best = lag;
        best_r = r[lag];
    }
    if best == 0 {
        return 0;
    }
    refine_period(&x, best, max_lag)
}

/// `r[lag] = Σ dc[i]·dc[i+lag] / var0` for lags 1 to `last`, where `dc` is already centred.
///
/// Eight lags at a time share one pass over `dc`, which keeps eight independent sums in flight
/// instead of one add waiting on the last. Each lag's sum is still added one term at a time in
/// ascending `i`, the same order as the plain loop, so every `r[lag]` is bit-identical to it.
fn autocovariances(dc: &[f64], last: usize, var0: f64, r: &mut [f64]) {
    const B: usize = 8;
    let m = dc.len();
    let mut lag0 = 1;
    while lag0 + B - 1 <= last {
        let mut acc = [0.0f64; B];
        // The shortest of the eight ranges is the one of the largest lag, `m - (lag0 + B - 1)`.
        let common = m - (lag0 + B - 1);
        for i in 0..common {
            let a = dc[i];
            let w: &[f64; B] = dc[i + lag0..i + lag0 + B].try_into().expect("B lags");
            for j in 0..B {
                acc[j] += a * w[j];
            }
        }
        // The longer ranges carry on alone, still in ascending order.
        for (j, acc_j) in acc.iter_mut().enumerate().take(B - 1) {
            for i in common..m - (lag0 + j) {
                *acc_j += dc[i] * dc[i + lag0 + j];
            }
        }
        for (j, &c) in acc.iter().enumerate() {
            r[lag0 + j] = c / var0;
        }
        lag0 += B;
    }
    for lag in lag0..=last {
        let mut c = 0.0;
        for i in 0..m - lag {
            c += dc[i] * dc[i + lag];
        }
        r[lag] = c / var0;
    }
}

/// The autocorrelation a lag must beat: Bartlett's spread for differenced
/// white noise, raised by a Bonferroni bound over `lags`, never below 0.2.
fn period_threshold(m: usize, lags: usize) -> f64 {
    let z = (2.0 * (lags as f64 / 0.01).ln()).sqrt();
    f64::max(0.2, z * (1.5 / m as f64).sqrt())
}

/// Settles between `lag` and its neighbours by the least residual after a
/// three-harmonic seasonal fit to the detrended, cleaned series.
fn refine_period(x: &[f64], lag: usize, max_lag: usize) -> usize {
    let detrended = sub(x, &eval_lines(&fit_lines(x, &[]), x.len()));
    let detrended = hampel(&detrended);
    let (mut best, mut best_ssr) = (lag, f64::INFINITY);
    for p in lag - 1..=lag + 1 {
        if p < 2 || p > max_lag {
            continue;
        }
        // Cannot fail: p ≤ max_lag ≤ half the differenced series, so the
        // window covers two full cycles.
        let Ok(f) = fit_fourier(&detrended, p, 3) else {
            continue;
        };
        let mut ssr = 0.0;
        for (t, &v) in detrended.iter().enumerate() {
            let e = v - f.mean - f.at(t as i64);
            ssr += e * e;
        }
        if ssr < best_ssr {
            best = p;
            best_ssr = ssr;
        }
    }
    best
}

/// A fitted seasonal pattern: `mean` plus, for each harmonic k,
/// `a[k]·cos(2π(k+1)t/period) + b[k]·sin(2π(k+1)t/period)`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Fourier {
    /// The length of one cycle, in samples.
    pub period: usize,
    /// The level the harmonics oscillate around.
    pub mean: f64,
    /// The cosine amplitudes, one per harmonic.
    pub a: Vec<f64>,
    /// The sine amplitudes, one per harmonic.
    pub b: Vec<f64>,
}

/// Fits a Fourier series of the given period to `x` by least squares (exact
/// whatever the number of cycles). `harmonics` is capped at `period/2`.
pub fn fit_fourier(x: &[f64], period: usize, harmonics: usize) -> Result<Fourier, Error> {
    let x = fill_alias(x);
    if period < 2 {
        return Err(Error::PeriodTooSmall);
    }
    if harmonics < 1 {
        return Err(Error::NoHarmonics);
    }
    let harmonics = harmonics.min(period / 2);
    if x.len() < 2 * harmonics + 2 {
        return Err(Error::TooShort);
    }
    // (k, sin): the intercept, then cos and sin per harmonic; the sine at
    // k = period/2 is identically zero and left out.
    let mut cols: Vec<(usize, bool)> = vec![(0, false)];
    for k in 1..=harmonics {
        cols.push((k, false));
        if 2 * k != period {
            cols.push((k, true));
        }
    }
    let basis = |(k, sin): (usize, bool), t: usize| -> f64 {
        if k == 0 {
            return 1.0;
        }
        let a = 2.0 * PI * k as f64 * t as f64 / period as f64;
        if sin { a.sin() } else { a.cos() }
    };
    let p = cols.len();
    let mut xtx = vec![vec![0.0; p]; p];
    let mut xty = vec![0.0; p];
    // The basis depends only on t mod period: tabulate one row per phase, and
    // accumulate the normal equations per phase rather than per point.
    let phases = period.min(x.len());
    let mut table = vec![0.0; phases * p];
    for ph in 0..phases {
        for (j, &c) in cols.iter().enumerate() {
            table[ph * p + j] = basis(c, ph);
        }
    }
    let mut counts = vec![0.0; phases];
    let mut ysum = vec![0.0; phases];
    for (t, &y) in x.iter().enumerate() {
        let ph = t % phases;
        counts[ph] += 1.0;
        ysum[ph] += y;
    }
    for ph in 0..phases {
        let (c, ys) = (counts[ph], ysum[ph]);
        let row = &table[ph * p..(ph + 1) * p];
        for i in 0..p {
            let ri = row[i];
            xty[i] += ri * ys;
            let cri = c * ri;
            for (d, &rj) in xtx[i].iter_mut().zip(row) {
                *d += cri * rj;
            }
        }
    }
    let beta = solve(&xtx, &xty).ok_or(Error::Unidentifiable)?;
    let mut f = Fourier {
        period,
        mean: beta[0],
        a: vec![0.0; harmonics],
        b: vec![0.0; harmonics],
    };
    for (j, &(k, sin)) in cols[1..].iter().enumerate() {
        if sin {
            f.b[k - 1] = beta[j + 1];
        } else {
            f.a[k - 1] = beta[j + 1];
        }
    }
    Ok(f)
}

impl Fourier {
    /// The seasonal effect at time `t` (any integer, negative included),
    /// excluding `mean`. `t` is reduced modulo the period first, so the result
    /// is EXACTLY periodic.
    pub fn at(&self, t: i64) -> f64 {
        if self.period < 2 {
            return 0.0;
        }
        let t = t.rem_euclid(self.period as i64);
        let mut v = 0.0;
        for k in 0..self.a.len() {
            let a = 2.0 * PI * (k + 1) as f64 * t as f64 / self.period as f64;
            v += self.a[k] * a.cos() + self.b[k] * a.sin();
        }
        v
    }

    /// The amplitude of harmonic `k` (1 is the base cycle), or 0 when the fit
    /// has no such harmonic.
    pub fn amplitude(&self, k: usize) -> f64 {
        if k < 1 || k > self.a.len() {
            return 0.0;
        }
        self.a[k - 1].hypot(self.b[k - 1])
    }
}

/// Up to `max_k` indices where the trend of `x` breaks, ascending.
///
/// Greedy binary splitting, each time where one line becomes two with the
/// largest drop in squared error, kept only if the drop exceeds 3·σ²·ln(n) (σ
/// from the MAD of first differences of the RAW series; the gain is measured
/// on the Hampel-cleaned one). Segments are at least 4 points.
pub fn changepoints(x: &[f64], max_k: usize) -> Vec<usize> {
    changepoints_with(x, max_k, true)
}

/// [`changepoints`] with the candidate screen switched on or off. Off is the
/// plain scan that evaluates every split exactly (kept as the reference the
/// tests compare against); on returns the identical answer.
pub(crate) fn changepoints_with(x: &[f64], max_k: usize, screen: bool) -> Vec<usize> {
    let x = fill_alias(x);
    let n = x.len();
    if n < 2 * MIN_SEGMENT || max_k < 1 {
        return Vec::new();
    }
    let sigma = noise_sigma(&x);
    let x = hampel(&x);
    let mut price = 3.0 * sigma * sigma * (n as f64).ln();
    let floor = 1e-9 * (1.0 + sum_sq(&x));
    if price < floor {
        price = floor;
    }
    let screen = if screen {
        Screen::new(&x).filter(|s| s.ok)
    } else {
        None
    };
    let mut segs: Vec<(usize, usize)> = vec![(0, n - 1)];
    let mut cps = Vec::new();
    for _ in 0..max_k {
        let (mut best_gain, mut best_at, mut best_seg) = (price, None, 0);
        for (si, &(lo, hi)) in segs.iter().enumerate() {
            if hi - lo + 1 < 2 * MIN_SEGMENT {
                continue;
            }
            let base = line_ssr(&x, lo, hi);
            let mut at = lo + MIN_SEGMENT;
            while at + MIN_SEGMENT - 1 <= hi {
                // A split can only beat the best so far when its closed-form gain is
                // within the screen's error of it; everything else is skipped, so the
                // exact evaluation below runs, in the same order, on every split that
                // could have won.
                let skip = screen.as_ref().is_some_and(|s| {
                    let approx = base - s.ssr(lo, at - 1) - s.ssr(at, hi);
                    approx <= best_gain - s.tol
                });
                if !skip {
                    let gain = base - line_ssr(&x, lo, at - 1) - line_ssr(&x, at, hi);
                    if gain > best_gain {
                        best_gain = gain;
                        best_at = Some(at);
                        best_seg = si;
                    }
                }
                at += 1;
            }
        }
        let Some(at) = best_at else {
            break;
        };
        cps.push(at);
        let (lo, hi) = segs.remove(best_seg);
        segs.push((lo, at - 1));
        segs.push((at, hi));
    }
    cps.sort_unstable();
    cps
}

/// Prefix sums of the mean-centred series, giving the squared error of the
/// best line over any run in O(1). Rounding differs from [`line_ssr`], so it
/// only screens: `tol` bounds the difference (with a wide safety margin), and
/// a split is dropped only when it is further than `tol` below the best.
struct Screen {
    s1: Vec<f64>,
    s2: Vec<f64>,
    st: Vec<f64>,
    tol: f64,
    ok: bool,
}

impl Screen {
    fn new(y: &[f64]) -> Option<Screen> {
        let n = y.len();
        let mean = y.iter().sum::<f64>() / n as f64;
        let (mut s1, mut s2, mut st) = (vec![0.0; n + 1], vec![0.0; n + 1], vec![0.0; n + 1]);
        for (i, &v) in y.iter().enumerate() {
            let c = v - mean;
            s1[i + 1] = s1[i] + c;
            s2[i + 1] = s2[i] + c * c;
            st[i + 1] = st[i] + i as f64 * c;
        }
        let total = s2[n];
        // Prefix-sum differences carry an error of about n·eps·(sum of squares) and
        // `st` carries n times that; 1e-9 of it per point is orders of magnitude above.
        let tol = 1e-11 * (1.0 + total) * n as f64;
        let ok = total.is_finite() && s1[n].is_finite() && st[n].is_finite() && tol.is_finite();
        Some(Screen {
            s1,
            s2,
            st,
            tol,
            ok,
        })
    }

    /// Squared error of the best line through `y[lo..=hi]` (m >= 2).
    fn ssr(&self, lo: usize, hi: usize) -> f64 {
        let m = (hi - lo + 1) as f64;
        let sc = self.s1[hi + 1] - self.s1[lo];
        let scc = self.s2[hi + 1] - self.s2[lo];
        let suc = (self.st[hi + 1] - self.st[lo]) - lo as f64 * sc;
        let su = m * (m - 1.0) / 2.0;
        let suu = (m - 1.0) * m * (2.0 * m - 1.0) / 6.0;
        let den = suu - su * su / m;
        let num = suc - su * sc / m;
        scc - sc * sc / m - num * num / den
    }
}

/// The shortest run of points a trend line is fitted to.
const MIN_SEGMENT: usize = 4;

/// Options for [`decompose`]. Signed on purpose: the sign carries meaning.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Options {
    /// Season length: 0 detects it with [`period`], negative fits no season.
    pub period: i32,
    /// Fourier terms (0 or negative means the default, 3).
    pub harmonics: i32,
    /// Cap on trend breaks: 0 means the default 3, negative means none.
    pub max_changepoints: i32,
}

/// A series split into trend, season and residual.
#[derive(Debug, Clone, Default)]
pub struct Decomposition {
    /// The season used, 0 when there is none.
    pub period: usize,
    /// Sample indices where a new linear trend segment starts.
    pub changepoints: Vec<usize>,
    /// The trend component, one value per sample.
    pub trend: Vec<f64>,
    /// The seasonal component, one value per sample.
    pub seasonal: Vec<f64>,
    /// What is left after trend and season, one value per sample.
    pub residual: Vec<f64>,
    lines: Vec<Line>,
    season: Fourier,
    n: usize,
}

#[derive(Debug, Clone, Copy)]
struct Line {
    start: usize,
    end: usize,
    a: f64,
    b: f64,
}

/// Splits `x` into trend + season + residual.
///
/// Fixed order: the period is found on the differenced series; a season is
/// fitted after removing a seasonal Theil–Sen line; changepoints are found on
/// the deseasonalised series; the trend is refitted between them and the
/// season refitted once on what the trend leaves. Both season fits clean
/// outliers against the same phase of neighbouring cycles, so a spike is
/// removed and a sharp feature that recurs every cycle is kept.
pub fn decompose(x: &[f64], opt: Options) -> Result<Decomposition, Error> {
    if x.len() < 4 {
        return Err(Error::TooShort);
    }
    if all_nan(x) {
        return Err(Error::NoValues);
    }
    let y = fill_alias(x);
    let n = y.len();
    let harmonics = if opt.harmonics <= 0 {
        3
    } else {
        opt.harmonics as usize
    };
    let max_cp = if opt.max_changepoints == 0 {
        3
    } else {
        opt.max_changepoints
    };
    let mut per: i64 = opt.period as i64;
    if per == 0 {
        per = period(&y, 0) as i64;
    }
    let per = if per < 2 || 2 * per > n as i64 {
        0
    } else {
        per as usize
    };
    let mut d = Decomposition {
        n,
        trend: vec![0.0; n],
        seasonal: vec![0.0; n],
        residual: vec![0.0; n],
        ..Decomposition::default()
    };
    let mut four = Fourier::default();
    if per > 0 {
        let (one, sigma) = phase_line(&y, per);
        // Cannot fail: per ≥ 2 and the series covers two full cycles.
        if let Ok(f) = fit_fourier(
            &phase_hampel(&sub(&y, &eval_lines(&one, n)), per, sigma),
            per,
            harmonics,
        ) {
            four = f;
        }
    }
    let mut deseason = y.to_vec();
    if let Some(cyc) = season_cycle(&four) {
        for (t, v) in deseason.iter_mut().enumerate() {
            *v = y[t] - cyc[t % cyc.len()];
        }
    }
    if max_cp > 0 {
        d.changepoints = changepoints(&deseason, max_cp as usize);
    }
    d.lines = fit_lines(&deseason, &d.changepoints);
    let trend = eval_lines(&d.lines, n);
    if per > 0 {
        let left = sub(&y, &trend);
        let sig = lag_sigma(&left, per);
        if let Ok(f) = fit_fourier(&phase_hampel(&left, per, sig), per, harmonics) {
            four = f;
        }
    }
    let cyc = season_cycle(&four);
    let mean = four.mean;
    for t in 0..n {
        let se = cyc.as_ref().map_or(0.0, |c| c[t % c.len()]);
        let tr = trend[t] + mean;
        d.trend[t] = tr;
        d.seasonal[t] = se;
        d.residual[t] = y[t] - tr - se;
    }
    d.period = per;
    d.season = four;
    Ok(d)
}

/// One full cycle of the season, taken from [`Fourier::at`] itself, or `None`
/// when there is no season.
fn season_cycle(f: &Fourier) -> Option<Vec<f64>> {
    if f.period < 2 || f.a.is_empty() {
        return None;
    }
    Some((0..f.period).map(|ph| f.at(ph as i64)).collect())
}

impl Decomposition {
    /// Extends the decomposition `h` steps: the last trend line continued,
    /// plus the season. Empty for `h == 0` or a [`classical`] result.
    pub fn forecast(&self, h: usize) -> Vec<f64> {
        let Some(last) = self.lines.last() else {
            return Vec::new();
        };
        (0..h)
            .map(|i| {
                let t = self.n + i;
                last.a
                    + last.b * (t - last.start) as f64
                    + self.season.mean
                    + self.season.at(t as i64)
            })
            .collect()
    }

    /// The fitted season (empty for no season or a [`classical`] result).
    pub fn season(&self) -> &Fourier {
        &self.season
    }
}

/// The classical moving-average decomposition, in one pass: a centred moving
/// average over one period is the trend (period+1 points with half weight at
/// each end for an even period), the detrended series averaged by phase over
/// the interior is the season, centred on zero.
///
/// The first and last `period/2` trend points, where the centred average is
/// undefined, hold the nearest defined average; the residual is
/// `x − trend − season` everywhere, so the three always add up. No period
/// detection, no breaks (`changepoints` empty), no forecast, no outlier
/// filtering. A period below 2 is an error, and so is a series shorter than
/// two full cycles.
pub fn classical(x: &[f64], period: usize) -> Result<Decomposition, Error> {
    if period < 2 {
        return Err(Error::PeriodTooSmall);
    }
    if x.len() < 2 * period {
        return Err(Error::TooShort);
    }
    if all_nan(x) {
        return Err(Error::NoValues);
    }
    let y = fill_alias(x);
    let n = y.len();
    let h = period / 2;
    let even = period.is_multiple_of(2);
    let last = n - 1 - h;
    let mut trend = vec![0.0; n];

    // The window sum is carried forward and rebuilt from scratch every period
    // points (in wn, a term at a time) so rounding does not accumulate with n.
    let m = last - h + 1;
    let mut w = 0.0;
    for &v in &y[..period] {
        w += v;
    }
    let (mut wn, mut cd) = (0.0, period);
    let fp = period as f64;
    for t in h..=last {
        let s = t - h;
        if s > 0 {
            cd -= 1;
            if cd == 0 {
                w = wn;
                wn = 0.0;
                cd = period;
            } else {
                w += y[s + period - 1] - y[s - 1];
            }
        }
        if s + period < n {
            wn += y[s + period];
        }
        let mut v = w;
        if even {
            v += 0.5 * (y[t + h] - y[t - h]);
        }
        trend[t] = v / fp;
    }

    let mut sum = vec![0.0; period];
    let (mut t, mut ph) = (h, h % period);
    while t <= last {
        let run = (period - ph).min(last + 1 - t);
        let acc = &mut sum[ph..ph + run];
        for (i, a) in acc.iter_mut().enumerate() {
            *a += y[t + i] - trend[t + i];
        }
        t += run;
        ph += run;
        if ph == period {
            ph = 0;
        }
    }
    let (base, extra, p0) = (m / period, m % period, h % period);
    let mut mean = 0.0;
    for (i, s) in sum.iter_mut().enumerate() {
        let d = (i + period - p0) % period;
        let cnt = base + usize::from(d < extra);
        *s /= cnt as f64;
        mean += *s;
    }
    mean /= fp;
    for s in sum.iter_mut() {
        *s -= mean;
    }
    let (head, tail) = (trend[h], trend[last]);
    trend[..h].fill(head);
    trend[n - h..].fill(tail);

    let mut seas = vec![0.0; n];
    seas[..period].copy_from_slice(&sum);
    let mut f = period;
    while f < n {
        let len = f.min(n - f);
        seas.copy_within(..len, f);
        f *= 2;
    }
    let residual: Vec<f64> = (0..n).map(|t| y[t] - trend[t] - seas[t]).collect();
    Ok(Decomposition {
        period,
        trend,
        seasonal: seas,
        residual,
        n,
        ..Decomposition::default()
    })
}

/// An independent least-squares line between changepoints.
fn fit_lines(y: &[f64], cps: &[usize]) -> Vec<Line> {
    let mut bounds = Vec::with_capacity(cps.len() + 2);
    bounds.push(0);
    bounds.extend_from_slice(cps);
    bounds.push(y.len());
    bounds
        .windows(2)
        .map(|w| {
            let (lo, hi) = (w[0], w[1] - 1);
            let (a, b) = ols(y, lo, hi);
            Line {
                start: lo,
                end: hi,
                a,
                b,
            }
        })
        .collect()
}

/// The first-pass line of a seasonal series: slope = median lag-period
/// difference / period (seasonal Theil–Sen), intercept = plain mean; plus the
/// robust scale of what the line leaves at one period. Needs two cycles.
fn phase_line(y: &[f64], period: usize) -> (Vec<Line>, f64) {
    let n = y.len();
    let mut d: Vec<f64> = (period..n).map(|t| y[t] - y[t - period]).collect();
    let med = median_in(&mut d);
    let b = med / period as f64;
    let mut a = 0.0;
    for (t, &v) in y.iter().enumerate() {
        a += v - b * t as f64;
    }
    for v in d.iter_mut() {
        *v = (*v - med).abs();
    }
    let sigma = median_in(&mut d) / 0.6744897501960817 / SQRT_2;
    (
        vec![Line {
            start: 0,
            end: n - 1,
            a: a / n as f64,
            b,
        }],
        sigma,
    )
}

/// [`hampel`] with the neighbours taken from the same phase of neighbouring
/// cycles. `sigma` is the robust scale of the lag-period differences. Fewer
/// than three cycles, or a non-positive scale, return `v` as given.
fn phase_hampel(v: &[f64], period: usize, sigma: f64) -> Cow<'_, [f64]> {
    let n = v.len();
    if n < 3 * period || sigma.is_nan() || sigma <= 0.0 {
        return Cow::Borrowed(v);
    }
    let limit = HAMPEL_MADS * sigma;
    let mut out = vec![0.0; n];
    let mut col = Vec::with_capacity(n / period + 1);
    let mut win = [0.0; 2 * HAMPEL_HALF + 1];
    for p in 0..period {
        col.clear();
        col.extend(v.iter().skip(p).step_by(period).copied());
        let m = col.len();
        let w = (2 * HAMPEL_HALF + 1).min(m);
        let allowed = (w - 1) / 2;
        for (k, &vi) in col.iter().enumerate() {
            let lo = k.saturating_sub(HAMPEL_HALF).min(m - w);
            let band = &col[lo..lo + w];
            let (lo_edge, hi_edge) = (vi - limit, vi + limit);
            let (mut below, mut above) = (0, 0);
            for &x in band {
                if x < lo_edge {
                    below += 1;
                }
                if x > hi_edge {
                    above += 1;
                }
            }
            let t = p + k * period;
            if below <= allowed && above <= allowed {
                out[t] = vi;
                continue;
            }
            win[..w].copy_from_slice(band);
            insertion_sort(&mut win[..w]);
            let med = if w % 2 == 0 {
                (win[w / 2 - 1] + win[w / 2]) / 2.0
            } else {
                win[w / 2]
            };
            out[t] = if (vi - med).abs() > limit { med } else { vi };
        }
    }
    Cow::Owned(out)
}

/// Insertion that carries its element and shifts the ones it passes; under a
/// bare `<` this orders NaN exactly as the Go original does.
fn insertion_sort(win: &mut [f64]) {
    for a in 1..win.len() {
        let x = win[a];
        let mut b = a;
        while b > 0 && x < win[b - 1] {
            win[b] = win[b - 1];
            b -= 1;
        }
        win[b] = x;
    }
}

fn eval_lines(ls: &[Line], n: usize) -> Vec<f64> {
    let mut out = vec![0.0; n];
    for l in ls {
        let mut t = l.start;
        while t <= l.end && t < n {
            out[t] = l.a + l.b * (t - l.start) as f64;
            t += 1;
        }
    }
    out
}

/// Fits `y = a + b·(t−lo)` over `y[lo..=hi]`.
fn ols(y: &[f64], lo: usize, hi: usize) -> (f64, f64) {
    let m = (hi - lo + 1) as f64;
    let (mut st, mut sy, mut sty, mut stt) = (0.0, 0.0, 0.0, 0.0);
    // u counts in f64: exact for any index, and cheaper than converting a
    // usize each point (x86 has no single unsigned-to-double instruction).
    let mut u = 0.0;
    for &v in &y[lo..=hi] {
        st += u;
        sy += v;
        sty += u * v;
        stt += u * u;
        u += 1.0;
    }
    let den = m * stt - st * st;
    if den == 0.0 {
        return (sy / m, 0.0);
    }
    let b = (m * sty - st * sy) / den;
    ((sy - b * st) / m, b)
}

fn line_ssr(y: &[f64], lo: usize, hi: usize) -> f64 {
    let (a, b) = ols(y, lo, hi);
    let mut s = 0.0;
    let mut u = 0.0;
    for &v in &y[lo..=hi] {
        let e = v - a - b * u;
        s += e * e;
        u += 1.0;
    }
    s
}

/// The noise level from first differences: MAD scaled to a standard
/// deviation, over √2.
fn noise_sigma(y: &[f64]) -> f64 {
    lag_sigma(y, 1)
}

/// [`noise_sigma`] over differences `lag` apart.
fn lag_sigma(y: &[f64], lag: usize) -> f64 {
    let mut d: Vec<f64> = (lag..y.len()).map(|i| y[i] - y[i - lag]).collect();
    let med = median_in(&mut d);
    for v in d.iter_mut() {
        *v = (*v - med).abs();
    }
    median_in(&mut d) / 0.6744897501960817 / SQRT_2
}

#[cfg(test)]
fn median(v: &[f64]) -> f64 {
    median_in(&mut v.to_vec())
}

/// The median of `v`, REORDERING `v`: exactly what sorting and taking the
/// middle returns (NaN sorted below every number, as Go's `sort.Float64s`),
/// found by selection in linear time. NaN for an empty slice.
fn median_in(v: &mut [f64]) -> f64 {
    let n = v.len();
    if n == 0 {
        return f64::NAN;
    }
    let mut nan = 0;
    for i in 0..n {
        if v[i].is_nan() {
            v.swap(i, nan);
            nan += 1;
        }
    }
    let k = n / 2;
    if n % 2 == 1 {
        if k < nan {
            return v[k];
        }
        let num = &mut v[nan..];
        select_kth(num, k - nan);
        return num[k - nan];
    }
    if k < nan {
        return (v[k - 1] + v[k]) / 2.0;
    }
    if k - 1 < nan {
        let lower = v[k - 1];
        let num = &mut v[nan..];
        select_kth(num, 0);
        return (lower + num[0]) / 2.0;
    }
    let j = k - 1 - nan;
    let num = &mut v[nan..];
    select_kth(num, j);
    let mut up = num[j + 1];
    for &x in &num[j + 2..] {
        if x < up {
            up = x;
        }
    }
    (num[j] + up) / 2.0
}

/// Quickselect with a median-of-three pivot: leaves the k-th smallest at
/// `v[k]`, no greater before, no less after. `v` must hold no NaN.
fn select_kth(v: &mut [f64], k: usize) {
    if v.is_empty() {
        return;
    }
    let (mut lo, mut hi) = (0usize, v.len() - 1);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if v[mid] < v[lo] {
            v.swap(mid, lo);
        }
        if v[hi] < v[mid] {
            v.swap(hi, mid);
            if v[mid] < v[lo] {
                v.swap(mid, lo);
            }
        }
        let p = v[mid];
        // Hoare partition on signed cursors: j can step to lo − 1.
        let (mut i, mut j) = (lo as isize, hi as isize);
        while i <= j {
            while v[i as usize] < p {
                i += 1;
            }
            while v[j as usize] > p {
                j -= 1;
            }
            if i <= j {
                v.swap(i as usize, j as usize);
                i += 1;
                j -= 1;
            }
        }
        let k = k as isize;
        if k <= j {
            hi = j as usize;
        } else if k >= i {
            lo = i as usize;
        } else {
            return;
        }
    }
}

fn sum_sq(v: &[f64]) -> f64 {
    let mut s = 0.0;
    for &x in v {
        s += x * x;
    }
    s
}

fn sub(a: &[f64], b: &[f64]) -> Vec<f64> {
    a.iter().zip(b).map(|(x, y)| x - y).collect()
}

/// [`fill`] for a series with a NaN, the series itself otherwise.
fn fill_alias(x: &[f64]) -> Cow<'_, [f64]> {
    if x.iter().any(|v| v.is_nan()) {
        Cow::Owned(fill(x))
    } else {
        Cow::Borrowed(x)
    }
}

/// Forward-fills NaN; leading NaNs take the first real value; all-NaN gives
/// zeros.
fn fill(x: &[f64]) -> Vec<f64> {
    let Some(&first) = x.iter().find(|v| !v.is_nan()) else {
        return vec![0.0; x.len()];
    };
    let mut last = first;
    x.iter()
        .map(|&v| {
            if v.is_nan() {
                last
            } else {
                last = v;
                v
            }
        })
        .collect()
}

fn all_nan(x: &[f64]) -> bool {
    x.iter().all(|v| v.is_nan())
}

/// Gaussian elimination with partial pivoting; `None` for a singular system.
fn solve(a: &[Vec<f64>], b: &[f64]) -> Option<Vec<f64>> {
    let n = b.len();
    let mut m: Vec<Vec<f64>> = a
        .iter()
        .zip(b)
        .map(|(row, &bi)| {
            let mut r = row.clone();
            r.push(bi);
            r
        })
        .collect();
    for c in 0..n {
        let mut p = c;
        for r in c + 1..n {
            if m[r][c].abs() > m[p][c].abs() {
                p = r;
            }
        }
        if m[p][c].abs() < 1e-12 {
            return None;
        }
        m.swap(c, p);
        for r in c + 1..n {
            let f = m[r][c] / m[c][c];
            for k in c..=n {
                let v = m[c][k];
                m[r][k] -= f * v;
            }
        }
    }
    let mut x = vec![0.0; n];
    for r in (0..n).rev() {
        let mut s = m[r][n];
        for k in r + 1..n {
            s -= m[r][k] * x[k];
        }
        x[r] = s / m[r][r];
    }
    Some(x)
}

/// hampelHalf: half-width of the comparison window (seven points).
const HAMPEL_HALF: usize = 3;
/// hampelMADs: robust standard deviations a point may sit from its local median.
const HAMPEL_MADS: f64 = 4.0;

/// `v` with isolated outliers replaced by their local median (a Hampel filter
/// with a global scale from [`noise_sigma`]). A zero scale, or fewer than
/// eight points, return `v` as given. Near the ends the window slides inward.
fn hampel(v: &[f64]) -> Cow<'_, [f64]> {
    let n = v.len();
    let width = 2 * HAMPEL_HALF + 1;
    if n < width + 1 {
        return Cow::Borrowed(v);
    }
    let sigma = noise_sigma(v);
    if sigma.is_nan() || sigma <= 0.0 {
        return Cow::Borrowed(v);
    }
    let limit = HAMPEL_MADS * sigma;
    let mut out = vec![0.0; n];
    let mut win = [0.0; 2 * HAMPEL_HALF + 1];
    let half = width / 2;
    let clean = !v.iter().any(|w| w.is_nan());
    for i in 0..n {
        let lo = i.saturating_sub(HAMPEL_HALF).min(n - width);
        let band = &v[lo..lo + width];
        let vi = v[i];
        if clean {
            // The median can only leave [vi−limit, vi+limit] if more than half
            // the window lies beyond one edge; when neither count gets there
            // the point stays, with no sort. A proof, not a guess.
            let (lo_edge, hi_edge) = (vi - limit, vi + limit);
            let (mut below, mut above) = (0, 0);
            for &w in band {
                if w < lo_edge {
                    below += 1;
                }
                if w > hi_edge {
                    above += 1;
                }
            }
            if below <= half && above <= half {
                out[i] = vi;
                continue;
            }
        }
        win.copy_from_slice(band);
        insertion_sort(&mut win);
        let med = win[width / 2];
        out[i] = if (vi - med).abs() > limit { med } else { vi };
    }
    Cow::Owned(out)
}

/// The median of a copy of `v`, by sorting (NaN first, as Go's sort).
#[cfg(test)]
fn median_of(v: &[f64]) -> f64 {
    let mut c = v.to_vec();
    sort_float64s(&mut c);
    let n = c.len();
    if n % 2 == 1 {
        c[n / 2]
    } else {
        (c[n / 2 - 1] + c[n / 2]) / 2.0
    }
}

/// Go's `sort.Float64s` order: NaN below every number, then ascending.
#[cfg(test)]
fn sort_float64s(v: &mut [f64]) {
    v.sort_by(|a, b| match (a.is_nan(), b.is_nan()) {
        (true, true) => std::cmp::Ordering::Equal,
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal),
    });
}
