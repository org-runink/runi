// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! ports model_test.go: every type against its reference, over random
//! parameters and random readings with duplicates, out-of-order times and
//! non-finite values mixed in.

use std::time::Duration;

use super::*;
use crate::{Band, Debounce, Delay, Direction, Edge, Hysteresis, MAX_SIZE, NofM, Slew};

// ports model_test.go: TestModels
#[test]
fn models() {
    let mut r = Rng::new(3, 4);
    for round in 0..400 {
        let rs = random_readings(&mut r, 300, -6, 6);
        let (acc_x, skip_x) = accepted(&rs, true);
        let (acc_c, skip_c) = accepted(&rs, false);
        let dwell = Duration::from_secs(2 * r.intn(4) as u64);
        let dir = if r.intn(2) == 0 {
            Direction::High
        } else {
            Direction::Low
        };

        // Hysteresis.
        let (a, mut b) = (r.intn(9) as f64 - 4.0, r.intn(9) as f64 - 4.0);
        if a == b {
            b += 1.0;
        }
        let (mut set, mut clear) = (a.max(b), a.min(b));
        if dir == Direction::Low {
            (set, clear) = (clear, set);
        }
        let mut h = Hysteresis::new(dir, set, clear, dwell).unwrap();
        let want = trace(&acc_x, &ref_hysteresis(dir, set, clear, dwell, &acc_x));
        let mut k = 0;
        for rd in &rs {
            let before = h.skipped();
            let on = h.update(rd.x, rd.at);
            if h.skipped() > before {
                continue;
            }
            check_state(
                "Hysteresis",
                k,
                b2i(on),
                h.since(),
                h.transitions(),
                want[k],
            );
            k += 1;
        }
        assert_eq!(h.skipped(), skip_x, "round {round}: Hysteresis skipped");
        if dwell.is_zero() {
            let dec = ref_hysteresis_decisive(dir, set, clear, &acc_x);
            for i in 0..dec.len() {
                assert_eq!(
                    dec[i], want[i].level,
                    "round {round}: the two Hysteresis references disagree at {i}"
                );
            }
        }

        // Band, two or three edges.
        let e = |up, down| Edge { up, down };
        let edges = if r.intn(2) == 0 {
            vec![e(-3.0, -4.0), e(1.0, -2.0), e(5.0, 1.5)]
        } else {
            vec![e(-2.0, -4.0), e(2.0, 0.0)]
        };
        let mut bd = Band::new(dwell, &edges).unwrap();
        let want = trace(&acc_x, &ref_band(&edges, dwell, &acc_x));
        let mut k = 0;
        for rd in &rs {
            let before = bd.skipped();
            let l = bd.update(rd.x, rd.at);
            if bd.skipped() > before {
                continue;
            }
            check_state("Band", k, l, bd.since(), bd.transitions(), want[k]);
            k += 1;
        }
        assert_eq!(bd.skipped(), skip_x, "round {round}: Band skipped");

        // NofM.
        let mut m = 1 + r.intn(MAX_SIZE);
        if r.intn(4) == 0 {
            m = 1 + r.intn(6);
        }
        let n = 1 + r.intn(m);
        let level = r.intn(9) as f64 - 4.0;
        let mut w = NofM::new(dir, level, n, m).unwrap();
        let want = trace(&acc_x, &ref_nofm(dir, level, n, m, &acc_x));
        let mut k = 0;
        for rd in &rs {
            let before = w.skipped();
            let on = w.update(rd.x, rd.at);
            if w.skipped() > before {
                continue;
            }
            check_state("NofM", k, b2i(on), w.since(), w.transitions(), want[k]);
            assert_eq!(w.len(), (k + 1).min(m), "NofM len");
            k += 1;
        }
        assert_eq!(w.skipped(), skip_x, "round {round}: NofM skipped");

        // Debounce.
        let mut dl = || Delay {
            duration: Duration::from_secs(3 * r.intn(4) as u64),
            readings: r.intn(4),
        };
        let (on, off) = (dl(), dl());
        let mut d = Debounce::new(on, off);
        let want = trace(&acc_c, &ref_debounce(on, off, &acc_c));
        let mut k = 0;
        for rd in &rs {
            let before = d.skipped();
            let st = d.update(rd.cond, rd.at);
            if d.skipped() > before {
                continue;
            }
            check_state("Debounce", k, b2i(st), d.since(), d.transitions(), want[k]);
            k += 1;
        }
        assert_eq!(d.skipped(), skip_c, "round {round}: Debounce skipped");

        // Slew.
        let (rise, fall) = (0.25 * (1 + r.intn(8)) as f64, 0.25 * (1 + r.intn(8)) as f64);
        let mut s = Slew::new(rise, fall).unwrap();
        let ws = ref_slew(rise, fall, &acc_x);
        let mut k = 0;
        for rd in &rs {
            let before = s.skipped();
            let y = s.update(rd.x, rd.at);
            if s.skipped() > before {
                continue;
            }
            assert_eq!(y, ws[k], "round {round}: Slew reading {k}");
            k += 1;
        }
        assert_eq!(s.skipped(), skip_x, "round {round}: Slew skipped");
    }
}

// ports model_test.go: TestNofMExhaustive
#[test]
fn nofm_exhaustive() {
    const LENGTH: usize = 12;
    for m in 1..=LENGTH {
        for n in 1..=m {
            for pat in 0..1u32 << LENGTH {
                let mut w = NofM::new(Direction::High, 1.0, n, m).unwrap();
                let mut hist = 0u64;
                for i in 0..LENGTH {
                    let bit = u64::from((pat >> i) & 1);
                    let got = w.update(bit as f64, ts(i as f64));
                    hist = hist << 1 | bit;
                    let c = (hist & ((1 << m) - 1)).count_ones() as usize;
                    assert!(
                        got == (c >= n) && w.count() == c,
                        "n {n} m {m} pattern {pat:b} after {}",
                        i + 1
                    );
                }
            }
        }
    }
}
