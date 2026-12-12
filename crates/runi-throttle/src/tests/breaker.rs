// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::*;

// ports breaker_test.go: TestNewBreakerInvalid
#[test]
fn new_breaker_invalid() {
    for (th, probes, open) in [
        (0, 1, Duration::ZERO),
        (-1, 1, Duration::ZERO),
        (1, 1, -Duration::NANOSECOND),
        (1, 0, Duration::ZERO),
        (1, -1, Duration::SECOND),
    ] {
        assert!(
            Breaker::new(th, open, probes).is_err(),
            "Breaker::new({th}, {open}, {probes}) accepted"
        );
    }
}

// ports breaker_test.go: TestStateString
// Go's State(7) has no Rust analogue: State is an enum, so an out-of-range
// state cannot exist. The discriminants are held fixed instead.
#[test]
fn state_string() {
    for (s, want) in [
        (State::Closed, "closed"),
        (State::Open, "open"),
        (State::HalfOpen, "half-open"),
    ] {
        assert_eq!(s.to_string(), want);
    }
    assert_eq!(
        (
            State::Closed as u8,
            State::Open as u8,
            State::HalfOpen as u8
        ),
        (0, 1, 2)
    );
}

// ports breaker_test.go: TestBreakerScript
// Every transition of the state machine, in order, with its time and count.
#[test]
fn breaker_script() {
    let mut b = must_breaker(3, 10 * Duration::SECOND, 2);
    use State::*;
    let steps: &[(f64, &str, State, i64, f64)] = &[
        (0.0, "allow", Closed, 0, -1.0),
        (1.0, "fail", Closed, 0, -1.0),
        (2.0, "fail", Closed, 0, -1.0),
        (3.0, "ok", Closed, 0, -1.0), // a success resets the run of failures
        (4.0, "fail", Closed, 0, -1.0),
        (5.0, "fail", Closed, 0, -1.0),
        (6.0, "fail", Open, 1, 6.0), // the third in a row opens it
        (7.0, "deny", Open, 1, 6.0),
        (8.0, "ok", Open, 1, 6.0),      // results while open are ignored
        (15.999, "deny", Open, 1, 6.0), // open for exactly 10 s
        (16.0, "state", HalfOpen, 2, 16.0),
        (16.0, "ok", HalfOpen, 2, 16.0), // no probe out yet: a late result, ignored
        (17.0, "allow", HalfOpen, 2, 16.0),
        (17.0, "allow", HalfOpen, 2, 16.0),
        (17.0, "deny", HalfOpen, 2, 16.0), // only two probes
        (18.0, "ok", HalfOpen, 2, 16.0),
        (19.0, "fail", Open, 3, 19.0), // one probe failed: open again
        (29.0, "allow", HalfOpen, 4, 29.0),
        (29.0, "allow", HalfOpen, 4, 29.0),
        (30.0, "ok", HalfOpen, 4, 29.0),
        (31.0, "ok", Closed, 5, 31.0), // both probes succeeded
        (32.0, "fail", Closed, 5, 31.0),
    ];
    for (i, &(at, what, state, trans, since)) in steps.iter().enumerate() {
        let at = ts(at);
        match what {
            "allow" | "deny" => assert_eq!(b.allow(at), what == "allow", "step {i}"),
            "ok" | "fail" => b.record(what == "ok", at),
            _ => {}
        }
        assert!(
            b.state(at) == state && b.transitions() == trans,
            "step {i}: {} after {}",
            b.state(at),
            b.transitions()
        );
        if since >= 0.0 {
            assert_eq!(b.since(), ts(since), "step {i}");
        }
    }
    assert!(b.failures() == 1 && b.open_until().is_zero());
    b.reset();
    assert!(
        b.state(ts(0.0)) == Closed
            && b.transitions() == 0
            && b.failures() == 0
            && b.since().is_zero(),
        "reset"
    );
}

// ports breaker_test.go: TestBreakerOpenUntil
#[test]
fn breaker_open_until() {
    let mut b = must_breaker(1, 5 * Duration::SECOND, 1);
    b.record(false, ts(2.0));
    assert_eq!(b.open_until(), ts(7.0));
    // A clock stepped back cannot end the open period early.
    b.allow(ts(100.0));
    assert_eq!(
        b.state(ts(100.0)),
        State::HalfOpen,
        "not half-open after the period"
    );
    b.record(false, ts(100.0));
    assert!(
        !b.allow(ts(50.0)) && b.state(ts(50.0)) == State::Open && b.late() == 2,
        "a late time ended the open period"
    );
}

// ports breaker_test.go: TestBreakerZeroOpen
// An open duration of zero lets the first call after opening probe at once.
#[test]
fn breaker_zero_open() {
    let mut b = must_breaker(1, Duration::ZERO, 1);
    b.record(false, ts(1.0));
    assert_eq!(b.state, State::Open, "did not open");
    assert!(
        b.allow(ts(1.0)) && !b.allow(ts(1.0)),
        "not exactly one probe at once"
    );
    b.record(true, ts(1.0));
    assert!(b.state(ts(1.0)) == State::Closed && b.transitions() == 3);
}
