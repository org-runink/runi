// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! ports hysteresis_test.go

use std::time::Duration;

use super::{Rng, SEC, T0, ts};
use crate::{Direction, Error, Hysteresis};
use Direction::{High, Low};

pub(crate) fn must(dir: Direction, set: f64, clear: f64, dwell: Duration) -> Hysteresis {
    Hysteresis::new(dir, set, clear, dwell).unwrap()
}

fn feed(h: &mut Hysteresis, start: f64, xs: &[f64]) -> Vec<bool> {
    xs.iter()
        .enumerate()
        .map(|(i, &x)| h.update(x, ts(start + i as f64)))
        .collect()
}

// ports hysteresis_test.go: TestHysteresisKnownAnswer
#[test]
fn hysteresis_known_answer() {
    let mut h = must(High, 90.0, 80.0, Duration::ZERO);
    let got = feed(
        &mut h,
        0.0,
        &[85.0, 89.9, 90.0, 85.0, 80.1, 80.0, 85.0, 95.0],
    );
    assert_eq!(got, [false, false, true, true, true, false, false, true]);
    assert!(h.transitions() == 3 && h.since() == ts(7.0));
    let mut l = must(Low, 10.0, 20.0, Duration::ZERO);
    let got = feed(&mut l, 0.0, &[15.0, 10.1, 10.0, 19.9, 20.0, 15.0, 5.0]);
    assert_eq!(got, [false, false, true, true, false, false, true]);
    let mut f = must(High, 90.0, 80.0, Duration::from_secs(3600));
    assert!(
        f.update(100.0, T0) && f.transitions() == 1,
        "a first reading past set did not turn on at once"
    );
}

// ports hysteresis_test.go: TestHysteresisInvalid
// Deviation: Go's invalid directions (0, 3) and negative dwell are
// unrepresentable (an enum and a std Duration).
#[test]
fn hysteresis_invalid() {
    for (dir, set, clear) in [
        (High, f64::NAN, 1.0),
        (High, f64::INFINITY, 1.0),
        (High, 2.0, f64::NAN),
        (High, 2.0, f64::NEG_INFINITY),
        (High, 1.0, 1.0),
        (High, 1.0, 2.0),
        (Low, 2.0, 1.0),
        (Low, 1.0, 1.0),
    ] {
        assert!(
            matches!(
                Hysteresis::new(dir, set, clear, Duration::ZERO),
                Err(Error::Invalid { .. })
            ),
            "{dir} {set} {clear}"
        );
    }
    assert!(Hysteresis::new(Low, 1.0, 2.0, Duration::ZERO).is_ok());
}

// ports hysteresis_test.go: TestDirectionString
// Deviation: Direction(0) and Direction(-3) do not exist in the Rust enum.
#[test]
fn direction_string() {
    assert_eq!(High.to_string(), "high");
    assert_eq!(Low.to_string(), "low");
}

// ports hysteresis_test.go: TestHysteresisNoFlapUnderNoise
#[test]
fn hysteresis_no_flap_under_noise() {
    let mut r = Rng::new(5, 6);
    let (set, clear) = (90.0, 80.0);
    let mut comparator_flaps = 0;
    for _ in 0..2000 {
        let dir = if r.intn(2) == 0 { High } else { Low };
        let (s, c) = if dir == Low {
            (clear, set)
        } else {
            (set, clear)
        };
        let mut h = must(dir, s, c, Duration::ZERO);
        let mean = 70.0 + 30.0 * r.f64();
        let amp = 0.4999 * (set - clear) * r.f64();
        let (mid, mut prev) = ((set + clear) / 2.0, false);
        for i in 0..500 {
            let x = mean + amp * (2.0 * r.f64() - 1.0);
            h.update(x, ts(i as f64));
            let above = x >= mid;
            if i > 0 && above != prev {
                comparator_flaps += 1;
            }
            prev = above;
        }
        assert!(
            h.transitions() <= 1,
            "{dir} mean {mean} amp {amp}: {} transitions",
            h.transitions()
        );
    }
    assert!(
        comparator_flaps >= 1000,
        "a single threshold flapped only {comparator_flaps} times"
    );
}

// ports hysteresis_test.go: TestHysteresisDwell
#[test]
fn hysteresis_dwell() {
    let mut h = must(High, 1.0, 0.0, 10 * SEC);
    let mut got = feed(&mut h, 0.0, &[1.0]);
    got.extend([
        h.update(0.0, ts(3.0)),
        h.update(0.0, ts(9.0)),
        h.update(0.5, ts(10.0)),
        h.update(0.0, ts(11.0)),
    ]);
    assert_eq!(got, [true, true, true, true, false]);
    assert!(h.held() == 2 && h.transitions() == 2 && h.since() == ts(11.0));
    assert!(
        h.update(1.0, ts(21.0)),
        "a change exactly one dwell after the last was refused"
    );

    let mut r = Rng::new(7, 8);
    let mut held = 0;
    for _ in 0..200 {
        let dwell = Duration::from_secs(1 + r.intn(20) as u64);
        let mut h = must(High, 1.0, -1.0, dwell);
        let mut last = T0;
        let mut at = T0;
        for _ in 0..400 {
            at = at.add(Duration::from_millis(1 + r.intn(3000) as u64));
            let n = h.transitions();
            h.update(r.intn(5) as f64 - 2.0, at);
            if h.transitions() > n {
                assert!(
                    n == 0 || at.since(last) as i128 >= dwell.as_nanos() as i128,
                    "changes too close, dwell {dwell:?}"
                );
                last = at;
            }
        }
        held += h.held();
    }
    assert!(held > 0, "the dwell never held a change back");
}

// ports hysteresis_test.go: TestHysteresisSinceInStateReset
#[test]
fn hysteresis_since_in_state_reset() {
    let mut h = must(High, 2.0, 1.0, SEC);
    assert!(h.in_state(ts(5.0)).is_zero() && h.since().is_zero() && !h.active());
    h.update(0.0, ts(1.0));
    assert!(
        h.since() == ts(1.0) && h.in_state(ts(4.0)) == 3 * SEC && h.in_state(ts(0.0)).is_zero()
    );
    h.update(3.0, ts(2.0));
    h.update(0.0, ts(2.5));
    h.update(f64::NAN, ts(3.0));
    assert!(h.active() && h.held() == 1 && h.skipped() == 1 && h.transitions() == 1);
    h.reset();
    assert_eq!(h, must(High, 2.0, 1.0, SEC));
}
