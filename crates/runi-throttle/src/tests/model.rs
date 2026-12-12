// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::*;

// ports model_test.go: TestBucketModel
#[test]
fn bucket_model() {
    let mut r = Rng::new(1, 2);
    for trial in 0..400 {
        let rate = [0.25, 0.5, 1.0, 2.0, 3.0, 0.3][trial % 6];
        let burst = 1 + r.int_n(5);
        let mut b = must_bucket(rate, burst);
        let mut rf = RefBucket::new(b.interval().as_nanos(), burst);
        let (mut allowed, mut denied) = (0, 0);
        for (i, c) in random_calls(&mut r, 200).into_iter().enumerate() {
            if c.op == 0 {
                assert_eq!(
                    b.tokens(c.at),
                    rf.tokens(c.at),
                    "trial {trial} call {i}: tokens"
                );
                let next = b.next(c.at);
                assert!(
                    rf.clone().allow(next, 1),
                    "trial {trial} call {i}: not allowed at next"
                );
                let now = rf.clk.now(c.at);
                assert!(
                    !next.before(now),
                    "trial {trial} call {i}: next before the effective time"
                );
                if next.after(now) {
                    assert!(
                        !rf.clone().allow(next.add(-Duration::NANOSECOND), 1),
                        "trial {trial} call {i}: allowed 1 ns before next"
                    );
                }
            }
            let (got, want) = (b.allow_n(c.at, c.n), rf.allow(c.at, c.n));
            assert_eq!(got, want, "trial {trial} call {i} (n={})", c.n);
            if c.n > 0 && got {
                allowed += 1;
            } else if c.n > 0 {
                denied += 1;
            }
        }
        assert_eq!(
            (b.allowed(), b.denied(), b.late()),
            (allowed, denied, rf.clk.late),
            "trial {trial}"
        );
    }
}

// ports model_test.go: TestQuotaModel
#[test]
fn quota_model() {
    let mut r = Rng::new(3, 4);
    for trial in 0..400 {
        let limit = 1 + r.int_n(6);
        let w = (1 + r.int_n(8)) * ms(500);
        let origin = t0().add(ms(r.int_n(4001) - 2000));
        let mut b = must_quota(limit, w, origin);
        let mut rf = RefQuota::new(limit, w.as_nanos(), origin);
        for (i, c) in random_calls(&mut r, 200).into_iter().enumerate() {
            if c.op == 0 {
                let now = rf.clk.now(c.at);
                let k = rf.window(now);
                assert_eq!(
                    b.remaining(c.at),
                    limit - rf.used.get(&k).copied().unwrap_or(0),
                    "trial {trial} call {i}"
                );
                assert_eq!(
                    b.window_end(c.at),
                    origin.add((k + 1) * w),
                    "trial {trial} call {i}: window_end"
                );
            }
            assert_eq!(
                b.allow_n(c.at, c.n),
                rf.allow(c.at, c.n),
                "trial {trial} call {i}: allow_n({})",
                c.n
            );
        }
        assert_eq!(b.late(), rf.clk.late, "trial {trial}");
    }
}

// ports model_test.go: TestCooldownModel
#[test]
fn cooldown_model() {
    let mut r = Rng::new(5, 6);
    for trial in 0..400 {
        let period = (1 + r.int_n(12)) * ms(250);
        let max_keys = r.int_n(6);
        let mut cd = must_cooldown(period, max_keys);
        let mut rf = RefCooldown::new(period, max_keys);
        let mut full = 0;
        for (i, c) in random_calls(&mut r, 300).into_iter().enumerate() {
            match c.op {
                0 => {
                    // next is a time the reference would allow the key, and
                    // one nanosecond earlier it would not, unless next is now.
                    let next = cd.next(&c.key, c.at);
                    assert!(
                        rf.dry(c.key, next).0,
                        "trial {trial} call {i}: key {} refused at next",
                        c.key
                    );
                    if next.after(rf.clk.now(c.at)) {
                        assert!(
                            !rf.dry(c.key, next.add(-Duration::NANOSECOND)).0,
                            "trial {trial} call {i}: allowed before next"
                        );
                    }
                }
                1 => {
                    cd.sweep(c.at);
                    rf.clk.at(c.at);
                    continue;
                }
                _ => {}
            }
            let got = cd.allow(c.key, c.at);
            let (want, want_full) = rf.allow(c.key, c.at);
            if want_full {
                full += 1;
            }
            assert!(
                got == want && cd.full() == full,
                "trial {trial} call {i} (key {}): {got} full {}, want {want} full {full}",
                c.key,
                cd.full()
            );
            assert!(
                max_keys == 0 || cd.len() as i64 <= max_keys,
                "trial {trial}: len over the cap"
            );
        }
        assert_eq!(cd.late(), rf.clk.late, "trial {trial}");
    }
}

// ports model_test.go: TestBreakerModel
#[test]
fn breaker_model() {
    let mut r = Rng::new(7, 8);
    for trial in 0..400 {
        let threshold = 1 + r.int_n(4);
        let open_for = r.int_n(12) * ms(250);
        let probes = 1 + r.int_n(3);
        let mut b = must_breaker(threshold, open_for, probes);
        let mut rf = RefBreaker::new(threshold, open_for, probes);
        for (i, c) in random_calls(&mut r, 300).into_iter().enumerate() {
            match c.op {
                0 | 1 => assert_eq!(
                    b.allow(c.at),
                    rf.allow(c.at),
                    "trial {trial} call {i}: allow (state {})",
                    rf.state
                ),
                2 => {
                    b.record(c.ok, c.at);
                    rf.record(c.ok, c.at);
                }
                _ => {
                    rf.tick(c.at);
                    assert_eq!(b.state(c.at), rf.state, "trial {trial} call {i}: state");
                }
            }
            assert!(
                b.state == rf.state
                    && b.transitions() == rf.changes
                    && b.since() == rf.entered
                    && b.failures() == rf.fails,
                "trial {trial} call {i}: state {}/{} fails {}, want {}/{} fails {}",
                b.state,
                b.transitions(),
                b.failures(),
                rf.state,
                rf.changes,
                rf.fails
            );
        }
        assert_eq!(b.late(), rf.clk.late, "trial {trial}");
    }
}
