// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! ports rules_test.go

use std::time::Duration;

use super::{Rng, accepted, random_readings};
use crate::{Band, Debounce, Delay, Direction, Edge, Hysteresis, NofM, Slew, Time};

// ports rules_test.go: TestSkippedLeaveNoTrace
// Go compares with reflect.DeepEqual; here derived PartialEq over every field.
#[test]
fn skipped_leave_no_trace() {
    let mut r = Rng::new(13, 14);
    for _ in 0..200 {
        let rs = random_readings(&mut r, 200, -5, 5);
        let (acc_x, skip_x) = accepted(&rs, true);
        let (acc_c, skip_c) = accepted(&rs, false);
        assert!(skip_x > 0 && skip_c > 0, "the series has nothing to skip");
        let dwell = Duration::from_secs(r.intn(3) as u64);

        let mut h = Hysteresis::new(Direction::High, 2.0, -1.0, dwell).unwrap();
        let mut b = Band::new(
            dwell,
            &[
                Edge {
                    up: -2.0,
                    down: -3.0,
                },
                Edge { up: 3.0, down: 0.0 },
            ],
        )
        .unwrap();
        let mut w = NofM::new(Direction::Low, 0.0, 3, 5).unwrap();
        let mut s = Slew::new(0.5, 2.0).unwrap();
        let mut d = Debounce::new(
            Delay {
                duration: 2 * Duration::from_secs(1),
                readings: 0,
            },
            Delay {
                duration: Duration::ZERO,
                readings: 2,
            },
        );
        let (mut h2, mut b2, mut w2, mut s2, mut d2) = (h, b.clone(), w, s, d);
        for rd in &rs {
            h.update(rd.x, rd.at);
            b.update(rd.x, rd.at);
            w.update(rd.x, rd.at);
            s.update(rd.x, rd.at);
            d.update(rd.cond, rd.at);
        }
        for rd in &acc_x {
            h2.update(rd.x, rd.at);
            b2.update(rd.x, rd.at);
            w2.update(rd.x, rd.at);
            s2.update(rd.x, rd.at);
        }
        for rd in &acc_c {
            d2.update(rd.cond, rd.at);
        }
        for (name, got, want, skipped) in [
            ("Hysteresis", &mut h.c, &h2.c, skip_x),
            ("Band", &mut b.c, &b2.c, skip_x),
            ("NofM", &mut w.c, &w2.c, skip_x),
            ("Slew", &mut s.c, &s2.c, skip_x),
            ("Debounce", &mut d.c, &d2.c, skip_c),
        ] {
            assert!(
                got.skipped == skipped && want.skipped == 0,
                "{name} skipped {} (twin {}), want {skipped}",
                got.skipped,
                want.skipped
            );
            got.skipped = 0;
        }
        assert_eq!(h, h2, "Hysteresis: skipped readings left a trace");
        assert_eq!(b, b2, "Band: skipped readings left a trace");
        assert_eq!(w, w2, "NofM: skipped readings left a trace");
        assert_eq!(s, s2, "Slew: skipped readings left a trace");
        assert_eq!(d, d2, "Debounce: skipped readings left a trace");
    }
}

// ports rules_test.go: TestOutOfOrder
#[test]
fn out_of_order() {
    let mut h = Hysteresis::new(Direction::High, 1.0, 0.0, Duration::ZERO).unwrap();
    let mut w = NofM::new(Direction::High, 1.0, 1, 1).unwrap();
    let mut b = Band::new(Duration::ZERO, &[Edge { up: 1.0, down: 0.0 }]).unwrap();
    let mut d = Debounce::new(Delay::default(), Delay::default());
    let mut s = Slew::new(1.0, 1.0).unwrap();
    let early = Time::ZERO; // the epoch is a valid first reading
    h.update(0.0, early);
    w.update(0.0, early);
    b.update(0.0, early);
    d.update(false, early);
    s.update(0.0, early);
    let late = early.add(Duration::from_secs(1));
    assert!(
        h.update(5.0, late)
            && w.update(5.0, late)
            && b.update(5.0, late) == 1
            && d.update(true, late)
            && s.update(5.0, late) == 1.0
    );
    for at in [late, early, late.add_nanos(-1)] {
        assert!(
            h.update(-5.0, at)
                && w.update(-5.0, at)
                && b.update(-5.0, at) == 1
                && d.update(false, at)
                && s.update(-5.0, at) == 1.0,
            "a reading not after the last changed the state"
        );
    }
    for n in [
        h.skipped(),
        w.skipped(),
        b.skipped(),
        d.skipped(),
        s.skipped(),
    ] {
        assert_eq!(n, 3);
    }
}
