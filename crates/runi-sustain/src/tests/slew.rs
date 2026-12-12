// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! ports slew_test.go

use super::{Rng, T0, b2i, secs_between, ts};
use crate::{Error, Slew};

fn must(rise: f64, fall: f64) -> Slew {
    Slew::new(rise, fall).unwrap()
}

// ports slew_test.go: TestSlewKnownAnswer
#[test]
fn slew_known_answer() {
    let mut s = must(2.0, 5.0);
    assert!(s.value().is_nan());
    for (x, at, want, limited) in [
        (10.0, 0.0, 10.0, false),
        (20.0, 1.0, 12.0, true),
        (20.0, 3.5, 17.0, true),
        (18.0, 4.0, 18.0, false),
        (0.0, 5.0, 13.0, true),
        (13.0, 6.0, 13.0, false),
        (-10.0, 10.0, -7.0, true),
    ] {
        let got = s.update(x, ts(at));
        assert!(
            got == want && s.limited() == limited,
            "update({x}, {at}s) = {got} limited {}",
            s.limited()
        );
    }
}

// ports slew_test.go: TestSlewInfiniteRates
#[test]
fn slew_infinite_rates() {
    let mut s = must(f64::INFINITY, 1.0);
    s.update(0.0, T0);
    assert!(s.update(1e300, ts(1e-9)) == 1e300 && !s.limited());
    assert!(s.update(0.0, ts(1.0)) == 1e300 && s.limited());
    let mut s = must(f64::MAX, f64::MAX);
    s.update(-1e308, T0);
    assert!(s.update(1e308, ts(10.0)) == 1e308 && s.update(-1e308, ts(20.0)) == -1e308);
}

// ports slew_test.go: TestSlewBound
#[test]
fn slew_bound() {
    let mut r = Rng::new(9, 10);
    let mut limited = 0;
    for _ in 0..500 {
        let (rise, fall) = ((6.0 * r.f64() - 3.0).exp(), (6.0 * r.f64() - 3.0).exp());
        let mut s = must(rise, fall);
        let mut at = T0;
        let mut y = s.update(100.0 * r.norm(), at);
        for _ in 0..300 {
            let dt = ((r.exp() * 1e9) as i64).max(1);
            let prev = at;
            at = at.add_nanos(dt);
            let x = y + 10.0 * r.norm();
            let got = s.update(x, at);
            let dts = secs_between(at, prev);
            let (up, down) = (y + rise * dts, y - fall * dts);
            assert!(
                !(got > up || got < down),
                "y {y} → {got}: outside [{down}, {up}]"
            );
            assert!(
                (got - y) * (x - got) >= 0.0,
                "y {y} → {got} passed the input {x}"
            );
            assert_eq!(s.limited(), got != x);
            assert!(
                !s.limited() || got == up || got == down,
                "limited to {got}, not a bound"
            );
            limited += b2i(s.limited());
            y = got;
        }
    }
    assert!(limited >= 1000, "only {limited} limited moves");
}

// ports slew_test.go: TestSlewSkips
#[test]
fn slew_skips() {
    let mut s = must(1.0, 1.0);
    s.update(0.0, T0);
    assert!(
        s.update(f64::NAN, ts(1.0)) == 0.0
            && s.update(5.0, T0) == 0.0
            && s.update(5.0, ts(-1.0)) == 0.0
    );
    assert!(s.update(5.0, ts(3.0)) == 3.0 && s.skipped() == 3);
    s.reset();
    assert_eq!(s, must(1.0, 1.0));
}

// ports slew_test.go: TestSlewInvalid
#[test]
fn slew_invalid() {
    for (a, b) in [
        (0.0, 1.0),
        (-1.0, 1.0),
        (f64::NAN, 1.0),
        (1.0, 0.0),
        (1.0, f64::NAN),
        (1.0, f64::NEG_INFINITY),
    ] {
        assert!(
            matches!(Slew::new(a, b), Err(Error::Invalid { .. })),
            "{a} {b}"
        );
    }
}
