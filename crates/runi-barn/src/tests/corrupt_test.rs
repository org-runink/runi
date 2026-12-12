// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::*;

// The corrupt entries are
// sealed exactly as the table would have sealed them, so each reaches the log
// decoder; seal_test covers the unsealed and tampered shapes.
#[test]
fn corrupt_log_is_detected() {
    let cases: &[(&str, &str)] = &[
        (
            "version in the object disagrees with its name",
            r#"{"version":7,"parent":1,"ts":1,"writer":"x","add":[],"remove":[],"op":"append"}"#,
        ),
        (
            "parent does not follow the previous version",
            r#"{"version":2,"parent":99,"ts":1,"writer":"x","add":[],"remove":[],"op":"append"}"#,
        ),
        (
            "removes a file that is not live",
            r#"{"version":2,"parent":1,"ts":1,"writer":"x","add":[],"remove":["data/never-existed.avro"],"op":"append"}"#,
        ),
        (
            "adds a file outside data/",
            r#"{"version":2,"parent":1,"ts":1,"writer":"x","add":[{"path":"../escape.avro","rows":1,"minKey":"a","maxKey":"a","bytes":1}],"remove":[],"op":"append"}"#,
        ),
        (
            "adds the same file twice",
            r#"{"version":2,"parent":1,"ts":1,"writer":"x","add":[{"path":"data/dup.avro","rows":1,"minKey":"a","maxKey":"a","bytes":1},{"path":"data/dup.avro","rows":1,"minKey":"a","maxKey":"a","bytes":1}],"remove":[],"op":"append"}"#,
        ),
        ("not JSON at all", r#"{"version":"#),
    ];
    for (name, body) in cases {
        let (ms, ck) = two_commits();
        overwrite_sealed(&ms, &log_key(2), body.as_bytes());
        let tb = orders(&ms, ck.opts());
        assert!(
            tb.scan(&ctx(), "").is_err(),
            "{name}: a corrupt log read back as a healthy table"
        );
    }
}

#[test]
fn log_gap_is_detected() {
    let (ms, ck) = two_commits();
    let tb = orders(&ms, ck.opts());
    put1(&tb, "c", b"c");
    ms.delete(&ctx(), &log_key(2)).unwrap();
    let tb2 = orders(&ms, ck.opts());
    assert!(tb2.scan(&ctx(), "").is_err());
}

#[test]
fn snapshot_of_unknown_version() {
    let (ms, ck) = two_commits();
    let tb = orders(&ms, ck.opts());
    assert!(
        tb.snapshot(&ctx(), 404)
            .unwrap_err()
            .is(ErrorKind::NoVersion)
    );
}

#[test]
fn writes_are_validated() {
    let (ms, ck) = two_commits();
    let tb = orders(&ms, ck.opts());
    assert!(tb.put(&ctx(), &[]).is_err());
    assert!(tb.put(&ctx(), &[row("", b"x")]).is_err());
    assert!(tb.put(&ctx(), &[row("ok", b"x"), row("", b"")]).is_err());
    assert!(tb.delete(&ctx(), &["a", ""]).is_err());
}

#[test]
fn max_attempts_is_clamped() {
    let tb = orders(&mem(), TestClock::new().opts().max_attempts(0));
    tb.put(&ctx(), &[row("a", b"1")]).unwrap();
}

fn log_races(ms: &MemStore) {
    ms.set_fail_put_if_absent(hook(|key| {
        if key.contains("_log/") {
            Err(Error::exists(key))
        } else {
            Ok(())
        }
    }));
}

#[test]
fn compact_gives_up_when_every_plan_loses() {
    let ck = TestClock::new();
    let ms = mem();
    let tb = orders(&ms, ck.opts().compaction(1 << 20, 0.0).max_attempts(2));
    for i in 0..6u8 {
        put1(&tb, &((b'a' + i) as char).to_string(), b"v");
    }
    log_races(&ms);
    assert!(tb.compact(&ctx()).is_err());
}

#[test]
fn compact_honours_context_while_retrying() {
    let ck = TestClock::new();
    let ms = mem();
    let tb = orders(&ms, ck.opts().compaction(1 << 20, 0.0).max_attempts(5));
    for i in 0..6u8 {
        put1(&tb, &((b'a' + i) as char).to_string(), b"v");
    }
    log_races(&ms);
    let (dead, cancel) = ctx().with_cancel();
    cancel.cancel();
    assert!(tb.compact(&dead).is_err());
}

#[test]
fn changes_since_ordering() {
    let ck = TestClock::new();
    let tb = orders(&mem(), ck.opts());
    tb.put(&ctx(), &[row("z", b"1"), row("a", b"2"), row("m", b"3")])
        .unwrap();
    let s = tb.latest(&ctx()).unwrap();
    let ch = s.changes_since(&ctx(), "", 0).unwrap();
    assert_eq!(ch.len(), 3);
    assert!(ch.windows(2).all(|w| w[0].ord <= w[1].ord));
    assert!(s.changes_since(&ctx(), "", s.version()).unwrap().is_empty());
    assert!(
        s.changes_since(&ctx(), "zzz-no-such-prefix", 0)
            .unwrap()
            .is_empty()
    );
}
