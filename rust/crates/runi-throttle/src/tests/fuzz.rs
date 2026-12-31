// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Go's FuzzThrottle as a deterministic test: the fuzzer's seed corpus, run
//! exactly, then a fixed number of inputs drawn from a seeded generator in
//! place of the coverage-guided search (which needs `go test -fuzz`).

use super::backoff::{ref_backoff, ref_ceiling};
use super::*;

/// Decodes b as 4-byte records: a signed 16-bit time step in milliseconds,
/// then a byte for the size (−2 to 13) and key (0 to 15), and a byte for the
/// operation and the result to record.
fn fuzz_calls(b: &[u8]) -> Vec<Call> {
    let mut cs = Vec::new();
    let mut at = t0();
    let mut i = 0;
    while i + 4 <= b.len() && cs.len() < 128 {
        at = at.add(i64::from(i16::from_le_bytes([b[i], b[i + 1]])) * Duration::MILLISECOND);
        cs.push(Call {
            at,
            n: i64::from(b[i + 2] & 15) - 2,
            key: i64::from(b[i + 2] >> 4),
            op: i64::from(b[i + 3] & 3),
            ok: b[i + 3] & 4 != 0,
        });
        i += 4;
    }
    cs
}

fn calls(steps: &[i16]) -> Vec<u8> {
    let mut b = Vec::new();
    for (i, s) in steps.iter().enumerate() {
        b.extend_from_slice(&(*s as u16).to_le_bytes());
        b.push((i * 37) as u8);
        b.push((i * 11) as u8);
    }
    b
}

fn one(b: &[u8], rate: f64, small: u8, p: i64, q: i64, seed: u64) {
    let cs = fuzz_calls(b);
    let burst = i64::from(small);

    // Bucket.
    let bk = Bucket::new(rate, burst);
    let iv = (1e9 / rate).round();
    let valid = rate > 0.0
        && rate != f64::INFINITY
        && (1.0..9_223_372_036_854_775_808.0).contains(&iv)
        && burst >= 1
        && burst <= i64::MAX / iv as i64;
    assert_eq!(bk.is_ok(), valid, "Bucket::new({rate}, {burst})");
    if let Ok(mut bk) = bk {
        let mut rf = RefBucket::new(bk.interval().as_nanos(), burst);
        for (i, c) in cs.iter().enumerate() {
            assert_eq!(
                bk.allow_n(c.at, c.n),
                rf.allow(c.at, c.n),
                "bucket call {i}"
            );
            if c.op == 0 && burst <= 16 {
                assert_eq!(bk.tokens(c.at), rf.tokens(c.at), "bucket call {i}: tokens");
            }
        }
    }

    // Quota: limit from small, window p, origin offset q.
    let w = Duration::from_nanos(p);
    let origin = t0().add(Duration::from_nanos(q));
    let bg = Quota::new(burst, w, origin);
    assert_eq!(bg.is_ok(), burst >= 1 && p > 0, "Quota::new({burst}, {w})");
    if let Ok(mut bg) = bg {
        let mut rf = RefQuota::new(burst, p, origin);
        for (i, c) in cs.iter().enumerate() {
            assert_eq!(bg.allow_n(c.at, c.n), rf.allow(c.at, c.n), "quota call {i}");
        }
    }

    // Cooldown: period p, cap small mod 8.
    let max_keys = i64::from(small % 8) - 1;
    let cd = Cooldown::<i64>::new(w, max_keys);
    assert_eq!(
        cd.is_ok(),
        p > 0 && max_keys >= 0,
        "Cooldown::new({w}, {max_keys})"
    );
    if let Ok(mut cd) = cd {
        let mut rf = RefCooldown::new(w, max_keys);
        for (i, c) in cs.iter().enumerate() {
            assert_eq!(
                cd.allow(c.key, c.at),
                rf.allow(c.key, c.at).0,
                "cooldown call {i}"
            );
        }
    }

    // Breaker: threshold and probes from small, open duration q.
    let (th, probes) = (i64::from(small & 7) - 1, i64::from((small >> 3) & 7) - 1);
    let br = Breaker::new(th, Duration::from_nanos(q), probes);
    assert_eq!(
        br.is_ok(),
        th >= 1 && q >= 0 && probes >= 1,
        "Breaker::new({th}, {q}, {probes})"
    );
    if let Ok(mut br) = br {
        let mut rf = RefBreaker::new(th, Duration::from_nanos(q), probes);
        for (i, c) in cs.iter().enumerate() {
            if c.op == 3 {
                br.record(c.ok, c.at);
                rf.record(c.ok, c.at);
            } else {
                assert_eq!(br.allow(c.at), rf.allow(c.at), "breaker call {i}");
            }
            assert!(
                br.state == rf.state && br.transitions() == rf.changes,
                "breaker call {i}"
            );
        }
    }

    // Backoff: base p, cap q, jitter from small % 3. Go's predicate is
    // `j <= DecorrelatedJitter && p > 0 && q >= p`, written before NoJitter
    // (= 2) existed: NewBackoff accepts NoJitter with a source, so the Go
    // fuzzer fails on any input with small % 3 == 2 and 0 < p <= q (none of
    // its seeds has one). The predicate here is the documented rule, and the
    // no-jitter schedule is checked against its own formula instead of
    // Brooker's.
    let j = Jitter::try_from(small % 3).expect("small % 3 is a mode");
    let bo = Backoff::new(
        j,
        Duration::from_nanos(p),
        Duration::from_nanos(q),
        Some(Pcg::new(seed, 1)),
    );
    assert_eq!(bo.is_ok(), p > 0 && q >= p, "Backoff::new({j}, {p}, {q})");
    if let Ok(mut bo) = bo {
        if j == Jitter::None {
            for n in 0..70 {
                assert_eq!(
                    bo.next().as_nanos(),
                    ref_ceiling(p, q, n),
                    "backoff none attempt {n}"
                );
            }
            return;
        }
        let want = ref_backoff(j, p, q, Pcg::new(seed, 1), 70);
        for (n, &w) in want.iter().enumerate() {
            let d = bo.next().as_nanos();
            let (lo, hi) = if j == Jitter::Decorrelated {
                (p, q)
            } else {
                (0, ref_ceiling(p, q, n))
            };
            assert!(
                d == w && d >= lo && d <= hi,
                "backoff {j} attempt {n}: {d}, want {w} in [{lo}, {hi}]"
            );
        }
    }
}

// ports fuzz_test.go: FuzzThrottle (seed corpus + 300 generated inputs)
#[test]
fn fuzz_throttle() {
    one(
        &calls(&[1000, 0, 0, -500, 250, 3000, -3000, 1]),
        1.0,
        3,
        1_000_000_000,
        10_000_000_000,
        1,
    );
    one(
        &calls(&[1, 1, 1, 1, -1, 32767, -32768, 0]),
        3.0,
        1,
        1,
        i64::MAX,
        2,
    );
    one(&calls(&[0, 0, 0, 0]), 2e9, 255, 0, 0, 3);
    one(&calls(&[500, 500, -1, 500]), 1e-9, 9, -1, 5, 4);
    one(&calls(&[]), f64::NAN, 0, i64::MAX, i64::MAX, 5);

    let mut r = Rng::new(0xf022, 0x7e57);
    let rates = [
        0.25,
        1.0,
        3.0,
        7.5,
        2e9,
        3e9,
        1e-9,
        1e-11,
        0.0,
        -1.0,
        f64::NAN,
        f64::INFINITY,
    ];
    let spans = [
        0,
        -1,
        1,
        250_000_000,
        1_000_000_000,
        3_000_000_000,
        i64::MAX,
        i64::MIN,
    ];
    for _ in 0..300 {
        let len = r.int_n(160) as usize;
        let b: Vec<u8> = (0..len).map(|_| r.uint64() as u8).collect();
        let rate = rates[r.int_n(rates.len() as i64) as usize];
        let small = r.uint64() as u8 % 24;
        let pick = |r: &mut Rng| {
            if r.int_n(2) == 0 {
                spans[r.int_n(spans.len() as i64) as usize]
            } else {
                r.int_n(10_000_000_000) - 1_000_000_000
            }
        };
        let (p, q) = (pick(&mut r), pick(&mut r));
        one(&b, rate, small, p, q, r.uint64());
    }
}
