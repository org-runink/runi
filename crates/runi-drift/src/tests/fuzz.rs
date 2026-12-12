// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! ports fuzz_test.go. Go's fuzz targets become bounded deterministic
//! property tests: each oracle runs on the Go seed corpus, then on a fixed
//! number of random inputs from the local generator.

use std::time::Duration;

use super::{Rng, T0};
use crate::{Cusum, Decayed, Signal, Welford};

const CASES: usize = 3000;

fn floats(b: &[u8]) -> Vec<f64> {
    b.as_chunks::<8>()
        .0
        .iter()
        .map(|c| f64::from_bits(u64::from_le_bytes(*c)))
        .collect()
}

fn bytes_of(xs: &[f64]) -> Vec<u8> {
    xs.iter().flat_map(|x| x.to_bits().to_le_bytes()).collect()
}

fn special(r: &mut Rng) -> f64 {
    [
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        0.0,
        -0.0,
        5e-324,
        f64::MIN_POSITIVE,
        f64::MAX,
        f64::MIN,
        1e150,
        -1e150,
        1e9,
    ][r.intn(12)]
}

fn random_float(r: &mut Rng) -> f64 {
    match r.intn(8) {
        0 => f64::from_bits(r.u64()),
        1 => special(r),
        2 => r.norm() * 10f64.powi(r.intn(40) as i32 - 20),
        _ => r.intn(21) as f64 - 10.0,
    }
}

fn random_floats(r: &mut Rng, max_n: usize) -> Vec<u8> {
    let n = r.intn(max_n + 1);
    bytes_of(&(0..n).map(|_| random_float(r)).collect::<Vec<_>>())
}

// The oracle of FuzzWelford.
fn welford_oracle(b: &[u8], cut: u8) {
    let xs = floats(b);
    let k = cut as usize % (xs.len() + 1);
    let (mut whole, mut a, mut c) = (Welford::default(), Welford::default(), Welford::default());
    let (mut bounded, mut scale) = (true, 0.0f64);
    for (i, &x) in xs.iter().enumerate() {
        whole.add(x);
        if i < k {
            a.add(x)
        } else {
            c.add(x)
        }
        if x.is_finite() {
            bounded = bounded && x.abs() <= 1e150;
            scale = scale.max(x.abs());
        }
    }
    a.merge(&c);
    for w in [whole, a] {
        assert!(
            !(w.variance() < 0.0 || w.pop_variance() < 0.0),
            "negative variance from {xs:?}"
        );
        assert!(
            !(w.n() >= 1 && !w.mean().is_finite() || w.n() >= 2 && w.variance().is_nan()),
            "{w:?} from {xs:?}"
        );
        if bounded && w.n() >= 2 {
            assert!(
                w.variance().is_finite() && w.mean().is_finite(),
                "non-finite from bounded {xs:?}"
            );
        }
    }
    assert!(a.n() == whole.n() && a.skipped() == whole.skipped());
    if bounded && whole.n() > 0 {
        assert!(
            (a.mean() - whole.mean()).abs() <= 1e-9 * scale + 1e-300,
            "merged mean {} one pass {} ({xs:?})",
            a.mean(),
            whole.mean()
        );
        if whole.n() >= 2 {
            assert!(
                (a.variance() - whole.variance()).abs() <= 1e-9 * scale * scale + 1e-300,
                "merged variance {} one pass {} ({xs:?})",
                a.variance(),
                whole.variance()
            );
        }
    }
}

// ports fuzz_test.go: FuzzWelford
#[test]
fn fuzz_welford() {
    welford_oracle(&bytes_of(&[2.0, 4.0, 4.0, 4.0, 5.0, 5.0, 7.0, 9.0]), 3);
    welford_oracle(&bytes_of(&[1e9 + 1.0, 1e9 + 2.0, 1e9 + 3.0]), 1);
    welford_oracle(&bytes_of(&[f64::NAN, 1.0, f64::INFINITY, -1.0]), 2);
    welford_oracle(&bytes_of(&[1e150, -1e150, 3.0]), 0);
    welford_oracle(&bytes_of(&[f64::MAX, -f64::MAX]), 1);
    let mut r = Rng::new(201, 1);
    for _ in 0..CASES {
        let b = random_floats(&mut r, 40);
        welford_oracle(&b, r.u64() as u8);
    }
}

// The oracle of FuzzCUSUM.
fn cusum_oracle(b: &[u8], target: f64, k: f64, h: f64) {
    let Ok(mut c) = Cusum::new(target, k, h) else {
        return;
    };
    for x in floats(b) {
        let s = c.add(x);
        let (up, lo) = (c.upper(), c.lower());
        assert!(
            up >= 0.0 && lo >= 0.0 && !up.is_infinite() && !lo.is_infinite(),
            "after {x}: {up} {lo}"
        );
        let bad = x.is_finite() && (s == Signal::Up) != (up > h && up >= lo)
            || s != Signal::None && !x.is_finite()
            || c.since() < 0
            || c.since() > c.n();
        assert!(
            !bad,
            "after {x}: signal {s} with upper {up} lower {lo} h {h} since {}",
            c.since()
        );
    }
}

// ports fuzz_test.go: FuzzCUSUM
#[test]
fn fuzz_cusum() {
    cusum_oracle(
        &bytes_of(&[12.0, 13.0, 11.0, 12.0, 4.0, 9.0]),
        10.0,
        1.0,
        3.0,
    );
    cusum_oracle(&bytes_of(&[f64::MAX, f64::MAX, -f64::MAX]), 0.0, 0.0, 1.0);
    cusum_oracle(
        &bytes_of(&[-f64::MAX, f64::NAN, f64::NEG_INFINITY]),
        f64::MAX,
        0.0,
        1.0,
    );
    cusum_oracle(&bytes_of(&[1.0, 2.0, 3.0]), -f64::MAX, f64::MAX, 5e-324);
    let mut r = Rng::new(201, 2);
    for _ in 0..CASES {
        let b = random_floats(&mut r, 40);
        let (t, k, h) = (
            random_float(&mut r),
            random_float(&mut r).abs(),
            random_float(&mut r).abs(),
        );
        cusum_oracle(&b, t, k, h);
    }
}

// The oracle of FuzzDecayed.
fn decayed_oracle(b: &[u8], window: i64) {
    if window <= 0 {
        return; // Go: NewDecayed refuses; a negative Duration does not exist here
    }
    let mut d = Decayed::new(Duration::from_nanos(window as u64)).unwrap();
    let mut at = T0;
    for c in b.as_chunks::<16>().0 {
        let total = u64::from_le_bytes(c[..8].try_into().unwrap());
        at = at.add_nanos(i64::from_le_bytes(c[8..].try_into().unwrap()) >> 2);
        if let Some(v) = d.update(total, at) {
            assert!(v.is_finite(), "rate {v} with ok at total {total}");
            assert!(v >= 0.0, "negative rate {v}");
        }
    }
}

// ports fuzz_test.go: FuzzDecayed
#[test]
fn fuzz_decayed() {
    let mut seed = vec![0u8; 16];
    seed[8] = 1;
    decayed_oracle(&seed, 1_000_000_000);
    decayed_oracle(&bytes_of(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]), 1);
    decayed_oracle(&bytes_of(&[f64::MAX, 0.0, f64::MAX, 1.0]), i64::MAX);
    let mut r = Rng::new(201, 3);
    for _ in 0..CASES {
        let n = r.intn(400);
        let b: Vec<u8> = (0..n).map(|_| r.u64() as u8).collect();
        let window = match r.intn(3) {
            0 => r.u64() as i64,
            1 => 1 + r.i64n(1_000_000),
            _ => 1 + r.i64n(i64::MAX),
        };
        decayed_oracle(&b, window);
    }
}
