// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use std::collections::HashMap;

use super::*;

// ports claims_test.go: TestBucketEnvelope
// Over any stretch of time of length t, at most burst + ⌊t·rate⌋ tokens are
// taken; checking every pair of allowed requests checks every stretch.
#[test]
fn bucket_envelope() {
    let mut r = Rng::new(11, 12);
    for trial in 0..300 {
        let mut b = must_bucket([0.5, 1.0, 3.0, 7.0][trial % 4], 1 + r.int_n(6));
        let t = b.interval().as_nanos();
        let mut log: Vec<(Time, i64)> = Vec::new();
        for c in random_calls(&mut r, 300) {
            if b.allow_n(c.at, c.n) && c.n > 0 {
                log.push((b.c.last, c.n));
            }
        }
        for i in 0..log.len() {
            let mut sum = 0;
            for j in i..log.len() {
                sum += log[j].1;
                let bound = b.burst() + log[j].0.sub(log[i].0).as_nanos() / t;
                assert!(sum <= bound, "trial {trial}: {sum} tokens, bound {bound}");
            }
        }
        assert!(!log.is_empty(), "trial {trial} allowed nothing");
    }
}

// ports claims_test.go: TestBucketEnvelopeTight
#[test]
fn bucket_envelope_tight() {
    let mut b = must_bucket(3.0, 4);
    let mut n = 0;
    for i in 0..31 {
        let at = t0().add(i * b.interval());
        while b.allow(at) {
            n += 1;
        }
    }
    assert_eq!(n, 4 + 30, "tokens in 30 intervals");
}

// ports claims_test.go: TestQuotaPerWindow
#[test]
fn quota_per_window() {
    let mut r = Rng::new(13, 14);
    for trial in 0..300 {
        let limit = 1 + r.int_n(5);
        let w = (1 + r.int_n(6)) * ms(750);
        let origin = t0().add(ms(r.int_n(3000)));
        let mut b = must_quota(limit, w, origin);
        let mut used: HashMap<i64, i64> = HashMap::new();
        for c in random_calls(&mut r, 300) {
            if b.allow_n(c.at, c.n) && c.n > 0 {
                let k = b.index(b.c.last);
                let u = used.entry(k).or_insert(0);
                *u += c.n;
                assert!(
                    *u <= limit,
                    "trial {trial}: {u} actions in window {k}, limit {limit}"
                );
            }
        }
    }
    let mut b = must_quota(3, Duration::MINUTE, t0());
    assert!(
        b.allow_n(ts(59.999), 3) && b.allow_n(ts(60.0), 3),
        "the boundary: 2·limit within 1 ms"
    );
}

// ports claims_test.go: TestCooldownIsBucketOfOne
#[test]
fn cooldown_is_bucket_of_one() {
    let mut r = Rng::new(15, 16);
    for trial in 0..200 {
        let period = (1 + r.int_n(8)) * ms(500);
        let mut cd = must_cooldown(period, 0);
        let mut buckets: HashMap<i64, Bucket> = HashMap::new();
        let mut clk = Latest::default();
        for (i, c) in random_calls(&mut r, 300).into_iter().enumerate() {
            let now = clk.at(c.at);
            let b = buckets
                .entry(c.key)
                .or_insert_with(|| must_bucket(1e9 / period.as_nanos() as f64, 1));
            assert_eq!(
                cd.allow(c.key, c.at),
                b.allow(now),
                "trial {trial} call {i}"
            );
        }
    }
}

// ports claims_test.go: TestLateIsLatest
// A twin given max(time so far) in place of each time must agree on every
// answer and every state; only late differs.
#[test]
fn late_is_latest() {
    let mut r = Rng::new(17, 18);
    for trial in 0..100 {
        let cs = random_calls(&mut r, 300);
        let mut clk = Latest::default();
        let mono: Vec<Time> = cs.iter().map(|c| clk.at(c.at)).collect();
        assert!(clk.late > 0, "no late calls drawn");

        let (mut b1, mut b2) = (must_bucket(2.0, 3), must_bucket(2.0, 3));
        let (mut g1, mut g2) = (must_quota(2, secs(3), t0()), must_quota(2, secs(3), t0()));
        let (mut c1, mut c2) = (must_cooldown(secs(2), 3), must_cooldown(secs(2), 3));
        let (mut k1, mut k2) = (must_breaker(2, secs(2), 1), must_breaker(2, secs(2), 1));
        for (i, c) in cs.iter().enumerate() {
            let m = mono[i];
            let mut same = b1.tokens(c.at) == b2.tokens(m)
                && b1.next(c.at) == b2.next(m)
                && g1.remaining(c.at) == g2.remaining(m)
                && g1.window_end(c.at) == g2.window_end(m)
                && c1.next(&c.key, c.at) == c2.next(&c.key, m)
                && b1.allow_n(c.at, c.n) == b2.allow_n(m, c.n)
                && g1.allow_n(c.at, c.n) == g2.allow_n(m, c.n)
                && c1.allow(c.key, c.at) == c2.allow(c.key, m);
            if c.op < 2 {
                same = same && k1.allow(c.at) == k2.allow(m);
            } else {
                k1.record(c.ok, c.at);
                k2.record(c.ok, m);
            }
            assert!(
                same && k1.state(c.at) == k2.state(m),
                "trial {trial} call {i}: a late time was not treated as the latest"
            );
        }
        assert!(
            b1.late() == clk.late
                && g1.late() == clk.late
                && c1.late() == clk.late
                && k1.late() == 2 * clk.late,
            "trial {trial}: late {} {} {} {}, want {} (breaker: twice, for state)",
            b1.late(),
            g1.late(),
            c1.late(),
            k1.late(),
            clk.late
        );
        b1.c.late = 0;
        g1.c.late = 0;
        k1.c.late = 0;
        assert!(
            b1 == b2
                && g1 == g2
                && k1 == k2
                && c1.allowed() == c2.allowed()
                && c1.len() == c2.len(),
            "trial {trial}: states differ"
        );
    }
}

// ports claims_test.go: TestQueriesChangeNothing
#[test]
fn queries_change_nothing() {
    let mut r = Rng::new(19, 20);
    let mut b = must_bucket(1.0, 3);
    let mut g = must_quota(2, Duration::SECOND, t0());
    let mut cd = must_cooldown(Duration::SECOND, 2);
    for c in random_calls(&mut r, 500) {
        b.allow_n(c.at, c.n);
        g.allow_n(c.at, c.n);
        cd.allow(c.key, c.at);
        let q = c.at.add((r.int_n(9) - 4) * Duration::SECOND);
        let (bb, gg, n, last, ll) = (b, g, cd.len(), cd.c, cd.allowed + cd.denied);
        b.tokens(q);
        b.next(q);
        b.next_n(q, c.n);
        g.remaining(q);
        g.window_end(q);
        cd.next(&c.key, q);
        assert!(
            b == bb && g == gg && cd.len() == n && cd.c == last && cd.allowed + cd.denied == ll,
            "a query changed its value"
        );
    }
}
