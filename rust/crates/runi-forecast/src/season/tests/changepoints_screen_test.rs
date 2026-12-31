// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The closed-form screen in `changepoints` must never change the answer:
//! compare it with the plain exact scan on many series (steps, ramps, offsets,
//! constant runs, ties, tiny and huge scales).

use super::super::{changepoints, changepoints_with};
use super::GoRand;

fn assert_same(x: &[f64], k: usize, what: &str) {
    assert_eq!(
        changepoints_with(x, k, true),
        changepoints_with(x, k, false),
        "{what} n={} k={k}",
        x.len()
    );
    assert_eq!(changepoints(x, k), changepoints_with(x, k, false), "{what}");
}

#[test]
fn screen_matches_exact_scan_on_random_series() {
    let mut r = GoRand::new(401, 402);
    let mut hits = 0;
    for case in 0..1500 {
        let n = 8 + r.int_n(600);
        let scale: f64 = [1e-6, 1.0, 50.0, 1e6][case % 4];
        let offset = [0.0, 1e3, -5e4, 1e9][(case / 4) % 4] * scale.min(1.0);
        let mut x = Vec::with_capacity(n);
        let mut level = 0.0;
        let mut slope = r.norm_float64() * 0.3;
        let noise = r.float64() * 2.0;
        for _ in 0..n {
            if r.int_n(60) == 0 {
                level += r.norm_float64() * 20.0;
                slope = r.norm_float64() * 0.3;
            }
            level += slope;
            x.push(offset + scale * (level + noise * r.norm_float64()));
        }
        let k = 1 + r.int_n(6);
        assert_same(&x, k, &format!("random case {case}"));
        if !changepoints_with(&x, k, false).is_empty() {
            hits += 1;
        }
    }
    assert!(
        hits > 100,
        "the series must actually contain breaks: {hits}"
    );
}

#[test]
fn screen_matches_exact_scan_on_degenerate_series() {
    let constant = vec![3.5; 200];
    assert_same(&constant, 4, "constant");
    let ramp: Vec<f64> = (0..300).map(|i| i as f64 * 0.25).collect();
    assert_same(&ramp, 4, "ramp");
    let step: Vec<f64> = (0..300).map(|i| if i < 150 { 0.0 } else { 10.0 }).collect();
    assert_same(&step, 4, "step");
    let tied: Vec<f64> = (0..300)
        .map(|i| match (i / 50) % 3 {
            0 => 1.0,
            1 => 5.0,
            _ => 1.0,
        })
        .collect();
    assert_same(&tied, 5, "plateaus");
    let steps: Vec<f64> = (0..400).map(|i| (i / 40) as f64 * 7.0).collect();
    assert_same(&steps, 8, "staircase");
    let huge: Vec<f64> = (0..200)
        .map(|i| if i < 100 { 1e300 } else { -1e300 })
        .collect();
    assert_same(&huge, 3, "huge");
    let mut with_inf = vec![1.0; 100];
    with_inf[40] = f64::INFINITY;
    assert_same(&with_inf, 3, "infinite");
}
