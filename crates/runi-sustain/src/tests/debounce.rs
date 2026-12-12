// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! ports debounce_test.go

use std::time::Duration;

use super::{SEC, T0, ts};
use crate::{Debounce, Delay};

fn delay(secs: u64, readings: usize) -> Delay {
    Delay {
        duration: Duration::from_secs(secs),
        readings,
    }
}

fn feed(d: &mut Debounce, steps: &[(bool, f64)]) -> Vec<bool> {
    steps.iter().map(|&(c, at)| d.update(c, ts(at))).collect()
}

// ports debounce_test.go: TestDebounceOnDelayByTime
#[test]
fn debounce_on_delay_by_time() {
    let mut d = Debounce::new(delay(10, 0), Delay::default());
    let got = feed(
        &mut d,
        &[
            (true, 0.0),
            (true, 5.0),
            (false, 8.0),
            (true, 9.0),
            (true, 18.0),
            (true, 19.0),
            (false, 20.0),
        ],
    );
    assert_eq!(got, [false, false, false, false, false, true, false]);
    assert!(d.transitions() == 2 && d.since() == ts(20.0));
}

// ports debounce_test.go: TestDebounceByReadingsAndBoth
#[test]
fn debounce_by_readings_and_both() {
    let mut d = Debounce::new(delay(0, 3), delay(0, 2));
    let got = feed(
        &mut d,
        &[
            (true, 0.0),
            (true, 1.0),
            (false, 2.0),
            (true, 3.0),
            (true, 4.0),
            (true, 5.0),
            (false, 6.0),
            (true, 7.0),
            (false, 8.0),
            (false, 9.0),
        ],
    );
    assert_eq!(
        got,
        [
            false, false, false, false, false, true, true, true, true, false
        ]
    );
    let mut d = Debounce::new(delay(2, 5), Delay::default());
    let got = feed(
        &mut d,
        &[
            (true, 0.0),
            (true, 10.0),
            (true, 11.0),
            (true, 12.0),
            (true, 13.0),
        ],
    );
    assert_eq!(
        got,
        [false, false, false, false, true],
        "both, readings decide"
    );
    let mut d = Debounce::new(delay(20, 2), Delay::default());
    let got = feed(
        &mut d,
        &[(true, 0.0), (true, 1.0), (true, 19.0), (true, 20.0)],
    );
    assert_eq!(got, [false, false, false, true], "both, time decides");
}

// ports debounce_test.go: TestDebounceIgnoresFlicker
#[test]
fn debounce_ignores_flicker() {
    let mut d = Debounce::new(delay(3, 0), delay(3, 0));
    for i in 0..1000 {
        d.update(i % 3 == 1, ts(i as f64));
    }
    assert!(d.transitions() == 0 && !d.active());
    for i in 1000..1004 {
        d.update(true, ts(i as f64));
    }
    assert!(d.active() && d.since() == ts(1003.0) && d.in_state(ts(1010.0)) == 7 * SEC);
}

// ports debounce_test.go: TestDebounceZeroValueAndPending
#[test]
fn debounce_zero_value_and_pending() {
    let mut d = Debounce::default();
    assert!(d.update(true, T0) && !d.update(false, ts(1.0)) && d.transitions() == 2);
    let mut d = Debounce::new(delay(0, 2), delay(0, 2));
    assert!(!d.pending());
    d.update(true, T0);
    assert!(d.pending());
    d.update(false, ts(1.0));
    assert!(!d.pending());
    d.update(true, ts(2.0));
    d.update(true, ts(3.0));
    assert!(!d.pending() && d.active());
    d.update(false, ts(4.0));
    d.update(true, ts(4.0));
    d.update(true, ts(1.0));
    assert!(d.skipped() == 2 && d.pending());
    d.reset();
    assert_eq!(d, Debounce::new(delay(0, 2), delay(0, 2)));
}

// ports debounce_test.go: TestDebounceInvalid
// Deviation: Go rejects negative For and Readings. Delay holds a std
// Duration and a usize, so no invalid Delay can be built and
// Debounce::new is infallible; nothing is left to reject.
#[test]
fn debounce_invalid_is_unrepresentable() {
    let d = Debounce::new(Delay::default(), Delay::default());
    assert_eq!(d, Debounce::default());
}
