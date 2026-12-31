// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::*;
use crate::data::data_file_created;

#[test]
fn data_file_created_rejects_non_hex_timestamp() {
    let bad = format!("data/{}{}.avro", "z".repeat(16), "0".repeat(32));
    assert!(data_file_created(&bad).is_none());
}

#[test]
fn snapshot_rejects_negative_version() {
    let (ms, ck) = two_commits();
    let tb = orders(&ms, ck.opts());
    assert!(
        tb.snapshot(&ctx(), -1)
            .unwrap_err()
            .is(ErrorKind::NoVersion)
    );
}

#[test]
fn snapshot_scan_skips_files_outside_the_prefix() {
    let tb = orders(&mem(), TestClock::new().opts());
    for k in ["alpha-1", "beta-1", "gamma-1", "delta-1"] {
        put1(&tb, k, k.as_bytes());
    }
    let s = tb.latest(&ctx()).unwrap();
    let got = s.scan(&ctx(), "beta").unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].key, "beta-1");
    assert!(s.scan(&ctx(), "zzzz").unwrap().is_empty());
}

#[test]
fn changes_since_skips_older_versions() {
    let tb = orders(&mem(), TestClock::new().opts());
    let mut mid = 0;
    for (i, k) in ["a", "b", "c", "d"].iter().enumerate() {
        let v = put1(&tb, k, k.as_bytes());
        if i == 1 {
            mid = v;
        }
    }
    let s = tb.latest(&ctx()).unwrap();
    let got = s.changes_since(&ctx(), "", mid).unwrap();
    assert_eq!(got.len(), 2);
    assert!(got.iter().all(|c| c.version > mid));
    let only = s.changes_since(&ctx(), "c", 0).unwrap();
    assert_eq!(only.len(), 1);
    assert_eq!(only[0].key, "c");
}

#[test]
fn list_versions_ignores_foreign_names() {
    let (ms, ck) = two_commits();
    for k in [
        "tables/acme/orders/_log/00000000000000000000.json",
        "tables/acme/orders/_log/not-a-version-at-all.json",
        "tables/acme/orders/_log/000000000000000000xx.json",
        "tables/acme/orders/_log/README.txt",
    ] {
        ms.put_if_absent(&ctx(), k, br#"{"version":0}"#).unwrap();
    }
    let tb = orders(&ms, ck.opts());
    assert_eq!(tb.version(&ctx()).unwrap(), 2);
    assert_eq!(tb.scan(&ctx(), "").unwrap().len(), 2);
}

#[test]
fn checkpoint_hint_only_moves_forward() {
    let tb = orders(&mem(), TestClock::new().opts().checkpoint_interval(1));
    for i in 0..4 {
        put1(&tb, &format!("k{i}"), b"v");
    }
    let old = tb.load_state(&ctx(), Some(2)).unwrap();
    tb.write_checkpoint(&ctx(), &old).unwrap();
    let body = tb.read_object(&ctx(), &tb.last_key()).unwrap();
    assert_eq!(String::from_utf8(body).unwrap().trim(), "4");
}

fn cancel_on_race(ms: &MemStore, at: i64, cancel: runi_context::Canceler) {
    let n = Arc::new(AtomicI64::new(0));
    ms.set_fail_put_if_absent(hook(move |key| {
        if key.contains("_log/") {
            if n.fetch_add(1, Ordering::SeqCst) + 1 == at {
                cancel.cancel(); // the caller gives up while the commit backs off
            }
            return Err(Error::exists(key));
        }
        Ok(())
    }));
}

#[test]
fn commit_stops_when_the_caller_cancels() {
    let ms = mem();
    let tb = orders(&ms, TestClock::new().opts().max_attempts(20));
    put1(&tb, "seed", b"0");
    let (cctx, cancel) = ctx().with_cancel();
    cancel_on_race(&ms, 1, cancel);
    let err = tb.put(&cctx, &[row("x", b"1")]).unwrap_err();
    assert!(err.is(ErrorKind::Canceled), "{err:?}");
}

#[test]
fn vacuum_stops_on_an_unreadable_log() {
    let ck = TestClock::new();
    let ms = mem();
    let tb = orders(&ms, ck.opts().compaction(1 << 20, 0.0));
    for i in 0..6 {
        put1(&tb, &format!("k{i}"), b"v");
    }
    tb.compact(&ctx()).unwrap();
    ck.advance(Duration::from_secs(48 * 3600));
    let counter = FaultStore::new(ms.clone(), "Get");
    let probe = open_on(counter.clone(), "orders", ck.opts()).unwrap();
    counter.arm(0);
    probe.vacuum(&ctx(), Duration::from_secs(3600)).unwrap();
    let gets = counter.count();
    assert!(gets > 0);
    let mut stopped = 0;
    for trip in 1..=gets {
        let fs = FaultStore::new(ms.clone(), "Get");
        let tb2 = open_on(fs.clone(), "orders", ck.opts()).unwrap();
        fs.arm(trip);
        if tb2.vacuum(&ctx(), Duration::from_secs(3600)).is_err() {
            stopped += 1;
        }
    }
    assert!(stopped > 0);
}
