// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! ports fuzz_test.go. Go's fuzz targets become bounded deterministic
//! property tests: each oracle runs on the Go seed corpus, then on random
//! byte strings from the local generator (a fixed number, so the tests take
//! well under a second).

use super::window::{brute, same};
use super::{Rng, T0};
use crate::{Counter, Intervals, Window};

const CASES: usize = 3000;

fn bytes_of(xs: &[f64]) -> Vec<u8> {
    xs.iter().flat_map(|x| x.to_bits().to_le_bytes()).collect()
}

fn pairs(ps: &[i64]) -> Vec<u8> {
    ps.iter().flat_map(|p| p.to_le_bytes()).collect()
}

fn u64_at(b: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(b[i..i + 8].try_into().unwrap())
}

fn random_bytes(r: &mut Rng, max_len: usize) -> Vec<u8> {
    let n = r.intn(max_len + 1);
    (0..n).map(|_| r.u64() as u8).collect()
}

/// Random float64 bit patterns biased toward interesting values.
fn random_floats(r: &mut Rng, max_n: usize) -> Vec<u8> {
    let n = r.intn(max_n + 1);
    let xs: Vec<f64> = (0..n)
        .map(|_| match r.intn(8) {
            0 => f64::from_bits(r.u64()),
            1 => [
                f64::NAN,
                f64::INFINITY,
                f64::NEG_INFINITY,
                0.0,
                -0.0,
                f64::MIN_POSITIVE,
                5e-324,
                f64::MAX,
                f64::MIN,
            ][r.intn(9)],
            _ => r.intn(9) as f64 - 4.0,
        })
        .collect();
    bytes_of(&xs)
}

// The oracle of FuzzCounter.
fn counter_oracle(b: &[u8], width: u8) {
    let Ok(mut c) = Counter::new(width as u32) else {
        assert!(!(1..=64).contains(&width), "width {width} rejected");
        return;
    };
    let mask = u64::MAX >> (64 - width as u32);
    let half = 1u64 << (width - 1);
    let (mut prev, mut prev_at, mut have) = (0u64, T0, false);
    let mut at = T0;
    let mut i = 0;
    while i + 16 <= b.len() {
        let mut total = u64_at(b, i);
        if i % 32 == 16 {
            total &= mask; // keep most totals valid so the interesting paths run
        }
        // Steps of any sign and size, up to about ±146 years.
        at = at.add_nanos((u64_at(b, i + 8) as i64) >> 2);
        let resets = c.resets();
        let r = c.update(total, at);
        if let Some(r) = r {
            assert!(
                have && total <= mask && at.after(prev_at),
                "ok without a valid baseline"
            );
            let want_delta = total.wrapping_sub(prev) & mask;
            assert!(
                r.delta == want_delta && r.interval.as_nanos() as i128 == at.since(prev_at) as i128,
                "w={width} {prev}→{total}: {r:?}, want delta {want_delta}"
            );
            assert!(
                !(total < prev && (width == 64 || r.delta > half)),
                "w={width} {prev}→{total} taken as a wrap of {}",
                r.delta
            );
            assert!(
                r.per_second.is_finite()
                    && r.per_second >= 0.0
                    && r.per_second == r.delta as f64 / r.interval.as_secs_f64(),
                "per_second {} for {r:?}",
                r.per_second
            );
        }
        if r.is_some() || c.resets() > resets || !have && total <= mask {
            (prev, prev_at, have) = (total, at, true);
        }
        i += 16;
    }
}

// ports fuzz_test.go: FuzzCounter
#[test]
fn fuzz_counter() {
    let s = 1_000_000_000i64;
    counter_oracle(&pairs(&[250, 0, 4, s, 300, 1]), 8);
    counter_oracle(&pairs(&[-1, 0, 0, 1, 5, -1, 6, 0]), 64);
    counter_oracle(&pairs(&[1, 0, 0, 1, 1, 1, 0, 1]), 1);
    counter_oracle(
        &pairs(&[1 << 31, 0, 0, 1, (1 << 31) + 1, i64::MAX, 0, i64::MAX]),
        32,
    );
    counter_oracle(&pairs(&[0, 0, 0, 0]), 0);
    let mut r = Rng::new(101, 1);
    for _ in 0..CASES {
        let b = random_bytes(&mut r, 512);
        let width = match r.intn(4) {
            0 => r.u64() as u8,
            _ => [1u8, 2, 8, 16, 32, 63, 64][r.intn(7)],
        };
        counter_oracle(&b, width);
    }
}

// The oracle of FuzzWindow.
fn window_oracle(b: &[u8], size: u8) {
    let Ok(mut w) = Window::new(size as usize) else {
        assert_eq!(size, 0, "size {size} rejected");
        return;
    };
    let xs: Vec<f64> = (0..b.len() / 8)
        .map(|i| f64::from_bits(u64_at(b, 8 * i)))
        .collect();
    for i in 0..xs.len() {
        w.add(xs[i]);
        let (lo, hi, n) = brute(&xs[..=i], size as usize);
        assert!(
            same(w.min(), lo) && same(w.max(), hi) && w.len() == n,
            "size {size} after {:?}: [{}, {}] len {}, want [{lo}, {hi}] {n}",
            &xs[..=i],
            w.min(),
            w.max(),
            w.len()
        );
    }
}

// ports fuzz_test.go: FuzzWindow
#[test]
fn fuzz_window() {
    window_oracle(&bytes_of(&[3.0, 1.0, 4.0, 1.0, 5.0, 9.0, 2.0, 6.0]), 3);
    window_oracle(&bytes_of(&[1.0, 1.0, 1.0, 1.0]), 1);
    window_oracle(&bytes_of(&[f64::NAN, 0.0, -0.0, f64::INFINITY, 5e-324]), 2);
    window_oracle(&bytes_of(&[f64::MIN, f64::MAX]), 0);
    let mut r = Rng::new(101, 2);
    for _ in 0..CASES {
        let b = random_floats(&mut r, 80);
        let size = if r.intn(4) == 0 {
            r.u64() as u8
        } else {
            r.intn(9) as u8
        };
        window_oracle(&b, size);
    }
}

// The oracle of FuzzIntervals.
fn intervals_oracle(b: &[u8]) {
    let mut iv = Intervals::default();
    let mut at = T0;
    let mut k = 0i64;
    let mut i = 0;
    while i + 8 <= b.len() {
        at = at.add_nanos((u64_at(b, i) as i64) >> 2);
        iv.add(at);
        k += 1;
        assert_eq!(iv.n() + iv.skipped() + 1, k, "after {k} times");
        if iv.n() > 0 {
            assert!(
                !iv.min().is_zero()
                    && iv.min() <= iv.mean()
                    && iv.mean() <= iv.max()
                    && iv.min() <= iv.last()
                    && iv.last() <= iv.max(),
                "{iv:?}"
            );
        }
        i += 8;
    }
}

// ports fuzz_test.go: FuzzIntervals
#[test]
fn fuzz_intervals() {
    let s = 1_000_000_000i64;
    intervals_oracle(&pairs(&[s, 0, -1, 3600 * s]));
    intervals_oracle(&pairs(&[i64::MAX, i64::MAX, i64::MIN, 1]));
    let mut r = Rng::new(101, 3);
    for _ in 0..CASES {
        intervals_oracle(&random_bytes(&mut r, 512));
    }
}
