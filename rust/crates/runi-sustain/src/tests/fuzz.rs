// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! ports fuzz_test.go: FuzzSustain as a bounded deterministic property test,
//! on the Go seed corpus and a fixed number of random inputs.

use std::time::Duration;

use super::*;
use crate::{Band, Debounce, Delay, Direction, Edge, Hysteresis, NofM, Slew};

/// 10-byte records: a little-endian f64, then a signed 16-bit time step in
/// milliseconds whose low bit is the Debounce condition.
fn fuzz_readings(b: &[u8]) -> Vec<Reading> {
    let mut at = T0;
    b.as_chunks::<10>()
        .0
        .iter()
        .take(256)
        .map(|c| {
            let x = f64::from_bits(u64::from_le_bytes(c[..8].try_into().unwrap()));
            let step = i16::from_le_bytes([c[8], c[9]]);
            at = at.add_nanos(step as i64 * 1_000_000);
            Reading {
                x,
                cond: step & 1 != 0,
                at,
            }
        })
        .collect()
}

fn record(x: f64, step_ms: i16) -> Vec<u8> {
    let mut b = x.to_bits().to_le_bytes().to_vec();
    b.extend(step_ms.to_le_bytes());
    b
}

#[allow(clippy::too_many_arguments)]
fn oracle(b: &[u8], p: f64, q: f64, n: u8, m: u8, dwell_ms: u16, low: bool) {
    let rs = fuzz_readings(b);
    let (acc_x, _) = accepted(&rs, true);
    let (acc_c, _) = accepted(&rs, false);
    let dwell = Duration::from_millis(dwell_ms as u64);
    let dir = if low { Direction::Low } else { Direction::High };
    let (gmax, gmin) = (if p >= q { p } else { q }, if p <= q { p } else { q });

    let (mut set, mut clear) = (gmax, gmin);
    if low {
        (set, clear) = (clear, set);
    }
    let h = Hysteresis::new(dir, set, clear, dwell);
    let valid = p.is_finite() && q.is_finite() && p != q;
    assert_eq!(h.is_ok(), valid, "Hysteresis::new({dir}, {set}, {clear})");
    if let Ok(mut h) = h {
        let want = ref_hysteresis(dir, set, clear, dwell, &acc_x);
        let mut k = 0;
        for r in &rs {
            let before = h.skipped();
            let on = h.update(r.x, r.at);
            if h.skipped() == before {
                assert_eq!(b2i(on), want[k], "Hysteresis reading {k}");
                k += 1;
            }
        }
    }

    let edges = [
        Edge {
            up: gmax,
            down: gmin,
        },
        Edge {
            up: gmax + 1.0,
            down: gmin + 1.0,
        },
    ];
    let bd = Band::new(dwell, &edges);
    let valid = p.is_finite()
        && q.is_finite()
        && p != q
        && edges[1].down < edges[1].up
        && edges[1].up > edges[0].up
        && edges[1].down > edges[0].down;
    assert_eq!(bd.is_ok(), valid, "Band::new({edges:?})");
    if let Ok(mut bd) = bd {
        let want = ref_band(&edges, dwell, &acc_x);
        let mut k = 0;
        for r in &rs {
            let before = bd.skipped();
            let l = bd.update(r.x, r.at);
            if bd.skipped() == before {
                assert_eq!(l, want[k], "Band reading {k}");
                k += 1;
            }
        }
    }

    let w = NofM::new(dir, p, n as usize, m as usize);
    let valid = p.is_finite() && (1..=64).contains(&m) && n >= 1 && n <= m;
    assert_eq!(w.is_ok(), valid, "NofM::new({p}, {n}, {m})");
    if let Ok(mut w) = w {
        let want = ref_nofm(dir, p, n as usize, m as usize, &acc_x);
        let mut k = 0;
        for r in &rs {
            let before = w.skipped();
            let on = w.update(r.x, r.at);
            if w.skipped() == before {
                assert_eq!(b2i(on), want[k], "NofM reading {k}");
                k += 1;
            }
        }
    }

    let on = Delay {
        duration: dwell,
        readings: (n % 8) as usize,
    };
    let off = Delay {
        duration: dwell / 2,
        readings: (m % 8) as usize,
    };
    let mut d = Debounce::new(on, off);
    let want = ref_debounce(on, off, &acc_c);
    let mut k = 0;
    for r in &rs {
        let before = d.skipped();
        let st = d.update(r.cond, r.at);
        if d.skipped() == before {
            assert_eq!(b2i(st), want[k], "Debounce reading {k}");
            k += 1;
        }
    }

    let (rise, fall) = (p.abs(), q.abs());
    let s = Slew::new(rise, fall);
    assert_eq!(
        s.is_ok(),
        rise > 0.0 && fall > 0.0,
        "Slew::new({rise}, {fall})"
    );
    if let Ok(mut s) = s {
        let ws = ref_slew(rise, fall, &acc_x);
        let (mut k, mut y, mut last) = (0, 0.0, T0);
        for r in &rs {
            let before = s.skipped();
            let got = s.update(r.x, r.at);
            if s.skipped() > before {
                continue;
            }
            assert!(
                got == ws[k] || got.is_nan() && ws[k].is_nan(),
                "Slew reading {k}: {got}, want {}",
                ws[k]
            );
            if k > 0 {
                let dt = secs_between(r.at, last);
                assert!(
                    !(got > y + rise * dt || got < y - fall * dt || (got - y) * (r.x - got) < 0.0),
                    "Slew {y} → {got} toward {} over {dt}s: bound broken",
                    r.x
                );
            }
            (k, y, last) = (k + 1, got, r.at);
        }
    }
}

fn special(r: &mut Rng) -> f64 {
    [
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        0.0,
        -0.0,
        5e-324,
        1e-300,
        -1e-300,
        f64::MAX,
        -f64::MAX,
        1e308,
        0.5,
    ][r.intn(12)]
}

// ports fuzz_test.go: FuzzSustain
#[test]
fn fuzz_sustain() {
    let cat = |rs: &[Vec<u8>]| rs.concat();
    oracle(
        &cat(&[
            record(1.0, 1000),
            record(5.0, 1000),
            record(-3.0, 1001),
            record(5.0, -500),
            record(f64::NAN, 7),
        ]),
        2.0,
        0.0,
        2,
        3,
        1500,
        false,
    );
    oracle(
        &cat(&[
            record(f64::INFINITY, 1),
            record(f64::MAX, 1),
            record(-f64::MAX, 1),
            record(0.0, 0),
        ]),
        1e308,
        -1e308,
        1,
        64,
        0,
        true,
    );
    oracle(
        &cat(&[
            record(0.5, 3),
            record(0.5, 3),
            record(0.4, -1),
            record(0.6, 2),
        ]),
        0.5,
        0.5,
        0,
        0,
        1,
        true,
    );
    oracle(
        &cat(&[record(5e-324, 9), record(-0.0, 9), record(1e-300, 9)]),
        1e-300,
        -1e-300,
        5,
        4,
        65535,
        false,
    );
    let mut r = Rng::new(301, 1);
    for _ in 0..2000 {
        let n = r.intn(60);
        let recs: Vec<Vec<u8>> = (0..n)
            .map(|_| {
                let x = match r.intn(6) {
                    0 => f64::from_bits(r.u64()),
                    1 => special(&mut r),
                    _ => r.intn(13) as f64 - 6.0,
                };
                let step = if r.intn(4) == 0 {
                    r.u64() as i16
                } else {
                    (r.intn(4000) as i16) - 1000
                };
                record(x, step)
            })
            .collect();
        let pq = |r: &mut Rng| match r.intn(4) {
            0 => special(r),
            1 => f64::from_bits(r.u64()),
            _ => r.intn(9) as f64 - 4.0,
        };
        let (p, q) = (pq(&mut r), pq(&mut r));
        let (nn, mm) = if r.intn(3) == 0 {
            (r.u64() as u8, r.u64() as u8)
        } else {
            (r.intn(8) as u8, r.intn(70) as u8)
        };
        let dwell = if r.intn(2) == 0 {
            r.u64() as u16
        } else {
            r.intn(5000) as u16
        };
        oracle(&cat(&recs), p, q, nn, mm, dwell, r.intn(2) == 0);
    }
}
