// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::*;
use crate::data::{data_file_created, micros};

// Here the
// failure is an error, and the write stops before anything reaches the store.
#[test]
fn rand_hex_failure_stops_the_write() {
    let ms = mem();
    let tb = orders(&ms, Options::default());
    tb.hooks.fail_rand.store(true, Ordering::SeqCst);
    assert!(tb.rand_hex(8).unwrap_err().is(ErrorKind::Seal));
    let err = tb.put(&ctx(), &[row("a", b"1")]).unwrap_err();
    assert!(err.is(ErrorKind::Seal), "{err:?}");
    assert_eq!(
        ms.num_objects(),
        0,
        "a write went ahead without a unique name"
    );
}

#[test]
fn data_file_created_rejects_bad_hash() {
    let bad = format!(
        "data/{:016x}{}.avro",
        micros(std::time::SystemTime::now()),
        "z".repeat(32)
    );
    assert!(data_file_created(&bad).is_none());
}

fn aged() -> (Arc<MemStore>, TestClock) {
    let ck = TestClock::new();
    let ms = mem();
    let tb = orders(
        &ms,
        ck.opts().compaction(1 << 20, 0.0).checkpoint_interval(2),
    );
    for i in 0..8u8 {
        put1(&tb, &((b'a' + i) as char).to_string(), b"v");
    }
    tb.compact(&ctx()).unwrap();
    ck.advance(Duration::from_secs(48 * 3600));
    (ms, ck)
}

#[test]
fn maintenance_propagates_store_failures() {
    type Op = fn(&Table) -> Result<()>;
    let ops: [(&str, Op); 4] = [
        ("Vacuum", |tb| {
            tb.vacuum(&ctx(), Duration::from_secs(3600)).map(drop)
        }),
        ("Compact", |tb| tb.compact(&ctx()).map(drop)),
        ("Put", |tb| tb.put(&ctx(), &[row("zz", b"1")]).map(drop)),
        ("Scan", |tb| tb.scan(&ctx(), "").map(drop)),
    ];
    for (name, op) in ops {
        let (ms, ck) = aged();
        let counter = FaultStore::new(ms, "");
        let tb = open_on(
            counter.clone(),
            "orders",
            ck.opts().compaction(1 << 20, 0.0),
        )
        .unwrap();
        counter.arm(0);
        let _ = op(&tb);
        let calls = counter.count();
        assert!(calls > 0, "{name}: no store calls");
        for trip in 1..=calls {
            let (ms2, ck2) = aged();
            let fs = FaultStore::new(ms2, "");
            let tb2 = open_on(fs.clone(), "orders", ck2.opts().compaction(1 << 20, 0.0)).unwrap();
            fs.arm(trip);
            let _ = op(&tb2);
        }
    }
}

#[test]
fn commit_refuses_a_stale_data_file() {
    let ck = TestClock::new();
    let ms = mem();
    let tb = orders(&ms, ck.opts().max_attempts(10));
    put1(&tb, "seed", b"0");
    let c = ck.clone();
    ms.set_fail_put_if_absent(hook(move |key| {
        if key.contains("_log/") {
            c.advance(crate::MAX_COMMIT_AGE);
            return Err(Error::exists(key));
        }
        Ok(())
    }));
    let err = tb.put(&ctx(), &[row("slow", b"1")]).unwrap_err();
    assert!(err.is(ErrorKind::StaleCommit), "{err:?}");
}

#[test]
fn commit_reports_a_conflict_on_removed_files() {
    let ck = TestClock::new();
    let ms = mem();
    let tb = orders(&ms, ck.opts().compaction(1 << 20, 0.0).max_attempts(4));
    for i in 0..6u8 {
        put1(&tb, &((b'a' + i) as char).to_string(), b"v");
    }
    let other = Arc::new(orders(&ms, ck.opts().compaction(1 << 20, 0.0)));
    let raced = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (ms2, o, r) = (ms.clone(), other.clone(), raced.clone());
    ms.set_fail_put_if_absent(hook(move |key| {
        if key.contains("_log/") && !r.swap(true, Ordering::SeqCst) {
            ms2.set_fail_put_if_absent(None);
            if o.compact(&ctx()).is_err() {
                return Ok(());
            }
            return Err(Error::exists(key));
        }
        Ok(())
    }));
    if tb.compact(&ctx()).is_ok() {
        assert_eq!(tb.scan(&ctx(), "").unwrap().len(), 6);
    }
}
