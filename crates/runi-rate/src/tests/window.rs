// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! ports window_test.go

use super::Rng;
use crate::{Error, MAX_WINDOW, Window};

/// The definition: min and max of the last `size` finite values.
pub(crate) fn brute(xs: &[f64], size: usize) -> (f64, f64, usize) {
    let kept: Vec<f64> = xs.iter().copied().filter(|x| x.is_finite()).collect();
    let kept = &kept[kept.len().saturating_sub(size)..];
    if kept.is_empty() {
        return (f64::NAN, f64::NAN, 0);
    }
    let (mut lo, mut hi) = (kept[0], kept[0]);
    for &x in &kept[1..] {
        lo = if x < lo { x } else { lo };
        hi = if x > hi { x } else { hi };
    }
    (lo, hi, kept.len())
}

pub(crate) fn same(a: f64, b: f64) -> bool {
    a == b || a.is_nan() && b.is_nan()
}

fn must(size: usize) -> Window {
    Window::new(size).unwrap()
}

// ports window_test.go: TestWindowKnownAnswer
#[test]
fn window_known_answer() {
    let mut w = must(3);
    assert!(w.min().is_nan() && w.max().is_nan() && w.is_empty() && w.size() == 3);
    let steps = [
        (5.0, 5.0, 5.0),
        (1.0, 1.0, 5.0),
        (3.0, 1.0, 5.0),
        (4.0, 1.0, 4.0), // 5 leaves
        (2.0, 2.0, 4.0), // 1 leaves
        (9.0, 2.0, 9.0),
        (9.0, 2.0, 9.0), // a tie with the maximum
        (9.0, 9.0, 9.0), // a constant run
        (0.0, 0.0, 9.0),
    ];
    for (i, (x, lo, hi)) in steps.into_iter().enumerate() {
        w.add(x);
        assert!(
            w.min() == lo && w.max() == hi,
            "step {i} (+{x}): [{}, {}], want [{lo}, {hi}]",
            w.min(),
            w.max()
        );
    }
    assert_eq!(w.len(), 3);
}

// ports window_test.go: TestWindowTies
#[test]
fn window_ties() {
    let mut w = must(2);
    w.add(7.0);
    w.add(7.0);
    let (maxq, _) = w.queues();
    assert!(
        maxq.count == 1 && w.front_index(true) == 1 && w.front_index(false) == 1,
        "tie kept the older candidate"
    );
    w.add(3.0); // the first 7 leaves
    assert!(w.max() == 7.0 && w.min() == 3.0);
    // +0 and −0 are equal: either may be the answer, and it compares equal.
    let mut z = must(4);
    z.add(-0.0);
    z.add(0.0);
    assert!(z.min() == 0.0 && z.max() == 0.0);
}

// ports window_test.go: TestWindowSkipsNonFinite
#[test]
fn window_skips_non_finite() {
    let mut w = must(2);
    w.add(1.0);
    w.add(f64::NAN);
    w.add(f64::INFINITY);
    w.add(f64::NEG_INFINITY);
    assert!(w.len() == 1 && w.skipped() == 3 && w.min() == 1.0 && w.max() == 1.0);
    w.add(2.0); // skipped values took no slot: 1 is still in the window
    assert!(w.min() == 1.0 && w.max() == 2.0);
}

// ports window_test.go: TestWindowReset
// The AllocsPerRun check on reset lives in tests/alloc.rs.
#[test]
fn window_reset() {
    let mut w = must(4);
    let buf = w.buf_ptr();
    for x in [3.0, 1.0, 4.0, 1.0, 5.0, 9.0, 2.0, 6.0, f64::NAN] {
        w.add(x);
    }
    w.reset();
    assert!(
        w.is_empty() && w.skipped() == 0 && w.max().is_nan() && w.min().is_nan() && w.size() == 4
    );
    assert_eq!(w.buf_ptr(), buf, "reset replaced the buffer");
    // Reused, it agrees with brute force from scratch.
    let xs = [-1.0, -5.0, 2.0, 2.0, 0.0, 8.0];
    for (i, &x) in xs.iter().enumerate() {
        w.add(x);
        let (lo, hi, n) = brute(&xs[..=i], 4);
        assert!(
            w.min() == lo && w.max() == hi && w.len() == n,
            "after reuse step {i}"
        );
    }
}

// ports window_test.go: TestWindowMatchesBruteForce
#[test]
fn window_matches_brute_force() {
    let mut r = Rng::new(5, 6);
    for size in [1usize, 2, 3, 4, 5, 7, 8, 16, 31, 64, 100, 1000] {
        for trial in 0..10 {
            let mut w = must(size);
            let mut xs: Vec<f64> = Vec::with_capacity(600);
            while xs.len() < 600 {
                match r.intn(10) {
                    k if k < 5 => xs.push(r.intn(5) as f64),
                    5 => {
                        let v = r.intn(5) as f64;
                        for _ in 0..r.intn(3 * size) {
                            xs.push(v);
                        }
                    }
                    6 => {
                        let v = r.norm();
                        for j in 0..r.intn(2 * size + 1) {
                            xs.push(v + j as f64);
                        }
                    }
                    7 => {
                        let v = r.norm();
                        for j in 0..r.intn(2 * size + 1) {
                            xs.push(v - j as f64);
                        }
                    }
                    8 => xs.push(r.norm() * 1e6),
                    _ => xs.push([f64::NAN, f64::INFINITY, f64::NEG_INFINITY][r.intn(3)]),
                }
            }
            for i in 0..xs.len() {
                w.add(xs[i]);
                let (lo, hi, n) = brute(&xs[..=i], size);
                assert!(
                    same(w.min(), lo) && same(w.max(), hi) && w.len() == n,
                    "size {size} trial {trial} step {i}: [{}, {}] len {}, want [{lo}, {hi}] {n}",
                    w.min(),
                    w.max(),
                    w.len()
                );
                let (maxq, minq) = w.queues();
                assert!(maxq.count <= size && minq.count <= size, "size {size}");
            }
        }
    }
}

// ports window_test.go: TestWindowRejects
#[test]
fn window_rejects() {
    for s in [0usize, MAX_WINDOW + 1, usize::MAX] {
        assert!(
            matches!(Window::new(s), Err(Error::Invalid { .. })),
            "size {s}"
        );
    }
}

// ports window_test.go: TestWindowZeroValuePanics
// Deviation: Go's zero Window exists and panics on Add. In Rust a Window can
// only come from Window::new (private fields, no Default), so the unusable
// state cannot be built. What remains testable is that every Window that
// exists is usable: the smallest one works.
#[test]
fn window_has_no_unusable_value() {
    let mut w = must(1);
    w.add(1.0);
    assert_eq!(w.max(), 1.0);
}
