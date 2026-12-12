// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::*;

fn none() -> Backoff<Pcg> {
    Backoff::new(Jitter::None, Duration::SECOND, Duration::MINUTE, None).expect("no-jitter backoff")
}

// ports nojitter_test.go: TestNoJitterIsExactlyExponential
#[test]
fn no_jitter_is_exactly_exponential() {
    let mut b = none();
    let want = [1, 2, 4, 8, 16, 32, 60, 60].map(secs); // capped, and stays capped
    for (i, w) in want.into_iter().enumerate() {
        assert_eq!(b.next(), w, "delay {i}");
    }
}

// ports nojitter_test.go: TestNoJitterNeedsNoSource
#[test]
fn no_jitter_needs_no_source() {
    none();
    assert!(Backoff::<Pcg>::new(Jitter::Full, Duration::SECOND, Duration::MINUTE, None).is_err());
    assert!(
        Backoff::<Pcg>::new(
            Jitter::Decorrelated,
            Duration::SECOND,
            Duration::MINUTE,
            None
        )
        .is_err()
    );
}

// ports nojitter_test.go: TestNoJitterResets
#[test]
fn no_jitter_resets() {
    let mut b = none();
    b.next();
    b.next();
    b.reset();
    assert_eq!(b.next(), Duration::SECOND);
}

// ports nojitter_test.go: TestAJitterPastTheLastModeIsRefused
// The enum cannot hold NoJitter+1; the conversion from its discriminant is
// where a past-the-end mode would enter, and it refuses one.
#[test]
fn a_jitter_past_the_last_mode_is_refused() {
    assert!(Jitter::try_from(3u8).is_err());
    assert_eq!(Jitter::try_from(2u8), Ok(Jitter::None));
}

// ports nojitter_test.go: TestTheExistingJitterValuesDidNotMove
#[test]
fn the_existing_jitter_values_did_not_move() {
    assert_eq!(
        (
            Jitter::Full as u8,
            Jitter::Decorrelated as u8,
            Jitter::None as u8
        ),
        (0, 1, 2)
    );
}
