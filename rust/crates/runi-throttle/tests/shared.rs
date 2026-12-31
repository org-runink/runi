// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The shared types have no Go counterpart. On one thread each must make the
//! plain type's decisions; across threads the bucket must keep its envelope
//! and the cooldown its cap.

use runi_throttle::*;

fn t0() -> Time {
    Time::utc(2026, 1, 1, 0, 0, 0, 0)
}

/// splitmix64, for the call stream.
struct Mix(u64);
impl Mix {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn int_n(&mut self, n: i64) -> i64 {
        (self.next() % n as u64) as i64
    }
}

fn calls(m: &mut Mix, n: usize) -> Vec<(Time, i64, i64, bool)> {
    let mut at = t0();
    (0..n)
        .map(|_| {
            at = at.add((m.int_n(29) - 8) * 250 * Duration::MILLISECOND);
            (at, m.int_n(8) - 1, m.int_n(8), m.int_n(3) != 0)
        })
        .collect()
}

#[test]
fn shared_bucket_matches_bucket_on_one_thread() {
    let mut m = Mix(1);
    for trial in 0..200 {
        let rate = [0.25, 0.5, 1.0, 2.0, 3.0][trial % 5];
        let burst = 1 + m.int_n(5);
        let mut b = Bucket::new(rate, burst).expect("bucket");
        let s = SharedBucket::new(rate, burst).expect("shared");
        for (i, &(at, n, _, _)) in calls(&mut m, 200).iter().enumerate() {
            assert_eq!(s.tokens(at), b.tokens(at), "trial {trial} call {i}: tokens");
            assert_eq!(
                s.next_n(at, n),
                b.next_n(at, n),
                "trial {trial} call {i}: next_n"
            );
            assert_eq!(s.allow_n(at, n), b.allow_n(at, n), "trial {trial} call {i}");
        }
        assert_eq!(
            (s.allowed(), s.denied(), s.late()),
            (b.allowed(), b.denied(), b.late())
        );
    }
}

#[test]
fn shared_breaker_matches_breaker_on_one_thread() {
    let mut m = Mix(2);
    for trial in 0..200 {
        let (th, open, probes) = (
            1 + m.int_n(4),
            m.int_n(12) * 250 * Duration::MILLISECOND,
            1 + m.int_n(3),
        );
        let mut b = Breaker::new(th, open, probes).expect("breaker");
        let s = SharedBreaker::new(th, open, probes).expect("shared");
        for (i, &(at, _, op, ok)) in calls(&mut m, 300).iter().enumerate() {
            match op % 4 {
                0 | 1 => assert_eq!(s.allow(at), b.allow(at), "trial {trial} call {i}"),
                2 => {
                    s.record(ok, at);
                    b.record(ok, at);
                }
                _ => assert_eq!(s.state(at), b.state(at), "trial {trial} call {i}"),
            }
            assert_eq!(s.state(at), b.state(at), "trial {trial} call {i}");
            assert_eq!(
                (s.transitions(), s.since(), s.failures()),
                (b.transitions(), b.since(), b.failures())
            );
        }
    }
}

#[test]
fn shared_cooldown_matches_cooldown_without_a_cap() {
    let mut m = Mix(3);
    for trial in 0..100 {
        let period = (1 + m.int_n(12)) * 250 * Duration::MILLISECOND;
        let mut c = Cooldown::<i64>::new(period, 0).expect("cooldown");
        let s = SharedCooldown::<i64>::new(period, 0, 4).expect("shared");
        for (i, &(at, _, key, _)) in calls(&mut m, 300).iter().enumerate() {
            assert_eq!(s.allow(key, at), c.allow(key, at), "trial {trial} call {i}");
        }
        assert_eq!(
            (s.allowed(), s.denied(), s.late()),
            (c.allowed(), c.denied(), c.late())
        );
    }
}

#[test]
fn shared_quota_matches_quota() {
    let mut m = Mix(4);
    let mut q = Quota::new(3, 2 * Duration::SECOND, t0()).expect("quota");
    let s = SharedQuota::new(3, 2 * Duration::SECOND, t0()).expect("shared");
    for (at, n, _, _) in calls(&mut m, 2000) {
        assert_eq!(s.remaining(at), q.remaining(at));
        assert_eq!(s.allow_n(at, n), q.allow_n(at, n));
    }
    assert_eq!(s.snapshot(), q);
}

/// Every thread asks the same bucket at the same fixed times. The bucket's
/// envelope bounds the total: burst + ⌊elapsed / interval⌋, however the
/// threads interleave — and the test can fail: a bucket that admitted every
/// call would exceed it by far.
#[test]
fn shared_bucket_keeps_its_envelope_across_threads() {
    let threads = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .max(4);
    let b = SharedBucket::new(100.0, 5).expect("bucket"); // one per 10 ms
    let steps = 2000i64; // 1 ms apart: 2 s, so at most 5 + 199 tokens
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                for i in 0..steps {
                    b.allow(t0().add(i * Duration::MILLISECOND));
                }
            });
        }
    });
    let bound = 5 + (steps - 1) / 10;
    assert!(
        b.allowed() <= bound,
        "{} allowed, bound {bound}",
        b.allowed()
    );
    assert!(
        b.allowed() >= bound / 2,
        "{} allowed: the bucket starved",
        b.allowed()
    );
    assert_eq!(b.allowed() + b.denied(), threads as i64 * steps);
}

#[test]
fn shared_cooldown_keeps_its_cap_across_threads() {
    let cd = SharedCooldown::<u64>::new(Duration::HOUR, 10, 8).expect("cooldown");
    std::thread::scope(|s| {
        for t in 0..8u64 {
            let cd = &cd;
            s.spawn(move || {
                for k in 0..100 {
                    cd.allow(t * 1000 + k, t0());
                }
            });
        }
    });
    assert_eq!(cd.len(), 10);
    assert_eq!(cd.allowed(), 10);
    assert_eq!(cd.full(), 790);
}

#[test]
fn shared_types_are_send_and_sync() {
    fn check<T: Send + Sync>() {}
    check::<SharedBucket>();
    check::<SharedBreaker>();
    check::<SharedQuota>();
    check::<SharedCooldown<String>>();
    check::<Bucket>();
    check::<Breaker>();
    check::<Quota>();
    check::<Cooldown<String>>();
    check::<Backoff<Pcg>>();
}

/// The lock-free closed and open paths against the plain breaker: streams
/// that are mostly failures (so counts climb and thresholds are crossed),
/// mostly successes, and mixed, each over long open periods, with the clock
/// stepping back now and then.
#[test]
fn shared_breaker_lock_free_paths_match_breaker_on_one_thread() {
    let mut m = Mix(21);
    for trial in 0..600 {
        let th = 1 + m.int_n(6);
        let open = m.int_n(40) * 250 * Duration::MILLISECOND;
        let probes = 1 + m.int_n(3);
        let fail_in = [1, 3, 5, 9][trial % 4]; // 1 in `fail_in` calls fails
        let mut b = Breaker::new(th, open, probes).expect("breaker");
        let s = SharedBreaker::new(th, open, probes).expect("shared");
        let mut at = t0();
        for i in 0..400 {
            let step = m.int_n(9) - 1; // mostly forward, sometimes back
            at = at.add(step * 250 * Duration::MILLISECOND);
            let ok = m.int_n(fail_in) != 0;
            match m.int_n(5) {
                0 | 1 => assert_eq!(s.allow(at), b.allow(at), "trial {trial} call {i}"),
                2 | 3 => {
                    s.record(ok, at);
                    b.record(ok, at);
                }
                _ => assert_eq!(s.state(at), b.state(at), "trial {trial} call {i}"),
            }
            assert_eq!(
                (s.transitions(), s.since(), s.failures(), s.open_until()),
                (b.transitions(), b.since(), b.failures(), b.open_until()),
                "trial {trial} call {i}"
            );
            assert_eq!(s.late(), b.late(), "trial {trial} call {i}");
            if i == 250 && trial % 7 == 0 {
                s.reset();
                b.reset();
            }
        }
    }
}

/// Many threads recording at one instant: with threshold n, exactly the
/// failures counted in a row open it, and a closed breaker admits everyone.
#[test]
fn shared_breaker_counts_failures_exactly_across_threads() {
    let threads = 8;
    let per = 1000;
    // Never reaches the threshold: every thread fails 2 in a row then succeeds
    // is not decidable across threads, so use only failures below it.
    let s = SharedBreaker::new(threads * per + 1, Duration::HOUR, 1).expect("breaker");
    std::thread::scope(|sc| {
        for _ in 0..threads {
            sc.spawn(|| {
                for _ in 0..per {
                    assert!(s.allow(t0()));
                    s.record(false, t0());
                }
            });
        }
    });
    assert_eq!(s.failures(), threads * per);
    assert_eq!(s.state(t0()), State::Closed);
    s.record(false, t0()); // the one that reaches the threshold
    assert_eq!(s.state(t0()), State::Open);
    assert_eq!(s.transitions(), 1);
    assert!(!s.allow(t0()));
    assert!(s.allow(t0().add(Duration::HOUR))); // half-open probe
}
