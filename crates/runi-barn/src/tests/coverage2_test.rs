// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::*;

fn letters(tb: &Table, n: u8) {
    for i in 0..n {
        tb.put(&ctx(), &[row(&((b'a' + i) as char).to_string(), &[i])])
            .unwrap();
    }
}

#[test]
fn checkpoints_are_written_and_used() {
    let ck = TestClock::new();
    let ms = mem();
    let tb = orders(&ms, ck.opts().checkpoint_interval(1));
    letters(&tb, 6);
    assert!(tb.last_checkpoint_error().is_none());
    let cps = ms
        .list(&ctx(), "")
        .unwrap()
        .iter()
        .filter(|k| k.contains("checkpoint"))
        .count();
    assert!(cps > 0);
    let tb2 = orders(&ms, ck.opts());
    assert_eq!(tb2.scan(&ctx(), "").unwrap().len(), 6);
}

// The
// garbage is raw (unsealed) bytes, which the seal refuses: corrupt either way,
// so skipped.
#[test]
fn corrupt_checkpoint_falls_back_to_the_log() {
    let ck = TestClock::new();
    let ms = mem();
    let tb = orders(&ms, ck.opts().checkpoint_interval(1));
    letters(&tb, 4);
    let mut wrecked = 0;
    for k in ms.list(&ctx(), "").unwrap() {
        if k.contains("checkpoint") {
            ms.overwrite(&k, b"{ not a checkpoint");
            wrecked += 1;
        }
    }
    assert!(wrecked > 0);
    let tb2 = orders(&ms, ck.opts());
    assert_eq!(tb2.scan(&ctx(), "").unwrap().len(), 4);

    // And sealed garbage, which gets past the seal to the Avro decoder.
    for k in ms.list(&ctx(), "").unwrap() {
        if k.contains("checkpoint") {
            overwrite_sealed(&ms, &k, b"{ not a checkpoint");
        }
    }
    let tb3 = orders(&ms, ck.opts());
    assert_eq!(tb3.scan(&ctx(), "").unwrap().len(), 4);
}

#[test]
fn vacuum_deletes_old_files() {
    let ck = TestClock::new();
    let ms = mem();
    let tb = orders(&ms, ck.opts().compaction(1 << 20, 0.0));
    for i in 0..8u8 {
        put1(&tb, &((b'a' + i) as char).to_string(), b"v");
    }
    tb.compact(&ctx()).unwrap();
    let orphan = format!("data/{:016x}{:032x}.avro", crate::data::micros(ck.now()), 0);
    ms.put_if_absent(
        &ctx(),
        &format!("tables/acme/orders/{orphan}"),
        b"not really avro",
    )
    .unwrap();
    ms.put_if_absent(&ctx(), "tables/acme/orders/data/not-ours.txt", b"hands off")
        .unwrap();
    ck.advance(Duration::from_secs(48 * 3600));
    let res = tb.vacuum(&ctx(), Duration::from_secs(3600)).unwrap();
    assert!(!res.deleted.is_empty());
    assert_eq!(res.skipped.len(), 1, "{:?}", res.skipped);
    assert!(res.skipped[0].contains("not-ours"));
    assert!(
        res.deleted.contains(&orphan),
        "orphan not collected: {:?}",
        res.deleted
    );
    assert_eq!(tb.scan(&ctx(), "").unwrap().len(), 8);
}

#[test]
fn commit_gives_up_after_max_attempts() {
    let ms = mem();
    let tb = orders(&ms, TestClock::new().opts().max_attempts(3));
    ms.set_fail_put_if_absent(hook(|key| {
        if key.contains("_log/") {
            Err(Error::exists(key))
        } else {
            Ok(())
        }
    }));
    let err = tb.put(&ctx(), &[row("a", b"1")]).unwrap_err();
    assert!(err.is(ErrorKind::RetriesExhausted), "{err:?}");
    // Exists was seen, so the guard (Table::delete_unreferenced) keeps the
    // file for vacuum: it may have been referenced by an entry we could not
    // identify.
    assert_eq!(
        ms.list(&ctx(), "tables/acme/orders/data/").unwrap().len(),
        1
    );
}

#[test]
fn commit_surfaces_ambiguous_write_failures() {
    let ms = mem();
    let tb = orders(&ms, TestClock::new().opts());
    ms.set_fail_put_if_absent(hook(|key| {
        if key.contains("_log/") {
            Err(Error::new(ErrorKind::Store, "connection reset after send"))
        } else {
            Ok(())
        }
    }));
    assert!(tb.put(&ctx(), &[row("a", b"1")]).is_err());
}

#[test]
fn compaction_preserves_contents() {
    let ck = TestClock::new();
    let tb = orders(&mem(), ck.opts().compaction(1 << 20, 0.0));
    let mut want = std::collections::HashMap::new();
    for i in 0..10u8 {
        let k = ((b'a' + i) as char).to_string();
        let v = k.repeat(i as usize + 1);
        put1(&tb, &k, v.as_bytes());
        want.insert(k, v);
    }
    tb.delete(&ctx(), &["a", "b"]).unwrap();
    want.remove("a");
    want.remove("b");
    let before = tb.scan(&ctx(), "").unwrap();
    tb.compact(&ctx()).unwrap();
    let after = tb.scan(&ctx(), "").unwrap();
    assert_eq!(before.len(), after.len());
    assert_eq!(after.len(), want.len());
    for r in &after {
        assert_eq!(r.payload, want[&r.key].as_bytes());
    }
    tb.compact(&ctx()).unwrap();
}

#[test]
fn snapshot_reads_history() {
    let tb = orders(&mem(), TestClock::new().opts());
    let v1 = put1(&tb, "k", b"first");
    put1(&tb, "k", b"second");
    let s = tb.snapshot(&ctx(), v1).unwrap();
    let (rec, ok) = s.get(&ctx(), "k").unwrap();
    assert!(ok);
    assert_eq!(rec.payload, b"first");
    assert!(!s.changes_since(&ctx(), "", 0).unwrap().is_empty());
    assert!(tb.snapshot(&ctx(), 9999).is_err());
}
