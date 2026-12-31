// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Describe a column: moments, extremes, quantiles, MAD, Pearson.

use crate::Error;

/// The arithmetic mean. NaN for an empty slice, since the mean of nothing is
/// not zero.
///
/// Compensated (Kahan–Neumaier) summation, so a long series of similar
/// magnitudes does not lose low-order bits; and a sum that overflows on values
/// whose mean is representable falls back to averaging a scaled copy.
pub fn mean(x: &[f64]) -> f64 {
    if x.is_empty() {
        return f64::NAN;
    }
    let (mut sum, mut c) = (0.0f64, 0.0f64);
    for &v in x {
        let t = sum + v;
        if sum.abs() >= v.abs() {
            c += (sum - t) + v;
        } else {
            c += (v - t) + sum;
        }
        sum = t;
    }
    let out = (sum + c) / x.len() as f64;
    if out.is_finite() {
        return out;
    }
    mean_scaled(x, out)
}

/// Averages x after dividing through by its largest magnitude, so the running
/// sum cannot overflow. `fast` is returned unchanged when x holds a NaN or an
/// infinity (the mean is undefined, not merely unrepresentable) or is all zero.
/// Its guards are unreachable through [`mean`], which is why it is separate:
/// it lets them be tested with the inputs they exist for.
pub(crate) fn mean_scaled(x: &[f64], fast: f64) -> f64 {
    let mut scale = 0.0f64;
    for &v in x {
        if !v.is_finite() {
            return fast;
        }
        let a = v.abs();
        if a > scale {
            scale = a;
        }
    }
    if scale == 0.0 {
        return fast;
    }
    let (mut sum, mut c) = (0.0f64, 0.0f64);
    for &v in x {
        let v = v / scale;
        let t = sum + v;
        if sum.abs() >= v.abs() {
            c += (sum - t) + v;
        } else {
            c += (v - t) + sum;
        }
        sum = t;
    }
    (sum + c) / x.len() as f64 * scale
}

/// The SAMPLE variance, dividing by n-1. Use [`pop_variance`] when the slice
/// is the whole population. Fewer than two values give NaN.
pub fn variance(x: &[f64]) -> f64 {
    if x.len() < 2 {
        return f64::NAN;
    }
    let m = mean(x);
    let (mut s, mut c) = (0.0f64, 0.0f64);
    for &v in x {
        let d = v - m;
        let y = d * d - c;
        let t = s + y;
        c = (t - s) - y;
        s = t;
    }
    s / (x.len() - 1) as f64
}

/// The population variance, dividing by n. NaN for an empty slice.
pub fn pop_variance(x: &[f64]) -> f64 {
    if x.is_empty() {
        return f64::NAN;
    }
    let m = mean(x);
    let mut s = 0.0;
    for &v in x {
        let d = v - m;
        s += d * d;
    }
    s / x.len() as f64
}

/// The sample standard deviation: the square root of [`variance`].
pub fn std_dev(x: &[f64]) -> f64 {
    variance(x).sqrt()
}

/// The population standard deviation: the square root of [`pop_variance`].
pub fn pop_std_dev(x: &[f64]) -> f64 {
    pop_variance(x).sqrt()
}

/// The smallest value. NaN for an empty slice; a NaN in the input propagates.
pub fn min(x: &[f64]) -> f64 {
    extreme(x, true)
}

/// The largest value. NaN for an empty slice; a NaN in the input propagates.
pub fn max(x: &[f64]) -> f64 {
    extreme(x, false)
}

fn extreme(x: &[f64], want_min: bool) -> f64 {
    let Some((&first, rest)) = x.split_first() else {
        return f64::NAN;
    };
    let mut out = first;
    for &v in rest {
        if v.is_nan() || out.is_nan() {
            return f64::NAN;
        }
        if (want_min && v < out) || (!want_min && v > out) {
            out = v;
        }
    }
    out
}

/// The longest column [`quantile`] orders on the stack. Insertion is
/// quadratic, and at this length it still beats a partition pass and the
/// allocation a heap copy costs.
pub(crate) const SMALL_QUANTILE: usize = 32;

/// Where selecting individual positions stops paying in [`quantiles`].
const SELECT_CUTOFF: usize = 16;

fn q_in_range(q: f64) -> bool {
    (0.0..=1.0).contains(&q)
}

/// The q-th quantile of x for q in [0,1], by linear interpolation between
/// order statistics: NumPy's default and R's type 7.
///
/// It does not modify x. A column of up to 32 values is ordered on the stack
/// with no allocation; a longer one is copied once and only the positions the
/// quantile reads are put in place. NaN if x is empty, holds a NaN, or q is
/// outside [0,1]. For several quantiles of one column use [`quantiles`].
pub fn quantile(x: &[f64], q: f64) -> f64 {
    let n = x.len();
    if n == 0 || !q_in_range(q) {
        return f64::NAN;
    }
    if n <= SMALL_QUANTILE {
        let mut buf = [0.0f64; SMALL_QUANTILE];
        let s = &mut buf[..n];
        for (i, &v) in x.iter().enumerate() {
            if v.is_nan() {
                return f64::NAN;
            }
            let mut j = i;
            while j > 0 && v < s[j - 1] {
                s[j] = s[j - 1];
                j -= 1;
            }
            s[j] = v;
        }
        return quantile_of_sorted(s, q);
    }
    let mut s = Vec::with_capacity(n);
    for &v in x {
        if v.is_nan() {
            return f64::NAN;
        }
        s.push(v);
    }
    let pos = q * (n - 1) as f64;
    let (lo, hi) = (pos.floor() as usize, pos.ceil() as usize);
    quick_select(&mut s, 0, n - 1, lo);
    if hi != lo {
        quick_select(&mut s, lo, n - 1, hi);
    }
    quantile_of_sorted(&s, q)
}

/// Several quantiles of x from ONE copy, in the order asked for.
///
/// A handful of quantiles selects just the positions they read (linear); many
/// of them order the copy with a radix sort over the IEEE-754 bit patterns.
/// Every quantile is NaN if x is empty or holds a NaN, and an individual one
/// is NaN if its q is outside [0,1]. Use [`drop_nan`] first to summarise a
/// column with gaps.
pub fn quantiles(x: &[f64], qs: &[f64]) -> Vec<f64> {
    if x.is_empty() {
        return vec![f64::NAN; qs.len()];
    }
    let mut s = Vec::with_capacity(x.len());
    for &v in x {
        if v.is_nan() {
            return vec![f64::NAN; qs.len()];
        }
        s.push(v);
    }
    let need = needed_indices(s.len(), qs);
    if need.len() <= SELECT_CUTOFF {
        multi_select(&mut s, &need);
    } else {
        radix_sort_floats(&mut s);
    }
    qs.iter().map(|&q| quantile_of_sorted(&s, q)).collect()
}

/// The sorted, deduplicated order statistics the given quantiles read, for a
/// column of length n.
fn needed_indices(n: usize, qs: &[f64]) -> Vec<usize> {
    let mut seen = Vec::with_capacity(2 * qs.len());
    if n < 2 {
        return seen;
    }
    for &q in qs {
        if !q_in_range(q) {
            continue;
        }
        let pos = q * (n - 1) as f64;
        seen.push(pos.floor() as usize);
        seen.push(pos.ceil() as usize);
    }
    seen.sort_unstable();
    seen.dedup();
    seen
}

/// Puts each index in ks (ascending, deduplicated) holding the value it would
/// hold if s were fully sorted. The window only ever moves forward.
fn multi_select(s: &mut [f64], ks: &[usize]) {
    let mut left = 0;
    let hi = s.len() - 1;
    for &k in ks {
        quick_select(s, left, hi, k);
        left = k;
    }
}

/// Puts s[k] where it belongs within s[lo..=hi]. Falls back to ordering the
/// range once it has partitioned more times than a well-behaved input needs.
fn quick_select(s: &mut [f64], mut lo: usize, mut hi: usize, k: usize) {
    let mut budget = 2 * bit_len(hi - lo + 1);
    while lo < hi {
        if budget == 0 {
            radix_sort_floats(&mut s[lo..=hi]);
            return;
        }
        budget -= 1;
        let p = partition(s, lo, hi);
        match k.cmp(&p) {
            std::cmp::Ordering::Equal => return,
            std::cmp::Ordering::Less => hi = p - 1,
            std::cmp::Ordering::Greater => lo = p + 1,
        }
    }
}

fn bit_len(v: usize) -> u32 {
    usize::BITS - v.leading_zeros()
}

/// Median-of-three pivot parked at hi, then Lomuto; returns the pivot's final
/// position.
fn partition(s: &mut [f64], lo: usize, hi: usize) -> usize {
    let mid = lo + (hi - lo) / 2;
    if s[mid] < s[lo] {
        s.swap(mid, lo);
    }
    if s[hi] < s[lo] {
        s.swap(hi, lo);
    }
    if s[hi] < s[mid] {
        s.swap(hi, mid);
    }
    s.swap(mid, hi);
    let pivot = s[hi];
    let mut i = lo;
    for j in lo..hi {
        if s[j] < pivot {
            s.swap(i, j);
            i += 1;
        }
    }
    s.swap(i, hi);
    i
}

/// x sorted ascending, or None if x holds a NaN. x is untouched. [`describe`]
/// sorts its NaN-free copy in place instead, so only the tests call this.
#[cfg(test)]
pub(crate) fn sorted_copy(x: &[f64]) -> Option<Vec<f64>> {
    if x.iter().any(|v| v.is_nan()) {
        return None;
    }
    let mut out = x.to_vec();
    radix_sort_floats(&mut out);
    Some(out)
}

/// Orders non-NaN floats in place by radix over their bit patterns.
pub(crate) fn radix_sort_floats(s: &mut [f64]) {
    if s.len() < 2 {
        return;
    }
    let mut keys: Vec<u64> = s.iter().map(|&v| sortable_bits(v)).collect();
    radix_sort_keys(&mut keys);
    for (d, &k) in s.iter_mut().zip(&keys) {
        *d = unsortable_bits(k);
    }
}

/// The interpolation, given data already in order.
pub(crate) fn quantile_of_sorted(s: &[f64], q: f64) -> f64 {
    if !q_in_range(q) {
        return f64::NAN;
    }
    if s.len() == 1 {
        return s[0];
    }
    let pos = q * (s.len() - 1) as f64;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    if lo == hi {
        return s[lo];
    }
    let frac = pos - lo as f64;
    s[lo] * (1.0 - frac) + s[hi] * frac
}

/// The 0.5 quantile.
pub fn median(x: &[f64]) -> f64 {
    quantile(x, 0.5)
}

/// The interquartile range, Q3 − Q1: a spread a few extreme values cannot move.
pub fn iqr(x: &[f64]) -> f64 {
    quantile(x, 0.75) - quantile(x, 0.25)
}

/// The median absolute deviation: the median of |xᵢ − median(x)|.
///
/// NaN propagates, exactly as it does through [`median`], and an empty input
/// is NaN.
pub fn mad(x: &[f64]) -> f64 {
    let med = median(x);
    let dev: Vec<f64> = x.iter().map(|&v| (v - med).abs()).collect();
    median(&dev)
}

/// What [`describe`] reports: the shape of a column at a glance.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Summary {
    /// Values actually used.
    pub n: usize,
    /// Values that were NaN, excluded from every figure below.
    pub nan: usize,
    /// Arithmetic mean.
    pub mean: f64,
    /// Sample standard deviation.
    pub std_dev: f64,
    /// Smallest value.
    pub min: f64,
    /// First quartile.
    pub q1: f64,
    /// Median.
    pub median: f64,
    /// Third quartile.
    pub q3: f64,
    /// Largest value.
    pub max: f64,
}

/// Summarises a column, the way you would look at it first.
///
/// Unlike the rest of this crate, `describe` DOES exclude NaN — and reports
/// how many in [`Summary::nan`], so the omission is visible.
pub fn describe(x: &[f64]) -> Summary {
    let (clean, nans) = drop_nan(x);
    let mut s = Summary {
        n: clean.len(),
        nan: nans,
        mean: f64::NAN,
        std_dev: f64::NAN,
        min: f64::NAN,
        q1: f64::NAN,
        median: f64::NAN,
        q3: f64::NAN,
        max: f64::NAN,
    };
    if clean.is_empty() {
        return s;
    }
    s.mean = mean(&clean);
    s.std_dev = std_dev(&clean);
    let mut sorted = clean;
    radix_sort_floats(&mut sorted); // no NaN left, so this cannot fail
    s.min = sorted[0];
    s.max = sorted[sorted.len() - 1];
    s.q1 = quantile_of_sorted(&sorted, 0.25);
    s.median = quantile_of_sorted(&sorted, 0.5);
    s.q3 = quantile_of_sorted(&sorted, 0.75);
    s
}

/// x without its NaN values, and how many were removed. x is not modified.
pub fn drop_nan(x: &[f64]) -> (Vec<f64>, usize) {
    let mut clean = Vec::with_capacity(x.len());
    let mut removed = 0;
    for &v in x {
        if v.is_nan() {
            removed += 1;
        } else {
            clean.push(v);
        }
    }
    (clean, removed)
}

/// The linear correlation coefficient between x and y, in [-1,1].
///
/// LINEAR association only; reach for [`spearman`](crate::spearman) when the
/// relationship may be monotonic but not straight. NaN (not 0) when either
/// column is constant: "undefined" is not "unrelated".
///
/// One pass over shifted data (each column shifted by its first value), which
/// keeps the accuracy of the centred form without its three passes.
pub fn pearson(x: &[f64], y: &[f64]) -> Result<f64, Error> {
    if x.len() != y.len() {
        return Err(Error::LengthMismatch);
    }
    if x.len() < 2 {
        return Err(Error::Empty);
    }
    let (kx, ky) = (x[0], y[0]);
    let (mut sx, mut sy, mut sxx, mut syy, mut sxy) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (&xv, &yv) in x.iter().zip(y) {
        let dx = xv - kx;
        let dy = yv - ky;
        sx += dx;
        sy += dy;
        sxx += dx * dx;
        syy += dy * dy;
        sxy += dx * dy;
    }
    let n = x.len() as f64;
    // mean*sum rather than sum*sum/n, so no intermediate exceeds the sum of
    // squares it is subtracted from (Cauchy–Schwarz).
    let (mx, my) = (sx / n, sy / n);
    let cxx = sxx - mx * sx;
    let cyy = syy - my * sy;
    let cxy = sxy - mx * sy;
    // Two roots multiplied, not one root of the product: neither overflows nor
    // underflows at the ends of the range.
    let den = cxx.sqrt() * cyy.sqrt();
    if den == 0.0 {
        return Ok(f64::NAN);
    }
    Ok(cxy / den)
}

/// Maps a float onto a u64 whose unsigned order is the float's numeric order.
/// NaN sorts above every number.
pub(crate) fn sortable_bits(v: f64) -> u64 {
    let b = v.to_bits();
    if b & (1 << 63) != 0 {
        !b
    } else {
        b | (1 << 63)
    }
}

/// The inverse of [`sortable_bits`].
pub(crate) fn unsortable_bits(b: u64) -> f64 {
    if b & (1 << 63) != 0 {
        f64::from_bits(b & !(1 << 63))
    } else {
        f64::from_bits(!b)
    }
}

/// Eight-pass LSD radix over bit patterns, skipping a pass whose byte is the
/// same in every key.
pub(crate) fn radix_sort_keys(keys: &mut [u64]) {
    let n = keys.len();
    if n < 2 {
        return;
    }
    let mut tmp = vec![0u64; n];
    let mut count = [0usize; 256];
    for shift in (0..64).step_by(8) {
        count.fill(0);
        for &k in keys.iter() {
            count[((k >> shift) & 0xFF) as usize] += 1;
        }
        if count[((keys[0] >> shift) & 0xFF) as usize] == n {
            continue;
        }
        let mut sum = 0;
        for c in count.iter_mut() {
            let v = *c;
            *c = sum;
            sum += v;
        }
        for &k in keys.iter() {
            let b = ((k >> shift) & 0xFF) as usize;
            tmp[count[b]] = k;
            count[b] += 1;
        }
        keys.copy_from_slice(&tmp);
    }
}
