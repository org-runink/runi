// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Go's example_test.go: each example's printed output, held exactly.

use std::fmt::Write;

use runi_throttle::*;

fn start() -> Time {
    Time::utc(2026, 1, 1, 0, 0, 0, 0)
}

fn hhmm(t: Time) -> String {
    let mins = (t.unix_nanos() / 60_000_000_000).rem_euclid(1440);
    format!("{:02}:{:02}", mins / 60, mins % 60)
}

// ports example_test.go: Example
#[test]
fn example() {
    let mut out = String::new();
    let mut each = Cooldown::<&str>::new(10 * Duration::SECOND, 1000).expect("cooldown");
    let mut all = Quota::new(3, Duration::MINUTE, start()).expect("quota");
    let mut held = 0;
    for s in (0..80).step_by(2) {
        let at = start().add(s * Duration::SECOND);
        if all.remaining(at) == 0 {
            held += 1;
            continue;
        }
        if each.allow("db", at) && all.allow(at) {
            writeln!(out, "t={s:2}s restart db").unwrap();
        }
    }
    writeln!(
        out,
        "refused by cooldown: {} held by quota: {held}",
        each.denied()
    )
    .unwrap();
    assert_eq!(
        out,
        "t= 0s restart db\nt=10s restart db\nt=20s restart db\nt=60s restart db\nt=70s restart db\nrefused by cooldown: 16 held by quota: 19\n"
    );
}

// ports example_test.go: ExampleBucket
#[test]
fn example_bucket() {
    let mut out = String::new();
    let mut b = Bucket::new(0.5, 3).expect("bucket");
    for i in 0..5 {
        writeln!(out, "request {i}: {}", b.allow(start())).unwrap();
    }
    writeln!(out, "next token at {}", b.next(start()).sub(start())).unwrap();
    writeln!(
        out,
        "tokens after 5 s: {}",
        b.tokens(start().add(5 * Duration::SECOND))
    )
    .unwrap();
    assert_eq!(
        out,
        "request 0: true\nrequest 1: true\nrequest 2: true\nrequest 3: false\nrequest 4: false\nnext token at 2s\ntokens after 5 s: 2\n"
    );
}

// ports example_test.go: ExampleQuota
#[test]
fn example_quota() {
    let mut out = String::new();
    let mut b = Quota::new(2, Duration::HOUR, start()).expect("quota");
    for m in [5, 20, 40, 59, 61] {
        let at = start().add(m * Duration::MINUTE);
        let ok = b.allow(at);
        writeln!(
            out,
            "{:02}:{:02} {:<5} remaining {} until {}",
            m / 60,
            m % 60,
            ok,
            b.remaining(at),
            hhmm(b.window_end(at))
        )
        .unwrap();
    }
    assert_eq!(
        out,
        "00:05 true  remaining 1 until 01:00\n00:20 true  remaining 0 until 01:00\n00:40 false remaining 0 until 01:00\n00:59 false remaining 0 until 01:00\n01:01 true  remaining 1 until 02:00\n"
    );
}

// ports example_test.go: ExampleCooldown
#[test]
fn example_cooldown() {
    let mut out = String::new();
    let mut cd = Cooldown::<&str>::new(5 * Duration::MINUTE, 0).expect("cooldown");
    let at = |m: i64| start().add(m * Duration::MINUTE);
    let (a, b, c) = (
        cd.allow("node-a", at(0)),
        cd.allow("node-b", at(1)),
        cd.allow("node-a", at(3)),
    );
    writeln!(out, "{a} {b} {c}").unwrap();
    writeln!(
        out,
        "node-a next at {}",
        cd.next(&"node-a", at(3)).sub(start())
    )
    .unwrap();
    let a = cd.allow("node-a", at(5));
    writeln!(out, "{a} tracked: {}", cd.len()).unwrap();
    let f = cd.sweep(at(10));
    writeln!(out, "forgotten at 10m: {f} tracked: {}", cd.len()).unwrap();
    assert_eq!(
        out,
        "true true false\nnode-a next at 5m0s\ntrue tracked: 2\nforgotten at 10m: 2 tracked: 0\n"
    );
}

// ports example_test.go: ExampleBackoff
// The delays come from Pcg::new(1, 2), Go's rand.NewPCG(1, 2), so they are
// Go's to the nanosecond.
#[test]
fn example_backoff() {
    let mut out = String::new();
    let mut b = Backoff::new(
        Jitter::Full,
        100 * Duration::MILLISECOND,
        2 * Duration::SECOND,
        Some(Pcg::new(1, 2)),
    )
    .expect("backoff");
    for _ in 0..6 {
        let ceil = b.ceiling();
        let n = b.attempt();
        writeln!(
            out,
            "attempt {n}: wait {} (at most {ceil})",
            b.next().round(Duration::MILLISECOND)
        )
        .unwrap();
    }
    assert_eq!(
        out,
        "attempt 0: wait 77ms (at most 100ms)\nattempt 1: wait 123ms (at most 200ms)\nattempt 2: wait 314ms (at most 400ms)\nattempt 3: wait 637ms (at most 800ms)\nattempt 4: wait 375ms (at most 1.6s)\nattempt 5: wait 82ms (at most 2s)\n"
    );
}

// ports example_test.go: ExampleBackoff_decorrelated
#[test]
fn example_backoff_decorrelated() {
    let mut out = String::new();
    let mut b = Backoff::new(
        Jitter::Decorrelated,
        100 * Duration::MILLISECOND,
        2 * Duration::SECOND,
        Some(Pcg::new(1, 2)),
    )
    .expect("backoff");
    for _ in 0..6 {
        writeln!(out, "{}", b.next().round(Duration::MILLISECOND)).unwrap();
    }
    assert_eq!(out, "254ms\n508ms\n1.217s\n2s\n1.482s\n279ms\n");
}

// ports example_test.go: ExampleBreaker
#[test]
fn example_breaker() {
    let mut out = String::new();
    let mut b = Breaker::new(3, 30 * Duration::SECOND, 1).expect("breaker");
    let at = |s: i64| start().add(s * Duration::SECOND);
    for s in 0..3 {
        if b.allow(at(s)) {
            b.record(false, at(s));
        }
    }
    let st = b.state(at(3));
    let until = b.open_until().sub(start());
    writeln!(out, "{st} until {until} allow: {}", b.allow(at(10))).unwrap();
    let st = b.state(at(32));
    let (p, s) = (b.allow(at(32)), b.allow(at(32)));
    writeln!(out, "{st} probe: {p} second: {s}").unwrap();
    b.record(true, at(33));
    writeln!(
        out,
        "{} after {} transitions",
        b.state(at(33)),
        b.transitions()
    )
    .unwrap();
    assert_eq!(
        out,
        "open until 32s allow: false\nhalf-open probe: true second: false\nclosed after 3 transitions\n"
    );
}
