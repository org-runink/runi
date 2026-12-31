// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! ports nofm_test.go

use super::{SEC, ts};
use crate::{Direction, Error, NofM};
use Direction::{High, Low};

pub(crate) fn must(dir: Direction, level: f64, need: usize, size: usize) -> NofM {
    NofM::new(dir, level, need, size).unwrap()
}

// ports nofm_test.go: TestNofMKnownAnswer
#[test]
fn nofm_known_answer() {
    let mut w = must(High, 10.0, 2, 3);
    let got: Vec<bool> = [12.0, 5.0, 10.0, 3.0, 4.0, 11.0, 2.0, 15.0]
        .into_iter()
        .enumerate()
        .map(|(i, x)| w.update(x, ts(i as f64)))
        .collect();
    assert_eq!(got, [false, false, true, false, false, false, false, true]);
    assert!(
        w.count() == 2 && w.len() == 3 && w.need() == 2 && w.size() == 3 && w.transitions() == 3
    );
    let mut l = must(Low, 1.0, 3, 4);
    let got: Vec<bool> = [1.0, 2.0, 0.0, 1.5, -1.0, 1.0, 7.0]
        .into_iter()
        .enumerate()
        .map(|(i, x)| l.update(x, ts(i as f64)))
        .collect();
    assert_eq!(got, [false, false, false, false, false, true, false]);
}

// ports nofm_test.go: TestNofMSixtyFour
#[test]
fn nofm_sixty_four() {
    let mut w = must(High, 1.0, 64, 64);
    for i in 0..64 {
        assert_eq!(w.update(1.0, ts(i as f64)), i == 63, "reading {i}");
    }
    assert!(w.count() == 64 && w.len() == 64);
    assert!(!w.update(0.0, ts(64.0)) && w.count() == 63);
    w.reset();
    assert_eq!(w, must(High, 1.0, 64, 64));
}

// ports nofm_test.go: TestNofMSkips
#[test]
fn nofm_skips() {
    let mut w = must(High, 0.0, 1, 2);
    w.update(1.0, ts(1.0));
    w.update(f64::NAN, ts(2.0));
    w.update(f64::INFINITY, ts(3.0));
    w.update(1.0, ts(1.0)); // duplicate time
    assert!(
        w.len() == 1
            && w.skipped() == 3
            && w.active()
            && w.since() == ts(1.0)
            && w.in_state(ts(3.0)) == 2 * SEC
    );
}

// ports nofm_test.go: TestNofMInvalid
// Deviation: Go's invalid direction 0 is unrepresentable.
#[test]
fn nofm_invalid() {
    for (dir, level, need, size) in [
        (High, f64::NAN, 1, 1),
        (Low, f64::NEG_INFINITY, 1, 1),
        (High, 0.0, 1, 0),
        (High, 0.0, 1, 65),
        (High, 0.0, 0, 3),
        (High, 0.0, 4, 3),
    ] {
        assert!(
            matches!(
                NofM::new(dir, level, need, size),
                Err(Error::Invalid { .. })
            ),
            "{dir} {level} {need} {size}"
        );
    }
}
