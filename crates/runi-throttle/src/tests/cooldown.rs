// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::*;

// ports cooldown_test.go: TestNewCooldownInvalid
#[test]
fn new_cooldown_invalid() {
    for (p, max) in [
        (Duration::ZERO, 0),
        (-Duration::SECOND, 0),
        (Duration::SECOND, -1),
    ] {
        assert!(
            Cooldown::<String>::new(p, max).is_err(),
            "Cooldown::new({p}, {max}) accepted"
        );
    }
}

// ports cooldown_test.go: TestCooldownScript
// Exactly once per period per key, the period measured from the last allowed
// action; a refused action does not restart it.
#[test]
fn cooldown_script() {
    let mut cd = Cooldown::<&str>::new(10 * Duration::SECOND, 0).expect("cooldown");
    assert_eq!(cd.period(), 10 * Duration::SECOND);
    assert!(
        cd.allow("a", ts(0.0)) && cd.allow("b", ts(1.0)) && !cd.allow("a", ts(5.0)),
        "first actions"
    );
    assert_eq!(cd.next(&"a", ts(5.0)), ts(10.0));
    assert_eq!(
        cd.next(&"z", ts(5.0)),
        ts(5.0),
        "next of an unknown key is now"
    );
    assert!(
        !cd.allow("a", ts(10.0).add(-Duration::NANOSECOND)) && cd.allow("a", ts(10.0)),
        "the period is not exact"
    );
    assert_eq!(cd.len(), 2);
    // b's period ended at 11 s; it is still tracked until a call drops it,
    // and next says it is free.
    assert_eq!(cd.next(&"b", ts(12.0)), ts(12.0));
    let n = cd.sweep(ts(12.0));
    assert!(
        n == 1 && cd.len() == 1,
        "sweep removed {n}, len {}",
        cd.len()
    );
    assert_eq!(cd.sweep(ts(19.0)), 0, "sweep removed live keys");
    assert_eq!(
        (cd.allowed(), cd.denied(), cd.full(), cd.late()),
        (3, 2, 0, 0)
    );
    cd.reset();
    assert!(
        cd.is_empty()
            && cd.allowed() == 0
            && cd.denied() == 0
            && cd.allow("a", ts(0.0))
            && cd.period() == 10 * Duration::SECOND,
        "reset"
    );
}

// ports cooldown_test.go: TestCooldownCap
// When the table is full of live keys a new key is refused, counted in full,
// and no live key is evicted; next names the time the oldest frees a place.
#[test]
fn cooldown_cap() {
    let mut cd = must_cooldown(10 * Duration::SECOND, 2);
    assert!(
        cd.allow(1, ts(0.0)) && cd.allow(2, ts(3.0)),
        "first two keys"
    );
    assert!(
        !cd.allow(3, ts(4.0)) && cd.full() == 1 && cd.denied() == 1,
        "a third key was admitted over the cap"
    );
    assert_eq!(cd.next(&3, ts(4.0)), ts(10.0));
    assert!(
        !cd.allow(1, ts(5.0)) && cd.full() == 1,
        "a live key was refused for the cap, or allowed"
    );
    // Key 1's period has ended but not been swept: the table is still full,
    // and next says a place is free now.
    assert_eq!(cd.next(&3, ts(11.0)), ts(11.0));
    assert!(
        cd.allow(3, ts(11.0)) && !cd.allow(4, ts(11.0)) && cd.full() == 2,
        "the expired key's place"
    );
    assert_eq!(cd.len(), 2, "len over the cap");
}

// ports cooldown_test.go: TestCooldownGrowth
// The ring that holds the keys grows while it wraps, keeps its order, and
// with a cap never grows past it.
#[test]
fn cooldown_growth() {
    let mut cd = must_cooldown(10 * Duration::SECOND, 0);
    for k in 0..6 {
        cd.allow(k, ts(0.0));
    }
    for k in 6..25 {
        let at = if k >= 14 { ts(12.0) } else { ts(10.0) };
        assert!(cd.allow(k, at), "key {k}");
    }
    assert_eq!((cd.len(), cd.queue.len()), (19, 32));
    for k in 6..25 {
        assert!(!cd.allow(k, ts(14.0)), "key {k} allowed twice");
    }
    assert_eq!(cd.sweep(ts(20.0)), 8, "the 8 keys from 10 s");
    let n = cd.sweep(ts(22.0));
    assert!(
        n == 11 && cd.is_empty(),
        "sweep at 22 s removed {n}, len {}",
        cd.len()
    );

    let mut capped = must_cooldown(Duration::SECOND, 5);
    for k in 0..9 {
        capped.allow(k, ts(0.0));
    }
    assert_eq!((capped.queue.len(), capped.len(), capped.full()), (5, 5, 4));
}

// ports cooldown_test.go: TestCooldownReleases
// Expired keys are dropped and their slots emptied, so the table does not
// keep keys (and what they own) alive. Rust's analogue of Go's pointer key is
// an Rc whose strong count shows whether the table still holds it.
#[test]
fn cooldown_releases() {
    let p = std::rc::Rc::new(5);
    let mut cd = Cooldown::new(Duration::SECOND, 0).expect("cooldown");
    cd.allow(std::rc::Rc::clone(&p), ts(0.0));
    assert!(
        std::rc::Rc::strong_count(&p) > 1,
        "control: the table holds the key"
    );
    cd.sweep(ts(1.0));
    assert!(
        cd.queue.iter().all(Option::is_none),
        "an expired slot still holds its key"
    );
    assert_eq!(cd.map_len(), 0, "an expired key is still in the map");
    assert_eq!(std::rc::Rc::strong_count(&p), 1, "the key is kept alive");
}

// ports cooldown_test.go: TestCooldownZeroValuePanics
// Go's zero Cooldown has no table and panics on Allow. A Rust Cooldown has
// no zero value (no Default, no public fields): the only way to get one is
// `Cooldown::new`, so the unusable state cannot be built. What remains to
// check is that the constructor's refusal is a value, not a half-built table.
#[test]
fn cooldown_zero_value_is_unconstructible() {
    let r = Cooldown::<String>::new(Duration::ZERO, 0);
    assert!(matches!(r, Err(ref e) if e.parameter() == "period"));
}
