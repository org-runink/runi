// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::*;

// ports quota_test.go: TestNewQuotaInvalid
#[test]
fn new_quota_invalid() {
    for (limit, w) in [
        (0, Duration::SECOND),
        (-1, Duration::SECOND),
        (1, Duration::ZERO),
        (1, -Duration::SECOND),
    ] {
        assert!(
            Quota::new(limit, w, t0()).is_err(),
            "Quota::new({limit}, {w}) accepted"
        );
    }
}

// ports quota_test.go: TestQuotaScript
// Two per minute, windows starting on the half minute. t0 lies in the window
// [−30 s, 30 s), before the origin.
#[test]
fn quota_script() {
    let mut b = must_quota(2, Duration::MINUTE, ts(30.0));
    assert!(
        b.limit() == 2 && b.window() == Duration::MINUTE,
        "parameters"
    );
    assert!(b.remaining(ts(0.0)) == 2 && b.window_end(ts(0.0)) == ts(30.0));
    assert!(
        b.allow(ts(0.0)) && b.allow(ts(10.0)) && !b.allow(ts(29.999)),
        "not exactly two in the first window"
    );
    assert!(
        b.remaining(ts(29.0)) == 0 && b.remaining(ts(30.0)) == 2,
        "remaining across the boundary"
    );
    assert_eq!(
        b.window_end(ts(30.0)),
        ts(90.0),
        "a boundary time belongs to the window it starts"
    );
    assert!(
        !b.allow_n(ts(30.0), 3) && b.allow_n(ts(30.0), 2) && !b.allow(ts(89.0)),
        "allow_n in the second window"
    );
    assert!(
        b.allow_n(ts(89.0), 0) && b.allow_n(ts(89.0), -1),
        "allow_n of nothing refused"
    );
    assert!(
        b.allow(ts(90.0)) && b.remaining(ts(90.0)) == 1,
        "third window"
    );
    // Far before the origin: windows exist there too, aligned the same way.
    let mut c = must_quota(1, Duration::MINUTE, ts(30.0));
    assert!(
        c.window_end(ts(-3600.0)) == ts(-3570.0)
            && c.allow(ts(-3600.0))
            && !c.allow(ts(-3571.0))
            && c.allow(ts(-3570.0)),
        "windows before the origin"
    );
    assert_eq!((b.allowed(), b.denied(), b.late()), (4, 3, 0));
    b.reset();
    assert!(
        b.allowed() == 0
            && b.denied() == 0
            && b.remaining(ts(90.0)) == 2
            && b.limit() == 2
            && b.window() == Duration::MINUTE,
        "reset"
    );
    assert!(b.allow(ts(0.0)), "after reset an earlier time is not late");
}

// ports quota_test.go: TestQuotaLate
// A clock stepped back cannot reopen an earlier window.
#[test]
fn quota_late() {
    let mut b = must_quota(1, Duration::MINUTE, t0());
    assert!(b.allow(ts(59.0)) && b.allow(ts(60.0)), "one per window");
    assert!(
        !b.allow(ts(59.0)) && b.late() == 1,
        "a late call reopened the earlier window"
    );
    assert!(
        b.remaining(ts(0.0)) == 0 && b.window_end(ts(0.0)) == ts(120.0),
        "queries with a late time do not use the latest"
    );
}
