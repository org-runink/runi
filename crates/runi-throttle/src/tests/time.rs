// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The time types and the PCG stand in for Go's standard library, so they are
//! held to Go's outputs directly. These have no Go test of their own; the
//! goldens were produced by Go 1.27 (`rand.NewPCG`, `time.Duration.String`).

use super::*;

#[test]
fn pcg_matches_go() {
    let mut p = Pcg::new(1, 2);
    assert_eq!(
        [p.uint64(), p.uint64(), p.uint64()],
        [
            14192431797130687760,
            11371241257079532652,
            14470142590855381128
        ]
    );
    let mut p = Pcg::new(0, 0x9e37_79b9_7f4a_7c15);
    assert_eq!(
        [p.uint64(), p.uint64()],
        [8526951665006212644, 13293009889659832503]
    );
}

#[test]
fn duration_display_matches_go() {
    let ns = Duration::from_nanos;
    for (d, want) in [
        (ns(0), "0s"),
        (ns(1), "1ns"),
        (ns(1_100), "1.1µs"),
        (ns(2_200_000), "2.2ms"),
        (ns(77_000_000), "77ms"),
        (ns(1_600_000_000), "1.6s"),
        (ns(90_000_000_000), "1m30s"),
        (ns(300_000_000_000), "5m0s"),
        (ns(3_723_500_000_000), "1h2m3.5s"),
        (ns(-1_500_000_000), "-1.5s"),
        (Duration::MAX, "2562047h47m16.854775807s"),
        (Duration::MIN, "-2562047h47m16.854775808s"),
    ] {
        assert_eq!(d.to_string(), want);
    }
}

#[test]
fn duration_round_matches_go() {
    let ns = Duration::from_nanos;
    let m = Duration::MILLISECOND;
    assert_eq!(ns(76_600_000).round(m), ns(77_000_000));
    assert_eq!(ns(76_400_000).round(m), ns(76_000_000));
    assert_eq!(ns(1_500_000).round(m), ns(2_000_000)); // halfway: away from zero
    assert_eq!(ns(-1_500_000).round(m), ns(-2_000_000));
    assert_eq!(ns(5).round(Duration::ZERO), ns(5));
    assert_eq!(Duration::MAX.round(Duration::HOUR), Duration::MAX);
    assert_eq!(Duration::MIN.round(Duration::HOUR), Duration::MIN);
}

#[test]
fn time_arithmetic() {
    assert_eq!(Time::utc(1970, 1, 1, 0, 0, 0, 0).unix_nanos(), 0);
    assert!(Time::utc(1, 1, 1, 0, 0, 0, 0).is_zero());
    assert_eq!(t0().unix_nanos(), 1_767_225_600 * 1_000_000_000);
    assert_eq!(
        Time::utc(2024, 3, 1, 0, 0, 0, 0).sub(Time::utc(2024, 2, 1, 0, 0, 0, 0)),
        29 * 24 * Duration::HOUR
    );
    assert_eq!(
        Time::utc(2025, 13, 1, 0, 0, 0, 0),
        Time::utc(2026, 1, 1, 0, 0, 0, 0)
    );
    // Sub saturates, as Go's does.
    assert_eq!(
        Time::utc(9999, 1, 1, 0, 0, 0, 0).sub(Time::ZERO),
        Duration::MAX
    );
    assert_eq!(
        Time::ZERO.sub(Time::utc(9999, 1, 1, 0, 0, 0, 0)),
        Duration::MIN
    );
    let c = MonotonicClock::new();
    let a = c.now();
    assert!(!c.now().before(a), "the monotonic clock ran backwards");
    assert_eq!(
        Duration::try_from(std::time::Duration::from_millis(3)),
        Ok(ms(3))
    );
    assert_eq!(ms(3).to_std(), Some(std::time::Duration::from_millis(3)));
    assert_eq!((-ms(3)).to_std(), None);
}
