// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

// ports spearman_sprk_test.go
//
// ranks_old / pearson_old / spearman_old are the implementations the packed
// ranking replaced, kept so the new ones can be held against them;
// ranks_ref is a deliberately naive comparison sort, the real authority.
// testing/quick's Generate(r, size) is ported as `column(r)` with Go's
// default size of 50, driven `QUICK_COUNT` times.

use super::{QUICK_SIZE, Rng};
use crate::rank::{RankWork, rank_key};
use crate::summary::sortable_bits;
use crate::*;

const QUICK_COUNT: usize = 4000;

/// Numeric equality, with all NaNs counted as one value; -0 ties with +0.
fn same_value(a: f64, b: f64) -> bool {
    a == b || (a.is_nan() && b.is_nan())
}

/// Numeric order, with every NaN above every number.
fn less_value(a: f64, b: f64) -> bool {
    let (an, bn) = (a.is_nan(), b.is_nan());
    if an || bn {
        return !an && bn;
    }
    a < b
}

/// 1-based ranks, tied groups averaged, by a stable comparison sort.
pub(crate) fn ranks_ref(x: &[f64]) -> Vec<f64> {
    let n = x.len();
    let mut ord: Vec<usize> = (0..n).collect();
    ord.sort_by(|&a, &b| {
        if less_value(x[a], x[b]) {
            std::cmp::Ordering::Less
        } else if less_value(x[b], x[a]) {
            std::cmp::Ordering::Greater
        } else {
            std::cmp::Ordering::Equal
        }
    });
    let mut out = vec![0.0; n];
    let mut i = 0;
    while i < n {
        let mut j = i;
        while j + 1 < n && same_value(x[ord[j + 1]], x[ord[i]]) {
            j += 1;
        }
        let avg = ((i + 1) as f64 + (j + 1) as f64) / 2.0;
        for &k in &ord[i..=j] {
            out[k] = avg;
        }
        i = j + 1;
    }
    out
}

fn radix_sort_old(keys: &mut [u64], idx: &mut [i32]) {
    let n = keys.len();
    if n < 2 {
        return;
    }
    let mut tmp_k = vec![0u64; n];
    let mut tmp_i = vec![0i32; n];
    let mut count = [0usize; 256];
    for shift in (0..64).step_by(8) {
        count.fill(0);
        for &k in keys.iter() {
            count[((k >> shift) & 0xff) as usize] += 1;
        }
        if count[((keys[0] >> shift) & 0xff) as usize] == n {
            continue;
        }
        let mut sum = 0;
        for c in count.iter_mut() {
            let v = *c;
            *c = sum;
            sum += v;
        }
        for (i, &k) in keys.iter().enumerate() {
            let d = ((k >> shift) & 0xff) as usize;
            let p = count[d];
            count[d] = p + 1;
            tmp_k[p] = k;
            tmp_i[p] = idx[i];
        }
        keys.copy_from_slice(&tmp_k);
        idx.copy_from_slice(&tmp_i);
    }
}

fn ranks_old(x: &[f64]) -> Vec<f64> {
    let n = x.len();
    let mut keys: Vec<u64> = x.iter().map(|&v| sortable_bits(v)).collect();
    let mut idx: Vec<i32> = (0..n as i32).collect();
    radix_sort_old(&mut keys, &mut idx);
    let mut out = vec![0.0; n];
    let mut i = 0;
    while i < n {
        let mut j = i;
        while j + 1 < n && keys[j + 1] == keys[i] {
            j += 1;
        }
        let avg = ((i + 1) as f64 + (j + 1) as f64) / 2.0;
        for &k in &idx[i..=j] {
            out[k as usize] = avg;
        }
        i = j + 1;
    }
    out
}

/// The three-pass Pearson the one-pass form replaced.
pub(crate) fn pearson_old(x: &[f64], y: &[f64]) -> Result<f64, Error> {
    if x.len() != y.len() {
        return Err(Error::LengthMismatch);
    }
    if x.len() < 2 {
        return Err(Error::Empty);
    }
    let (mx, my) = (mean(x), mean(y));
    let (mut sxy, mut sxx, mut syy) = (0.0, 0.0, 0.0);
    for (&a, &b) in x.iter().zip(y) {
        let (dx, dy) = (a - mx, b - my);
        sxy += dx * dy;
        sxx += dx * dx;
        syy += dy * dy;
    }
    let den = (sxx * syy).sqrt();
    if den == 0.0 {
        return Ok(f64::NAN);
    }
    Ok(sxy / den)
}

fn spearman_old(x: &[f64], y: &[f64]) -> Result<f64, Error> {
    if x.len() != y.len() {
        return Err(Error::LengthMismatch);
    }
    if x.len() < 2 {
        return Err(Error::Empty);
    }
    pearson_old(&ranks_old(x), &ranks_old(y))
}

fn spearman_ref(x: &[f64], y: &[f64]) -> Result<f64, Error> {
    if x.len() != y.len() {
        return Err(Error::LengthMismatch);
    }
    if x.len() < 2 {
        return Err(Error::Empty);
    }
    pearson_old(&ranks_ref(x), &ranks_ref(y))
}

/// 1-based average ranks recovered from d = 2·rank − (n+1).
pub(crate) fn ranks(x: &[f64]) -> Vec<f64> {
    let n = x.len();
    let mut w = RankWork::default();
    w.prepare(n);
    w.rank_devs(x);
    w.devs()
        .iter()
        .map(|&d| (f64::from(d) + n as f64 + 1.0) / 2.0)
        .collect()
}

/// Every float shape that has ever broken a radix ranking.
fn specials() -> Vec<f64> {
    vec![
        0.0,
        -0.0,
        1.0,
        -1.0,
        2.0,
        -2.0,
        0.5,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NAN,
        f64::from_bits(0xFFF8000000000000), // a NEGATIVE NaN
        f64::from_bits(0x7FF8000000000001), // a NaN with a payload
        f64::from_bits(1),
        -f64::from_bits(1),
        f64::from_bits(0x000FFFFFFFFFFFFF), // the largest denormal
        f64::MAX,
        -f64::MAX,
        1e-300,
        -1e-300,
        1e300,
        -1e300,
    ]
}

/// A generated pair of columns from a small alphabet, salted with specials.
struct Column {
    x: Vec<f64>,
    y: Vec<f64>,
}

fn column(r: &mut Rng, sp: &[f64]) -> Column {
    let n = r.intn(QUICK_SIZE + 1);
    let alpha = 1 + r.intn(6);
    let pool: Vec<f64> = (0..alpha)
        .map(|_| match r.intn(3) {
            0 => sp[r.intn(sp.len())],
            1 => (r.intn(7) as i64 - 3) as f64,
            _ => r.norm(),
        })
        .collect();
    let mut draw = || -> Vec<f64> { (0..n).map(|_| pool[r.intn(alpha)]).collect() };
    let x = draw();
    let y = draw();
    Column { x, y }
}

fn trim_pair(c: &mut Column) {
    let n = c.x.len().min(c.y.len());
    c.x.truncate(n);
    c.y.truncate(n);
}

fn constant(x: &[f64]) -> bool {
    x.iter().all(|&v| same_value(v, x[0]))
}

/// Every value finite and small enough that a squared deviation fits.
fn representable(x: &[f64]) -> bool {
    const LIMIT: f64 = 1.3e154;
    x.iter().all(|&v| v.is_finite() && v.abs() <= LIMIT)
}

// ports spearman_sprk_test.go: TestSpearmanRanksMatchComparisonSortSPRK
#[test]
fn spearman_ranks_match_comparison_sort() {
    let sp = specials();
    let mut r = Rng::new(0x5EED, 1);
    for _ in 0..QUICK_COUNT {
        let c = column(&mut r, &sp);
        let (got, want) = (ranks(&c.x), ranks_ref(&c.x));
        assert_eq!(got.len(), want.len());
        for i in 0..want.len() {
            assert!(
                got[i] == want[i],
                "x={:?}\n rank[{i}] = {}, want {}\n got  {got:?}\n want {want:?}",
                c.x,
                got[i],
                want[i]
            );
        }
    }
}

// ports spearman_sprk_test.go: TestSpearmanAgreesWithReferenceSPRK
#[test]
fn spearman_agrees_with_reference() {
    let sp = specials();
    let mut r = Rng::new(0x5EED, 2);
    for _ in 0..QUICK_COUNT {
        let mut c = column(&mut r, &sp);
        trim_pair(&mut c);
        let got = spearman(&c.x, &c.y);
        let want = spearman_ref(&c.x, &c.y);
        assert_eq!(got.is_ok(), want.is_ok(), "errors disagree");
        let (Ok(got), Ok(want)) = (got, want) else {
            continue;
        };
        assert_eq!(
            got.is_nan(),
            want.is_nan(),
            "x={:?} y={:?}: got {got}, want {want}",
            c.x,
            c.y
        );
        if got.is_nan() {
            continue;
        }
        assert!(
            (got - want).abs() <= 1e-12,
            "x={:?} y={:?}: got {got}, want {want}",
            c.x,
            c.y
        );
    }
}

// ports spearman_sprk_test.go: TestSpearmanMatchesOldImplementationSPRK
#[test]
fn spearman_matches_old_implementation() {
    let mut r = Rng::new(1234, 0);
    for _ in 0..2000 {
        let n = 2 + r.intn(300);
        let mut x = vec![0.0; n];
        let mut y = vec![0.0; n];
        for i in 0..n {
            let a = 1 + r.intn(12);
            x[i] = r.intn(a) as f64;
            let b = 1 + r.intn(12);
            y[i] = r.intn(b) as f64 + 0.5 * x[i];
        }
        let got = spearman(&x, &y);
        let want = spearman_old(&x, &y);
        assert_eq!(got.is_ok(), want.is_ok(), "n={n}: errors disagree");
        let (got, want) = (got.unwrap(), want.unwrap());
        assert_eq!(got.is_nan(), want.is_nan(), "n={n}: got {got}, old {want}");
        if !got.is_nan() {
            assert!(
                (got - want).abs() <= 1e-12,
                "n={n}: got {got}, old gave {want}"
            );
        }
    }
}

// ports spearman_sprk_test.go: TestSpearmanRankShapesSPRK
#[test]
fn spearman_rank_shapes() {
    let neg_nan = f64::from_bits(0xFFF8000000000000);
    let denorm = f64::from_bits(1);
    let asc: Vec<f64> = (0..64).map(f64::from).collect();
    let desc: Vec<f64> = (0..64).map(|i| f64::from(64 - i)).collect();
    let mut all_but_one = vec![4.0; 50];
    all_but_one[17] = -1.0;
    let cases: Vec<(&str, Vec<f64>)> = vec![
        ("empty", vec![]),
        ("single", vec![3.0]),
        ("pair", vec![2.0, 1.0]),
        ("all identical", vec![7.0; 5]),
        (
            "two values repeated",
            vec![1.0, 2.0, 1.0, 2.0, 1.0, 2.0, 2.0, 1.0, 1.0, 2.0],
        ),
        ("all tied but one", all_but_one),
        ("already sorted", asc),
        ("reverse sorted", desc),
        ("both zeroes", vec![0.0, -0.0, 0.0, -0.0, 1.0]),
        (
            "infinities",
            vec![f64::INFINITY, f64::NEG_INFINITY, 0.0, f64::INFINITY, -1.0],
        ),
        (
            "nans",
            vec![f64::NAN, neg_nan, 1.0, f64::NAN, f64::INFINITY],
        ),
        (
            "denormals",
            vec![denorm, -denorm, 0.0, denorm, 2.0 * denorm],
        ),
        (
            "huge and tiny",
            vec![f64::MAX, -f64::MAX, 1e-300, -1e-300, 0.0],
        ),
        ("everything", specials()),
    ];
    for (name, input) in cases {
        let (got, want) = (ranks(&input), ranks_ref(&input));
        assert_eq!(got, want, "{name}");
    }
}

// ports spearman_sprk_test.go: TestSpearmanZeroSignTiesSPRK
#[test]
fn spearman_zero_sign_ties() {
    let input = [0.0, -0.0];
    let got = ranks(&input);
    assert!(
        got[0] == 1.5 && got[1] == 1.5,
        "+0 and -0 got ranks {got:?}; they must share rank 1.5"
    );
    let old = ranks_old(&input);
    assert!(
        old[0] != old[1],
        "the old ranking is expected to split +0 from -0; this test has lost its point"
    );
    let zeroes = [0.0, -0.0, 0.0, -0.0];
    let s = spearman(&zeroes, &[1.0, 2.0, 3.0, 4.0]).unwrap();
    assert!(
        s.is_nan(),
        "Spearman against a column of signed zeroes = {s}; want NaN"
    );
    let old = spearman_old(&zeroes, &[1.0, 2.0, 3.0, 4.0]).unwrap();
    assert!(
        !old.is_nan(),
        "the old Spearman is expected to report a number here"
    );
}

// ports spearman_sprk_test.go: TestSpearmanNaNTiesAndRanksHighSPRK
#[test]
fn spearman_nan_ties_and_ranks_high() {
    let neg_nan = f64::from_bits(0xFFF8000000000000);
    let payload = f64::from_bits(0x7FF8000000000001);
    let input = [f64::NEG_INFINITY, f64::NAN, neg_nan, payload, f64::INFINITY];
    assert_eq!(ranks(&input), vec![1.0, 4.0, 4.0, 4.0, 2.0]);
    let old = ranks_old(&input);
    assert_eq!(
        old[2], 1.0,
        "the old ranking is expected to put a negative NaN at the bottom: {old:?}"
    );
}

// ports spearman_sprk_test.go: TestSpearmanDeviationsSumToZeroSPRK
#[test]
fn spearman_deviations_sum_to_zero() {
    let sp = specials();
    let mut r = Rng::new(99, 0);
    for _ in 0..500 {
        let n = r.intn(400);
        let x: Vec<f64> = (0..n).map(|_| sp[r.intn(sp.len())]).collect();
        let mut w = RankWork::default();
        w.prepare(n);
        let sxx = w.rank_devs(&x);
        let sum: i64 = w.devs().iter().map(|&d| i64::from(d)).sum();
        assert_eq!(sum, 0, "n={n}: deviations do not sum to 0");
        assert!(sxx >= 0.0, "n={n}: sum of squares is {sxx}");
    }
}

// ports spearman_sprk_test.go: TestSpearmanScratchPoolReuseSPRK
#[test]
fn spearman_scratch_pool_reuse() {
    for n in [1000usize, 10, 5000, 3, 2] {
        let x: Vec<f64> = (0..n).map(|i| ((i * 7919) % 101) as f64).collect();
        let y: Vec<f64> = (0..n).map(|i| i as f64).collect();
        let got = spearman(&x, &y).unwrap();
        let want = spearman_ref(&x, &y).unwrap();
        assert!((got - want).abs() <= 1e-12, "n={n}: got {got}, want {want}");
    }
}

// ports spearman_sprk_test.go: TestPearsonOnePassMatchesThreePassSPRK
#[test]
fn pearson_one_pass_matches_three_pass() {
    let sp = specials();
    let mut r = Rng::new(0x5EED, 3);
    for _ in 0..QUICK_COUNT {
        let mut c = column(&mut r, &sp);
        trim_pair(&mut c);
        let got = pearson(&c.x, &c.y);
        let want = pearson_old(&c.x, &c.y);
        assert_eq!(got.is_ok(), want.is_ok(), "errors disagree");
        let (Ok(got), Ok(want)) = (got, want) else {
            continue;
        };
        if constant(&c.x) || constant(&c.y) {
            assert!(
                got.is_nan(),
                "x={:?} y={:?}: constant column gave {got}, want NaN",
                c.x,
                c.y
            );
            continue;
        }
        if got.is_nan() || want.is_nan() {
            assert!(
                got.is_nan() == want.is_nan() || !representable(&c.x) || !representable(&c.y),
                "x={:?} y={:?}: got {got}, old gave {want}",
                c.x,
                c.y
            );
            continue;
        }
        assert!(
            (got - want).abs() <= 1e-12,
            "x={:?} y={:?}: got {got}, old gave {want}",
            c.x,
            c.y
        );
    }
}

// ports spearman_sprk_test.go: TestPearsonLargeMeanTinyVarianceSPRK
#[test]
fn pearson_large_mean_tiny_variance() {
    const N: usize = 2000;
    let x: Vec<f64> = (0..N).map(|i| 1e9 + i as f64 / 1024.0).collect();
    let y: Vec<f64> = (0..N).map(|i| 2e9 + i as f64 / 512.0).collect();
    let got = pearson(&x, &y).unwrap();
    assert!(
        (got - 1.0).abs() <= 1e-12,
        "Pearson of an exactly affine pair at 1e9 = {got}; want 1"
    );
    pearson_old(&x, &y).unwrap();
    let (mut sxy, mut sxx, mut syy, mut sx, mut sy) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for i in 0..N {
        sx += x[i];
        sy += y[i];
        sxy += x[i] * y[i];
        sxx += x[i] * x[i];
        syy += y[i] * y[i];
    }
    let n = N as f64;
    let naive = (sxy - sx * sy / n) / ((sxx - sx * sx / n) * (syy - sy * sy / n)).sqrt();
    assert!(
        naive.is_nan() || (naive - 1.0).abs() > 1e-12,
        "the naive form gave {naive}, within tolerance -- this test no longer demonstrates anything"
    );
}

// ports spearman_sprk_test.go: TestPearsonConstantColumnIsUndefinedSPRK
#[test]
fn pearson_constant_column_is_undefined() {
    for v in [-1.5169628122204337, 0.1, 1.0 / 3.0, 7.0, 1e-300, 1e300] {
        let col = vec![v; 13];
        let got = pearson(&col, &col).unwrap();
        assert!(got.is_nan(), "Pearson of a constant column of {v} = {got}");
        let other: Vec<f64> = (0..13).map(f64::from).collect();
        let got = pearson(&col, &other).unwrap();
        assert!(
            got.is_nan(),
            "Pearson of a constant column of {v} against a ramp = {got}"
        );
    }
    let col = vec![-1.5169628122204337; 13];
    let old = pearson_old(&col, &col).unwrap();
    assert!(
        !old.is_nan(),
        "the three-pass form is expected to report a number for this constant column"
    );
}

// ports spearman_sprk_test.go: TestPearsonExtremeMagnitudesSPRK
#[test]
fn pearson_extreme_magnitudes() {
    const N: usize = 1000;
    let x: Vec<f64> = (0..N).map(|i| i as f64 * 1e149).collect();
    let y: Vec<f64> = (0..N).map(|i| i as f64 * 2e149).collect();
    let got = pearson(&x, &y).unwrap();
    assert!((got - 1.0).abs() <= 1e-9, "around 1e152 = {got}; want 1");
    let x: Vec<f64> = (0..N).map(|i| i as f64 * 1e-160).collect();
    let y: Vec<f64> = (0..N).map(|i| i as f64 * 2e-160).collect();
    let got = pearson(&x, &y).unwrap();
    assert!((got - 1.0).abs() <= 1e-9, "around 1e-157 = {got}; want 1");
}

// ports spearman_sprk_test.go: TestPearsonEdgeCasesSPRK
#[test]
fn pearson_edge_cases() {
    assert_eq!(
        pearson(&[1.0, 2.0, 3.0], &[1.0, 2.0]),
        Err(Error::LengthMismatch)
    );
    assert_eq!(pearson(&[1.0], &[1.0]), Err(Error::Empty));
    assert_eq!(pearson(&[], &[]), Err(Error::Empty));
    let up = pearson(&[1.0, 2.0], &[5.0, 9.0]).unwrap();
    assert!((up - 1.0).abs() <= 1e-15, "n=2 rising: {up}");
    let down = pearson(&[1.0, 2.0], &[9.0, 5.0]).unwrap();
    assert!((down + 1.0).abs() <= 1e-15, "n=2 falling: {down}");
    for (a, b) in [
        (vec![1.0, 1.0, 1.0], vec![1.0, 2.0, 3.0]),
        (vec![1.0, 2.0, 3.0], vec![4.0, 4.0, 4.0]),
        (vec![2.0, 2.0], vec![2.0, 2.0]),
    ] {
        let got = pearson(&a, &b).unwrap();
        assert!(got.is_nan(), "Pearson({a:?}, {b:?}) = {got}; want NaN");
    }
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let got = pearson(&[1.0, 2.0, bad], &[1.0, 2.0, 3.0]).unwrap();
        assert!(got.is_nan(), "Pearson with {bad} in the data = {got}");
        let got = pearson(&[1.0, 2.0, 3.0], &[1.0, 2.0, bad]).unwrap();
        assert!(
            got.is_nan(),
            "Pearson with {bad} in the second column = {got}"
        );
    }
    let n = 10000;
    let a: Vec<f64> = (0..n).map(f64::from).collect();
    let b: Vec<f64> = (0..n).map(|i| 3.0 * f64::from(i) + 11.0).collect();
    let c: Vec<f64> = (0..n).map(|i| -2.0 * f64::from(i) + 7.0).collect();
    let got = pearson(&a, &b).unwrap();
    assert!((got - 1.0).abs() <= 1e-12, "perfect positive = {got}");
    let got = pearson(&a, &c).unwrap();
    assert!((got + 1.0).abs() <= 1e-12, "perfect negative = {got}");
}

// ports spearman_sprk_test.go: TestSpearmanEdgeCasesSPRK
#[test]
fn spearman_edge_cases() {
    assert_eq!(
        spearman(&[1.0, 2.0, 3.0], &[1.0, 2.0]),
        Err(Error::LengthMismatch)
    );
    assert_eq!(spearman(&[1.0], &[1.0]), Err(Error::Empty));
    assert_eq!(spearman(&[], &[]), Err(Error::Empty));
    let got = spearman(&[5.0; 4], &[1.0, 2.0, 3.0, 4.0]).unwrap();
    assert!(got.is_nan(), "Spearman against a constant column = {got}");
    let x = [
        -f64::MAX,
        -1e300,
        -1.0,
        -f64::from_bits(1),
        0.0,
        f64::from_bits(1),
        1.0,
        1e300,
        f64::MAX,
        f64::INFINITY,
    ];
    let mut y: Vec<f64> = (0..x.len()).map(|i| i as f64 * 3.0).collect();
    assert_eq!(spearman(&x, &y), Ok(1.0), "order-identical pair");
    for v in y.iter_mut() {
        *v = -*v;
    }
    assert_eq!(spearman(&x, &y), Ok(-1.0), "order-reversed pair");
}

// ports spearman_sprk_test.go: TestRankKeyOrdersValuesSPRK
#[test]
fn rank_key_orders_values() {
    let ordered = [
        f64::NEG_INFINITY,
        -f64::MAX,
        -1e300,
        -1.0,
        -0.5,
        -f64::from_bits(1),
        0.0,
        f64::from_bits(1),
        0.5,
        1.0,
        1e300,
        f64::MAX,
        f64::INFINITY,
    ];
    for w in ordered.windows(2) {
        let (a, b) = (rank_key(w[0]), rank_key(w[1]));
        assert!(
            a < b,
            "{} ({a:#x}) should key below {} ({b:#x})",
            w[0],
            w[1]
        );
    }
    assert_eq!(rank_key(0.0), rank_key(-0.0), "-0 and +0 must share a key");
    let top = rank_key(f64::INFINITY);
    for nan in [
        f64::NAN,
        f64::from_bits(0xFFF8000000000000),
        f64::from_bits(0x7FF8000000000001),
        f64::from_bits(0xFFFFFFFFFFFFFFFF),
    ] {
        let k = rank_key(nan);
        assert!(
            k > top,
            "NaN {:#x} keyed to {k:#x}, not above +Inf",
            nan.to_bits()
        );
        assert_eq!(k, rank_key(f64::NAN), "every NaN must share one key");
    }
}

// ports spearman_sprk_test.go: TestSpearmanClusteredKeyPrefixSPRK
#[test]
fn spearman_clustered_key_prefix() {
    let base = 1.0f64.to_bits(); // low 32 bits all zero, so +k stays in prefix
    for m in [2usize, 3, 24, 25, 100, 5000] {
        for name in ["descending", "with ties", "shuffled"] {
            let mut r = Rng::new(m as u64, 0);
            let x: Vec<f64> = (0..m)
                .map(|i| match name {
                    "descending" => f64::from_bits(base + (m - i) as u64),
                    "with ties" => f64::from_bits(base + ((m - i) / 3) as u64),
                    _ => f64::from_bits(base + r.intn(m) as u64),
                })
                .collect();
            assert_eq!(ranks(&x), ranks_ref(&x), "m={m} {name}");
            if name == "descending" {
                let k0 = rank_key(x[0]) >> 32;
                assert!(
                    x.iter().all(|&v| rank_key(v) >> 32 == k0),
                    "m={m}: the column is not inside one key prefix"
                );
            }
            if m < 3 {
                continue;
            }
            let y: Vec<f64> = (0..m).map(|i| i as f64).collect();
            let s = spearman(&x, &y).unwrap();
            let rf = spearman_ref(&x, &y).unwrap();
            assert!((s - rf).abs() <= 1e-12, "m={m} {name}: {s} vs {rf}");
        }
    }
}
