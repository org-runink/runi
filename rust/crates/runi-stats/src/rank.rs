// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Spearman rank correlation over a packed-key radix ranking.

use std::cell::RefCell;

use crate::Error;

/// The rank correlation: Pearson applied to the ranks, with ties given their
/// average rank. It detects any monotonic relationship, straight or not.
///
/// Values that are equal tie, and a tied group takes the average of the ranks
/// it spans. -0 ties with +0, because they are the same number. Every NaN
/// counts as one value, tied with the other NaNs and ranked above every
/// number. NaN (not 0) when either column is constant.
///
/// The ranks are never materialised: each column is reduced, as it is ranked,
/// to d = 2·rank − (n+1), whose sums are whole numbers carried exactly by
/// f64 up to n of roughly 300,000. Columns are indexed in 32 bits, so n must
/// stay below 2³¹.
pub fn spearman(x: &[f64], y: &[f64]) -> Result<f64, Error> {
    if x.len() != y.len() {
        return Err(Error::LengthMismatch);
    }
    if x.len() < 2 {
        return Err(Error::Empty);
    }
    let run = |w: &mut RankWork| {
        w.prepare(x.len());
        let sxx = w.rank_devs(x);
        let (sxy, syy) = w.cross_devs(y);
        (sxx, sxy, syy)
    };
    // One scratch per thread, reused between calls. A call made while this
    // thread's scratch is somehow busy (or during thread teardown) uses a
    // fresh one rather than failing.
    let (sxx, sxy, syy) = RANK_WORK
        .try_with(|cell| match cell.try_borrow_mut() {
            Ok(mut w) => run(&mut w),
            Err(_) => run(&mut RankWork::default()),
        })
        .unwrap_or_else(|_| run(&mut RankWork::default()));
    let den = (sxx * syy).sqrt();
    if den == 0.0 {
        return Ok(f64::NAN);
    }
    Ok(sxy / den)
}

thread_local! {
    static RANK_WORK: RefCell<RankWork> = RefCell::new(RankWork::default());
}

/// The scratch one Spearman call reuses for both columns: the full rank keys
/// in arrival order, the sort's two ping-pong buffers, the keys again in
/// sorted order, and the first column's deviations.
#[derive(Default)]
pub(crate) struct RankWork {
    n: usize,
    keys: Vec<u64>,
    packed: Vec<u64>,
    tmp: Vec<u64>,
    skeys: Vec<u64>,
    dev: Vec<i32>,
}

impl RankWork {
    /// Sizes the scratch for n elements, growing only when it must.
    pub(crate) fn prepare(&mut self, n: usize) {
        if self.keys.len() < n {
            self.keys = vec![0; n];
            self.packed = vec![0; n];
            self.tmp = vec![0; n];
            self.skeys = vec![0; n];
            self.dev = vec![0; n];
        }
        self.n = n;
    }

    /// Runs [`sort_by_value`] over x and returns (sorted keys, packed words).
    #[cfg(test)]
    pub(crate) fn sort_by_value_for_test(&mut self, x: &[f64]) -> (Vec<u64>, Vec<u64>) {
        let n = self.n;
        let in_packed = sort_by_value(
            x,
            &mut self.keys[..n],
            &mut self.packed[..n],
            &mut self.tmp[..n],
            &mut self.skeys[..n],
        );
        let p = if in_packed { &self.packed } else { &self.tmp };
        (self.skeys[..n].to_vec(), p[..n].to_vec())
    }

    /// Ranks x and writes d = 2·rank − (n+1) for each element into the
    /// scratch, returning the sum of d².
    pub(crate) fn rank_devs(&mut self, x: &[f64]) -> f64 {
        let n = self.n;
        let in_packed = sort_by_value(
            x,
            &mut self.keys[..n],
            &mut self.packed[..n],
            &mut self.tmp[..n],
            &mut self.skeys[..n],
        );
        let packed = if in_packed {
            &self.packed[..n]
        } else {
            &self.tmp[..n]
        };
        let skeys = &self.skeys[..n];
        let dev = &mut self.dev[..n];
        let mut sxx = 0.0;
        let mut i = 0;
        while i < n {
            let mut j = i;
            while j + 1 < n && skeys[j + 1] == skeys[i] {
                j += 1;
            }
            // Ranks i+1..=j+1 averaged, doubled and centred: i+j+1-n.
            let d = (i + j + 1) as i64 - n as i64;
            let fd = d as f64;
            sxx += fd * fd * (j - i + 1) as f64;
            for &p in &packed[i..=j] {
                dev[p as u32 as usize] = d as i32;
            }
            i = j + 1;
        }
        sxx
    }

    /// Ranks y the same way, folding each deviation straight into Σdy² and
    /// Σdx·dy against the deviations [`RankWork::rank_devs`] left behind.
    pub(crate) fn cross_devs(&mut self, y: &[f64]) -> (f64, f64) {
        let n = self.n;
        let in_packed = sort_by_value(
            y,
            &mut self.keys[..n],
            &mut self.packed[..n],
            &mut self.tmp[..n],
            &mut self.skeys[..n],
        );
        let packed = if in_packed {
            &self.packed[..n]
        } else {
            &self.tmp[..n]
        };
        let skeys = &self.skeys[..n];
        let dev = &self.dev[..n];
        let (mut sxy, mut syy) = (0.0, 0.0);
        let mut i = 0;
        while i < n {
            let mut j = i;
            while j + 1 < n && skeys[j + 1] == skeys[i] {
                j += 1;
            }
            let fd = ((i + j + 1) as i64 - n as i64) as f64;
            syy += fd * fd * (j - i + 1) as f64;
            let mut acc = 0.0;
            for &p in &packed[i..=j] {
                acc += f64::from(dev[p as u32 as usize]);
            }
            sxy += fd * acc;
            i = j + 1;
        }
        (sxy, syy)
    }
}

type Hist = [[u32; 256]; 4];

/// Puts x's rank keys in ascending order next to the positions they came
/// from: afterwards `skeys[t]` is a tie marker for the t'th smallest value and
/// the low 32 bits of the packed word are the index it had in x. Returns true
/// when the packed words ended in `packed`, false when they ended in `tmp`.
///
/// Each element becomes one u64 holding its key's top 32 bits above its
/// index; four 8-bit radix passes over the top half order that, with every
/// histogram counted in the same pass that builds the keys and any pass whose
/// digit is uniform skipped. Runs the top 32 bits leave undecided are settled
/// by [`resolve_run`].
pub(crate) fn sort_by_value(
    x: &[f64],
    keys: &mut [u64],
    packed: &mut [u64],
    tmp: &mut [u64],
    skeys: &mut [u64],
) -> bool {
    let n = x.len();
    let mut hist: Hist = [[0; 256]; 4];
    for (i, &v) in x.iter().enumerate() {
        let k = rank_key(v);
        keys[i] = k;
        let p = (k & !0xFFFF_FFFFu64) | u64::from(i as u32);
        packed[i] = p;
        hist[0][((p >> 32) & 0xFF) as usize] += 1;
        hist[1][((p >> 40) & 0xFF) as usize] += 1;
        hist[2][((p >> 48) & 0xFF) as usize] += 1;
        hist[3][(p >> 56) as usize] += 1;
    }
    if n == 0 {
        return true;
    }
    let in_tmp = radix_high32(packed, tmp, &mut hist);
    let (sorted, spare): (&mut [u64], &mut [u64]) =
        if in_tmp { (tmp, packed) } else { (packed, tmp) };
    // A value alone in its 32-bit prefix is its own tie group, and its packed
    // word (unique by its index) is its marker. Runs sharing a prefix get
    // their full keys as markers.
    let mut start = 0;
    for t in 1..=n {
        if t == n || sorted[t] >> 32 != sorted[start] >> 32 {
            if t - start == 1 {
                skeys[start] = sorted[start];
            } else {
                resolve_run(
                    &mut sorted[start..t],
                    &mut skeys[start..t],
                    &mut spare[start..t],
                    keys,
                );
            }
            start = t;
        }
    }
    !in_tmp
}

/// Orders words by their top 32 bits in four 8-bit passes, least significant
/// first, ping-ponging between src and dst. hist must already hold the four
/// digit histograms; it is consumed. Returns true when the result is in dst.
fn radix_high32(src: &mut [u64], dst: &mut [u64], hist: &mut Hist) -> bool {
    let n = src.len() as u32;
    let mut in_dst = false;
    let (mut a, mut b) = (src, dst);
    for (q, h) in hist.iter_mut().enumerate() {
        let shift = 32 + q * 8;
        if h[((a[0] >> shift) & 0xFF) as usize] == n {
            continue;
        }
        let mut sum = 0u32;
        for c in h.iter_mut() {
            let v = *c;
            *c = sum;
            sum += v;
        }
        for &p in a.iter() {
            let d = ((p >> shift) & 0xFF) as usize;
            let at = h[d];
            h[d] = at + 1;
            b[at as usize] = p;
        }
        std::mem::swap(&mut a, &mut b);
        in_dst = !in_dst;
    }
    in_dst
}

/// Where resolving a run stops being worth an insertion sort.
const RUN_RADIX_CUTOFF: usize = 24;

/// Orders one run of elements whose keys agree in their top 32 bits and fills
/// skeys with their full keys as tie markers. Nothing needs reordering when
/// every key in the run is the same value, which is what a tied group is.
fn resolve_run(packed: &mut [u64], skeys: &mut [u64], spare: &mut [u64], keys: &[u64]) {
    let first = keys[packed[0] as u32 as usize];
    let mut uniform = true;
    for (s, &p) in skeys.iter_mut().zip(packed.iter()) {
        let k = keys[p as u32 as usize];
        *s = k;
        if k != first {
            uniform = false;
        }
    }
    if !uniform {
        sort_run(packed, skeys, spare);
    }
}

fn sort_run(packed: &mut [u64], skeys: &mut [u64], spare: &mut [u64]) {
    let m = packed.len();
    if m <= RUN_RADIX_CUTOFF {
        for i in 1..m {
            let (k, p) = (skeys[i], packed[i]);
            let mut j = i;
            while j > 0 && skeys[j - 1] > k {
                skeys[j] = skeys[j - 1];
                packed[j] = packed[j - 1];
                j -= 1;
            }
            skeys[j] = k;
            packed[j] = p;
        }
        return;
    }
    // Repack onto the 32 undecided bits and sort on those; the high half of
    // packed is scratch here, since only its low half (the index) is read.
    let high = skeys[0] & !0xFFFF_FFFFu64;
    let mut hist: Hist = [[0; 256]; 4];
    for (p, &s) in packed.iter_mut().zip(skeys.iter()) {
        let w = (s << 32) | (*p & 0xFFFF_FFFF);
        *p = w;
        hist[0][((w >> 32) & 0xFF) as usize] += 1;
        hist[1][((w >> 40) & 0xFF) as usize] += 1;
        hist[2][((w >> 48) & 0xFF) as usize] += 1;
        hist[3][(w >> 56) as usize] += 1;
    }
    if radix_high32(packed, spare, &mut hist) {
        packed.copy_from_slice(spare);
    }
    for (s, &p) in skeys.iter_mut().zip(packed.iter()) {
        *s = high | (p >> 32);
    }
}

/// Maps a float onto a u64 whose unsigned order is the value's numeric order,
/// with -0 folded onto +0 (they are the same number and must tie) and every
/// NaN collapsed to one key above every number, infinities included.
pub(crate) fn rank_key(v: f64) -> u64 {
    if v.is_nan() {
        return u64::MAX;
    }
    let mut b = v.to_bits();
    if b == 1 << 63 {
        b = 0;
    }
    // Flip every bit of a negative, set the sign bit of a positive.
    b ^ (((b as i64) >> 63) as u64 | (1 << 63))
}
impl RankWork {
    /// The deviations of the column last ranked by [`RankWork::rank_devs`].
    #[cfg(test)]
    pub(crate) fn devs(&self) -> &[i32] {
        &self.dev[..self.n]
    }
}
