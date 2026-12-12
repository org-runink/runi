// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::*;

/// seeded
pub(crate) fn seeded() -> (Arc<MemStore>, Table) {
    let ms = mem();
    let tb = orders(&ms, Options::default());
    for (i, k) in ["a", "b", "c", "d"].iter().enumerate() {
        put1(&tb, k, &[b'0' + i as u8]);
    }
    tb.delete(&ctx(), &["d"]).unwrap();
    (ms, tb)
}

type Op = fn(&Table) -> Result<()>;

fn ops() -> Vec<(&'static str, Op)> {
    vec![
        ("Put", |tb| tb.put(&ctx(), &[row("z", b"1")]).map(drop)),
        ("Delete", |tb| tb.delete(&ctx(), &["a"]).map(drop)),
        ("Get", |tb| tb.get(&ctx(), "a").map(drop)),
        ("Scan", |tb| tb.scan(&ctx(), "").map(drop)),
        ("Version", |tb| tb.version(&ctx()).map(drop)),
        ("Latest", |tb| tb.latest(&ctx()).map(drop)),
        ("Compact", |tb| tb.compact(&ctx()).map(drop)),
        ("Vacuum", |tb| {
            tb.vacuum(&ctx(), Duration::from_secs(600)).map(drop)
        }),
        ("Snapshot", |tb| tb.snapshot(&ctx(), 1).map(drop)),
        ("ChangesSince", |tb| {
            tb.latest(&ctx())?.changes_since(&ctx(), "", 0).map(drop)
        }),
    ]
}

// The operation
// may still succeed (a checkpoint that fails to write is not a failed commit);
// what it must not do is panic.
#[test]
fn operations_propagate_store_failures() {
    for (name, op) in ops() {
        let (ms, _) = seeded();
        let counter = FaultStore::new(ms, "");
        let tb = open_on(counter.clone(), "orders", Options::default()).unwrap();
        counter.arm(0);
        op(&tb).unwrap_or_else(|e| panic!("{name}: clean run: {e}"));
        let calls = counter.count();
        assert!(calls > 0, "{name}: no store calls");
        for trip in 1..=calls {
            let (ms2, _) = seeded();
            let fs = FaultStore::new(ms2, "");
            let tb2 = open_on(fs.clone(), "orders", Options::default()).unwrap();
            fs.arm(trip);
            let _ = op(&tb2);
        }
    }
}

// Open does no I/O
// here; the sweep checks it stays that way.
#[test]
fn open_propagates_store_failures() {
    let (ms, _) = seeded();
    let counter = FaultStore::new(ms, "");
    open_on(counter.clone(), "orders", Options::default()).unwrap();
    assert_eq!(counter.count(), 0, "open touched the store");
}

#[test]
fn corrupt_objects_are_reported() {
    let (ms, _) = seeded();
    let keys = ms.list(&ctx(), "").unwrap();
    let mut corrupted = 0;
    for k in &keys {
        let ms2 = mem();
        for kk in &keys {
            let b = if kk == k {
                b"{not json at all".to_vec()
            } else {
                ms.get(&ctx(), kk).unwrap()
            };
            ms2.put_if_absent(&ctx(), kk, &b).unwrap();
        }
        let tb = orders(&ms2, Options::default());
        if tb.scan(&ctx(), "").is_err() {
            corrupted += 1;
        }
    }
    assert!(
        corrupted > 0,
        "corrupting every object in turn produced no error"
    );
}

#[test]
fn delete_and_version() {
    let (_, tb) = seeded();
    let v = tb.version(&ctx()).unwrap();
    assert!(v > 0);
    let dv = tb.delete(&ctx(), &["a", "b"]).unwrap();
    assert!(dv > v);
    assert!(!tb.get(&ctx(), "a").unwrap().1);
    tb.delete(&ctx(), &["nope"]).unwrap();
    assert!(tb.delete::<&str>(&ctx(), &[]).is_err());
    assert!(tb.latest(&ctx()).unwrap().version() > 0);
}

#[test]
fn vacuum_and_compact_paths() {
    let (_, tb) = seeded();
    for i in 0..6 {
        put1(&tb, &format!("k{}", "x".repeat(i)), b"v");
    }
    tb.compact(&ctx()).unwrap();
    let res = tb.vacuum(&ctx(), Duration::from_secs(24 * 3600)).unwrap();
    assert!(res.deleted.is_empty());
    assert!(tb.vacuum(&ctx(), Duration::ZERO).is_err());
    tb.vacuum(&ctx(), Duration::from_secs(600)).unwrap();
    tb.compact(&ctx()).unwrap();
}

#[test]
fn commit_retries_lost_races() {
    let ms = mem();
    let tb = orders(&ms, Options::default());
    put1(&tb, "a", b"1");
    let races = Arc::new(AtomicI64::new(0));
    let r = races.clone();
    ms.set_fail_put_if_absent(hook(move |key| {
        if key.contains("_log/") && r.load(Ordering::SeqCst) < 2 {
            r.fetch_add(1, Ordering::SeqCst);
            return Err(Error::exists(key));
        }
        Ok(())
    }));
    tb.put(&ctx(), &[row("b", b"2")]).unwrap();
    assert_eq!(races.load(Ordering::SeqCst), 2);
    ms.set_fail_put_if_absent(None);
    let (rec, ok) = tb.get(&ctx(), "b").unwrap();
    assert!(ok && rec.payload == b"2");
}
