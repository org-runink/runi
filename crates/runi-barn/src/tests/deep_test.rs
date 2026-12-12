// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::*;

#[test]
fn changes_since_filters_rows_inside_a_compacted_file() {
    let tb = orders(&mem(), TestClock::new().opts().compaction(1 << 20, 0.0));
    let mut mid = 0;
    for (i, k) in ["a", "b", "c", "d", "e", "f"].iter().enumerate() {
        let v = put1(&tb, k, k.as_bytes());
        if i == 2 {
            mid = v;
        }
    }
    tb.compact(&ctx()).unwrap();
    let s = tb.latest(&ctx()).unwrap();
    let got = s.changes_since(&ctx(), "", mid).unwrap();
    assert_eq!(got.len(), 3);
    assert!(got.iter().all(|c| c.version > mid));
    let one = s.changes_since(&ctx(), "e", 0).unwrap();
    assert_eq!(one.len(), 1);
    assert_eq!(one[0].key, "e");
}

#[test]
fn scan_stops_when_a_data_file_cannot_be_read() {
    let ck = TestClock::new();
    let ms = mem();
    let tb = orders(&ms, ck.opts());
    for k in ["a", "b", "c", "d"] {
        put1(&tb, k, k.as_bytes());
    }
    let counter = FaultStore::new(ms.clone(), "Get");
    let probe = open_on(counter.clone(), "orders", ck.opts()).unwrap();
    counter.arm(0);
    probe.scan(&ctx(), "").unwrap();
    let gets = counter.count();
    assert!(gets > 0);
    let mut failed = 0;
    for trip in 1..=gets {
        let fs = FaultStore::new(ms.clone(), "Get");
        let tb2 = open_on(fs.clone(), "orders", ck.opts()).unwrap();
        fs.arm(trip);
        match tb2.scan(&ctx(), "") {
            Err(_) => failed += 1,
            Ok(rows) => assert_eq!(rows.len(), 4, "trip {trip}: short scan with no error"),
        }
    }
    assert!(failed > 0);
}

#[test]
fn compaction_can_commit_with_nothing_added() {
    let ck = TestClock::new();
    let ms = mem();
    let tb = orders(&ms, ck.opts().compaction(1 << 20, 0.0));
    let keys = ["a", "b", "c", "d"];
    for k in keys {
        put1(&tb, k, k.as_bytes());
    }
    tb.delete(&ctx(), &keys).unwrap();
    ck.advance(Duration::from_secs(90 * 24 * 3600));
    let res = tb.compact(&ctx()).unwrap();
    assert_eq!(res.added, 0);
    assert!(tb.scan(&ctx(), "").unwrap().is_empty());
    // The entry carries an empty add list, not a null one.
    let body = unsealed(
        &log_key(res.version),
        &ms.get(&ctx(), &log_key(res.version)).unwrap(),
    );
    let text = String::from_utf8(body).unwrap();
    assert!(text.contains(r#""add":[]"#), "{text}");
}

#[test]
fn compact_gives_up_after_repeated_conflicts() {
    let ck = TestClock::new();
    let ms = mem();
    let tb = orders(&ms, ck.opts().compaction(1 << 20, 0.0).max_attempts(3));
    let other = Arc::new(orders(&ms, ck.opts().compaction(1 << 20, 0.0)));
    for i in 0..8 {
        put1(&tb, &format!("k{i}"), b"v");
    }
    let ms2 = ms.clone();
    let o = other.clone();
    ms.set_fail_put_if_absent(hook(move |key| {
        if key.contains("_log/") {
            let saved = ms2.fail_hook();
            ms2.set_fail_put_if_absent(None);
            let _ = o.compact(&ctx());
            let _ = o.put(&ctx(), &[row("filler", b"x")]);
            ms2.set_fail_put_if_absent(saved);
        }
        Ok(())
    }));
    let err = tb.compact(&ctx()).err();
    ms.set_fail_put_if_absent(None);
    let rows = tb.scan(&ctx(), "").unwrap();
    assert!(rows.len() >= 8, "rows = {} (err was {err:?})", rows.len());
}
