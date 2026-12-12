// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! ports band_test.go

use std::time::Duration;

use super::{Rng, SEC, T0, b2i, ts};
use crate::{Band, Edge, Error};

/// normal / warn / critical: warn at ≥ 70 until ≤ 65, critical at ≥ 90 until ≤ 85.
pub(crate) const SEVERITIES: [Edge; 2] = [
    Edge {
        up: 70.0,
        down: 65.0,
    },
    Edge {
        up: 90.0,
        down: 85.0,
    },
];

pub(crate) fn must(dwell: Duration, edges: &[Edge]) -> Band {
    Band::new(dwell, edges).unwrap()
}

// ports band_test.go: TestBandKnownAnswer
#[test]
fn band_known_answer() {
    let mut b = must(Duration::ZERO, &SEVERITIES);
    let got: Vec<usize> = [
        50.0, 69.0, 70.0, 66.0, 65.0, 95.0, 86.0, 85.0, 64.0, 100.0, 20.0,
    ]
    .into_iter()
    .enumerate()
    .map(|(i, x)| b.update(x, ts(i as f64)))
    .collect();
    assert_eq!(got, [0, 0, 1, 1, 0, 2, 2, 1, 0, 2, 0]);
    assert!(
        b.levels() == 3
            && b.level() == 0
            && b.transitions() == 7
            && b.since() == ts(10.0)
            && b.in_state(ts(12.0)) == 2 * SEC
    );
}

// ports band_test.go: TestBandInside
#[test]
fn band_inside() {
    let mut b = must(
        Duration::ZERO,
        &[
            Edge {
                up: 10.0,
                down: 9.0,
            },
            Edge {
                up: 21.0,
                down: 20.0,
            },
        ],
    );
    for (i, (x, want)) in [
        (5.0, 0),
        (9.5, 0),
        (10.0, 1),
        (9.5, 1),
        (9.0, 0),
        (15.0, 1),
        (20.5, 1),
        (21.0, 2),
        (20.5, 2),
        (20.0, 1),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(b.update(x, ts(i as f64)), want, "{x}");
    }
}

// ports band_test.go: TestBandNoFlapUnderNoise
#[test]
fn band_no_flap_under_noise() {
    let mut r = Rng::new(11, 12);
    let mut flaps = 0;
    for _ in 0..2000 {
        let mut b = must(Duration::ZERO, &SEVERITIES);
        let mean = 55.0 + 45.0 * r.f64();
        let amp = 0.4999 * 5.0 * r.f64();
        let (mut prev, mut naive_prev, mut naive_dir, mut dir) = (0usize, -1i64, 0i64, 0i64);
        for i in 0..500 {
            let x = mean + amp * (2.0 * r.f64() - 1.0);
            let l = b.update(x, ts(i as f64));
            if l != prev {
                let d = if l < prev { -1 } else { 1 };
                assert!(
                    dir == 0 || d == dir,
                    "mean {mean} amp {amp}: level went back to {l}"
                );
                dir = d;
            }
            prev = l;
            let naive = (b2i(x >= 67.5) + b2i(x >= 87.5)) as i64;
            if naive_prev >= 0 && naive != naive_prev {
                let d = if naive < naive_prev { -1 } else { 1 };
                if naive_dir != 0 && d != naive_dir {
                    flaps += 1;
                }
                naive_dir = d;
            }
            naive_prev = naive;
        }
    }
    assert!(
        flaps >= 1000,
        "plain thresholds reversed only {flaps} times"
    );
}

// ports band_test.go: TestBandDwell
#[test]
fn band_dwell() {
    let mut b = must(5 * SEC, &SEVERITIES);
    let got = [
        b.update(95.0, ts(0.0)), // 0 → 2 at once
        b.update(50.0, ts(1.0)), // held
        b.update(80.0, ts(4.0)), // held
        b.update(80.0, ts(5.0)), // 2 → 1
        b.update(50.0, ts(6.0)), // held
        b.update(68.0, ts(7.0)), // inside warn's deadband
        b.update(50.0, ts(10.0)),
    ];
    assert_eq!(got, [2, 2, 2, 1, 1, 1, 0]);
    assert!(b.held() == 3 && b.transitions() == 3);
    b.update(f64::NAN, ts(11.0));
    b.update(100.0, ts(9.0));
    assert!(b.skipped() == 2 && b.level() == 0);
    b.reset();
    assert_eq!(b, must(5 * SEC, &SEVERITIES));
}

// ports band_test.go: TestBandCopies
#[test]
fn band_copies() {
    let mut edges = vec![Edge { up: 1.0, down: 0.0 }];
    let mut b = must(Duration::ZERO, &edges);
    edges[0].up = 100.0;
    assert_eq!(
        b.update(1.0, T0),
        1,
        "changing the caller's slice changed the Band"
    );
    let mut c = b.clone();
    c.update(0.0, ts(1.0));
    assert!(b.level() == 1 && c.level() == 0, "copy not independent");
    let mut z = Band::default();
    assert!(z.update(1e9, T0) == 0 && z.levels() == 1);
}

// ports band_test.go: TestBandInvalid
// Deviation: Go's negative-dwell case is unrepresentable (std Duration).
#[test]
fn band_invalid() {
    let e = |up, down| Edge { up, down };
    for edges in [
        vec![],
        vec![e(f64::NAN, 0.0)],
        vec![e(1.0, f64::NEG_INFINITY)],
        vec![e(1.0, 1.0)],
        vec![e(0.0, 1.0)],
        vec![e(2.0, 0.0), e(2.0, 1.0)],
        vec![e(2.0, 1.0), e(3.0, 1.0)],
        vec![e(2.0, 1.0), e(3.0, 2.0), e(2.5, 2.2)],
    ] {
        assert!(
            matches!(
                Band::new(Duration::ZERO, &edges),
                Err(Error::Invalid { .. })
            ),
            "{edges:?}"
        );
    }
    must(Duration::ZERO, &[e(5.0, 0.0), e(6.0, 1.0)]);
}
