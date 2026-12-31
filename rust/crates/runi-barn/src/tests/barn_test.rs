// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use super::*;

#[test]
fn put_get_round_trip() {
    let (tb, _) = new_table(Options::default());
    let v = tb
        .put(&ctx(), &[row("a", b"one"), row("b", b"two")])
        .unwrap();
    assert_eq!(v, 1, "versions are dense from 1");
    let (rec, ok) = tb.get(&ctx(), "a").unwrap();
    assert!(ok);
    assert_eq!(rec.payload, b"one");
    assert!(!tb.get(&ctx(), "absent").unwrap().1);
}

#[test]
fn last_writer_wins() {
    let (tb, _) = new_table(Options::default());
    put1(&tb, "k", b"first");
    put1(&tb, "k", b"second");
    let (rec, ok) = tb.get(&ctx(), "k").unwrap();
    assert!(ok);
    assert_eq!(rec.payload, b"second");
}

#[test]
fn delete_is_a_tombstone() {
    let (tb, _) = new_table(Options::default());
    put1(&tb, "k", b"v");
    tb.delete(&ctx(), &["k"]).unwrap();
    assert!(!tb.get(&ctx(), "k").unwrap().1);
    assert!(tb.scan(&ctx(), "").unwrap().iter().all(|r| r.key != "k"));
}

#[test]
fn time_travel() {
    let (tb, _) = new_table(Options::default());
    put1(&tb, "k", b"v1");
    put1(&tb, "k", b"v2");
    tb.delete(&ctx(), &["k"]).unwrap();
    for (version, want, present) in [(1, "v1", true), (2, "v2", true), (3, "", false)] {
        let snap = tb.snapshot(&ctx(), version).unwrap();
        let (rec, ok) = snap.get(&ctx(), "k").unwrap();
        assert_eq!(ok, present, "at version {version}");
        if present {
            assert_eq!(rec.payload, want.as_bytes(), "at version {version}");
        }
    }
    assert!(
        tb.snapshot(&ctx(), 99)
            .unwrap_err()
            .is(ErrorKind::NoVersion)
    );
}

#[test]
fn versions_are_dense() {
    let (tb, _) = new_table(Options::default());
    for i in 1..=5 {
        assert_eq!(put1(&tb, &format!("k{i}"), b"v"), i);
    }
    assert_eq!(tb.version(&ctx()).unwrap(), 5);
}

#[test]
fn concurrent_writers_all_commit_exactly_once() {
    let (tb, _) = new_table(Options::default().max_attempts(50));
    const WRITERS: usize = 8;
    let versions: Vec<i64> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..WRITERS)
            .map(|i| {
                let tb = &tb;
                s.spawn(move || tb.put(&ctx(), &[row(&format!("k{i}"), b"v")]))
            })
            .collect();
        hs.into_iter()
            .map(|h| h.join().unwrap().expect("writer"))
            .collect()
    });
    let mut seen = std::collections::HashSet::new();
    for v in versions {
        assert!(seen.insert(v), "version {v} was handed to two writers");
    }
    assert_eq!(tb.scan(&ctx(), "").unwrap().len(), WRITERS);
}

#[test]
fn scan_by_prefix() {
    let (tb, _) = new_table(Options::default());
    tb.put(
        &ctx(),
        &[
            row("user:1", b"a"),
            row("user:2", b"b"),
            row("order:1", b"c"),
        ],
    )
    .unwrap();
    let recs = tb.scan(&ctx(), "user:").unwrap();
    assert_eq!(recs.len(), 2);
    assert!(recs.iter().all(|r| r.key.starts_with("user:")));
}

#[test]
fn changes_since() {
    let (tb, _) = new_table(Options::default());
    put1(&tb, "a", b"1");
    put1(&tb, "b", b"2");
    let snap = tb.latest(&ctx()).unwrap();
    let ch = snap.changes_since(&ctx(), "", 1).unwrap();
    assert_eq!(ch.len(), 1);
    assert_eq!(ch[0].key, "b");
}

#[test]
fn a_store_that_cannot_create_atomically_is_surfaced() {
    let st = mem();
    let tb = open_on(st.clone(), "events", Options::default().max_attempts(2)).unwrap();
    st.set_fail_put_if_absent(hook(|_| Err(Error::new(ErrorKind::Store, "store is down"))));
    assert!(tb.put(&ctx(), &[row("k", b"v")]).is_err());
}

#[test]
fn vacuum_removes_orphans_and_keeps_live_files() {
    // 2026-10-08T12:00:00Z, frozen.
    let clock = UNIX_EPOCH + Duration::from_secs(1_791_460_800);
    let (tb, st) = new_table(Options::default().clock(move || clock));
    for i in 0..3 {
        put1(&tb, &format!("k{i}"), b"v");
    }
    let before = st.num_objects();
    tb.vacuum(&ctx(), Duration::from_secs(24 * 3600)).unwrap();
    assert_eq!(
        st.num_objects(),
        before,
        "vacuum removed objects inside the window"
    );
    for i in 0..3 {
        assert!(tb.get(&ctx(), &format!("k{i}")).unwrap().1);
    }
}

#[test]
fn checkpoints_are_written_and_read() {
    let (tb, st) = new_table(Options::default().checkpoint_interval(2));
    for i in 0..7 {
        put1(&tb, &format!("k{i}"), b"v");
    }
    assert!(tb.last_checkpoint_error().is_none());
    let keys = st.list(&ctx(), "").unwrap();
    let cps = keys
        .iter()
        .filter(|k| k.contains("_checkpoint/") && !k.ends_with("_last"))
        .count();
    assert!(cps > 0, "no checkpoint after 7 commits at an interval of 2");
    for i in 0..7 {
        let (rec, ok) = tb.get(&ctx(), &format!("k{i}")).unwrap();
        assert!(ok);
        assert_eq!(rec.payload, b"v");
    }
    let tb2 = open_on(
        st.clone(),
        "events",
        Options::default().checkpoint_interval(2),
    )
    .unwrap();
    assert_eq!(tb2.scan(&ctx(), "").unwrap().len(), 7);
}

#[test]
fn time_travel_still_works_across_a_checkpoint() {
    let (tb, _) = new_table(Options::default().checkpoint_interval(2));
    for i in 1..=6 {
        put1(&tb, "k", format!("v{i}").as_bytes());
    }
    for v in 1..=6 {
        let (rec, ok) = tb.snapshot(&ctx(), v).unwrap().get(&ctx(), "k").unwrap();
        assert!(ok);
        assert_eq!(rec.payload, format!("v{v}").as_bytes());
    }
}

#[test]
fn compact_merges_small_files_and_preserves_every_row() {
    let (tb, st) = new_table(Options::default().compaction(1 << 20, 0.0));
    const N: usize = 6;
    for i in 0..N {
        put1(&tb, &format!("k{i}"), b"value");
    }
    tb.compact(&ctx()).unwrap();
    assert_eq!(tb.scan(&ctx(), "").unwrap().len(), N);
    for i in 0..N {
        let (rec, ok) = tb.get(&ctx(), &format!("k{i}")).unwrap();
        assert!(ok && rec.payload == b"value");
    }
    assert!(st.num_objects() > 0);
}

#[test]
fn compact_is_safe_when_there_is_nothing_to_do() {
    let (tb, _) = new_table(Options::default());
    tb.compact(&ctx()).unwrap();
    put1(&tb, "k", b"v");
    let (tb2, _) = new_table(Options::default().compaction(0, 1.0));
    tb2.compact(&ctx()).unwrap();
}

#[test]
fn delete_then_compact_drops_the_tombstoned_row() {
    let (tb, _) = new_table(Options::default().compaction(1 << 20, 0.0));
    tb.put(&ctx(), &[row("keep", b"a"), row("gone", b"b")])
        .unwrap();
    tb.delete(&ctx(), &["gone"]).unwrap();
    tb.compact(&ctx()).unwrap();
    assert!(!tb.get(&ctx(), "gone").unwrap().1);
    let (rec, ok) = tb.get(&ctx(), "keep").unwrap();
    assert!(ok && rec.payload == b"a");
}

// The concurrency claim, across tables sharing one store (any number of
// Tables may write one table).
#[test]
fn table_is_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Table>();
    assert_send_sync::<crate::Snapshot<'static>>();
    assert_send_sync::<Arc<MemStore>>();
}
