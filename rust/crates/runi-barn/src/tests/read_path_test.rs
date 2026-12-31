// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The read-path and commit-path optimisations: the decoded-file cache, the
//! sorted-run merge, the cached-head probe, the sharded `MemStore`, the
//! borrowed-row put and the in-place commit. Each one is checked against the
//! behaviour it replaced (the old merge is still in the crate for compaction),
//! with a std-only PRNG so a failure reproduces.

use std::collections::{BTreeMap, BTreeSet};

use super::*;
use crate::data::{DataRow, PutRow, marshal_put_row, marshal_row};
use crate::log::FileEntry;
use runi_avro::Encoder;

/// What `Snapshot::scan` returned before the sorted-run merge: the hash merge
/// over freshly read (never cached) files, filtered and sorted.
fn reference_scan(
    tb: &Table,
    snap: &crate::Snapshot<'_>,
    prefix: &str,
) -> Vec<(String, Vec<u8>, i64)> {
    let files: Vec<&FileEntry> = snap
        .s
        .sorted_files()
        .iter()
        .filter(|f| {
            f.max_key.as_str() >= prefix
                && crate::table::prefix_end(prefix)
                    .is_none_or(|e| f.min_key.as_bytes() < e.as_slice())
        })
        .collect();
    let mut out: Vec<(String, Vec<u8>, i64)> = tb
        .merge(&ctx(), &files, |k| k.starts_with(prefix))
        .unwrap()
        .into_iter()
        .filter(|r| !r.del)
        .map(|r| (r.key, r.payload, r.ver))
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn as_tuples(rs: Vec<crate::Record>) -> Vec<(String, Vec<u8>, i64)> {
    rs.into_iter()
        .map(|r| (r.key, r.payload, r.version))
        .collect()
}

/// Random puts (with repeated keys inside one commit), deletes and
/// compactions; after every step, scans and gets agree with the reference
/// merge and with a model, for random prefixes.
#[test]
fn property_scan_and_get_match_the_reference_merge() {
    let mut r = Rng::new(0x5ca7_0001);
    for round in 0..60 {
        let opts = if round % 3 == 0 {
            Options::default().read_cache_bytes(0)
        } else {
            Options::default().compaction(1 << 20, 0.0)
        };
        let (tb, _) = new_table(opts);
        let mut model: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        for step in 0..(5 + r.intn(25)) {
            match r.intn(6) {
                0 => {
                    let keys: Vec<String> = (0..1 + r.intn(4))
                        .map(|_| format!("k{:02}", r.intn(20)))
                        .collect();
                    tb.delete(&ctx(), &keys).unwrap();
                    for k in &keys {
                        model.remove(k);
                    }
                }
                1 if step > 3 => {
                    let _ = tb.compact(&ctx()).unwrap();
                }
                _ => {
                    let rows: Vec<Row> = (0..1 + r.intn(6))
                        .map(|_| {
                            let k = format!("k{:02}", r.intn(20));
                            Row::new(k, format!("v{}", r.next()).into_bytes())
                        })
                        .collect();
                    tb.put(&ctx(), &rows).unwrap();
                    for row in &rows {
                        model.insert(row.key.clone(), row.payload.clone());
                    }
                }
            }
            let snap = tb.latest(&ctx()).unwrap();
            for prefix in ["", "k0", "k1", "k19", "k", "zz", "k05"] {
                let got = as_tuples(snap.scan(&ctx(), prefix).unwrap());
                assert_eq!(got, reference_scan(&tb, &snap, prefix), "prefix {prefix:?}");
                let want: Vec<(&String, &Vec<u8>)> = model
                    .iter()
                    .filter(|(k, _)| k.starts_with(prefix))
                    .collect();
                assert_eq!(
                    got.iter().map(|g| (&g.0, &g.1)).collect::<Vec<_>>(),
                    want,
                    "model, prefix {prefix:?}"
                );
            }
            for i in 0..22 {
                let k = format!("k{i:02}");
                let (rec, found) = snap.get(&ctx(), &k).unwrap();
                assert_eq!(found, model.contains_key(&k), "{k}");
                if found {
                    assert_eq!(&rec.payload, &model[&k]);
                }
            }
        }
    }
}

/// Files whose key ranges do not touch take the concatenating path; files that
/// overlap take the k-way merge; both give the same rows.
#[test]
fn disjoint_and_overlapping_files_scan_the_same() {
    for overlapping in [false, true] {
        let (tb, _) = new_table(Options::default());
        for c in 0..20 {
            let rows: Vec<Row> = (0..10)
                .map(|i| {
                    let n = if overlapping { i * 20 + c } else { c * 10 + i };
                    Row::new(format!("k{n:04}"), format!("c{c}").into_bytes())
                })
                .collect();
            tb.put(&ctx(), &rows).unwrap();
        }
        let snap = tb.latest(&ctx()).unwrap();
        let got = as_tuples(snap.scan(&ctx(), "").unwrap());
        assert_eq!(got.len(), 200);
        assert_eq!(got, reference_scan(&tb, &snap, ""));
        assert!(got.windows(2).all(|w| w[0].0 < w[1].0), "sorted, unique");
    }
}

/// A later write of the same key wins whichever file it is in, a tombstone
/// hides it, and the first of two rows with the same (version, ordinal) wins
/// exactly as in `merge`.
#[test]
fn newest_row_wins_across_files() {
    let (tb, _) = new_table(Options::default());
    tb.put(&ctx(), &[row("a", b"1"), row("b", b"1"), row("c", b"1")])
        .unwrap();
    tb.put(&ctx(), &[row("b", b"2"), row("b", b"3")]).unwrap();
    tb.delete(&ctx(), &["c"]).unwrap();
    tb.put(&ctx(), &[row("c", b"4")]).unwrap();
    tb.delete(&ctx(), &["a"]).unwrap();
    let snap = tb.latest(&ctx()).unwrap();
    let got = as_tuples(snap.scan(&ctx(), "").unwrap());
    assert_eq!(
        got.iter()
            .map(|g| (g.0.as_str(), g.1.as_slice()))
            .collect::<Vec<_>>(),
        vec![("b", b"3".as_slice()), ("c", b"4".as_slice())]
    );
    assert!(!snap.get(&ctx(), "a").unwrap().1);
    assert_eq!(snap.get(&ctx(), "b").unwrap().0.payload, b"3");
}

/// The cache never hides a change to the stored object: the store is asked
/// every time and a different object is opened and decoded, so tampering,
/// removal and store failures surface exactly as without a cache.
#[test]
fn the_cache_does_not_mask_the_store() {
    let (tb, ms) = new_table(Options::default());
    tb.put(&ctx(), &[row("a", b"1"), row("b", b"2")]).unwrap();
    assert!(tb.get(&ctx(), "a").unwrap().1, "warm the cache");
    let data = ms
        .list(&ctx(), "tables/acme/events/data/")
        .unwrap()
        .pop()
        .unwrap();
    // Garbage in place of the object: a corrupt error, not the kept rows.
    let good = ms.get(&ctx(), &data).unwrap();
    ms.overwrite(&data, b"not a sealed object");
    let e = tb.get(&ctx(), "a").unwrap_err();
    assert!(e.is(ErrorKind::Corrupt), "{e}");
    assert!(tb.scan(&ctx(), "").unwrap_err().is(ErrorKind::Corrupt));
    // The original bytes back: served again.
    ms.overwrite(&data, &good);
    assert_eq!(tb.get(&ctx(), "a").unwrap().0.payload, b"1");
    // The object gone: a missing-object error, never stale rows.
    ms.delete(&ctx(), &data).unwrap();
    assert!(tb.get(&ctx(), "a").is_err());
    assert!(tb.scan(&ctx(), "").is_err());
    // A store failure on the read is returned.
    ms.overwrite(&data, &good);
    let fs = FaultStore::new(ms.clone(), "Get");
    let reader = open_on(fs.clone(), "events", Options::default()).unwrap();
    assert!(reader.get(&ctx(), "a").unwrap().1);
    fs.arm(i64::MAX);
    assert!(reader.get(&ctx(), "a").unwrap().1);
    let per_get = fs.count();
    assert!(
        per_get >= 2,
        "marker probe, head probe and the data file: {per_get}"
    );
    let mut failed = 0;
    for trip in 1..=per_get {
        fs.arm(trip);
        // A failed marker or data-file GET is returned; a failed head probe
        // falls back to the listing and still answers. Never a wrong answer.
        match reader.get(&ctx(), "a") {
            Ok((rec, found)) => assert!(found && rec.payload == b"1", "get {trip}"),
            Err(_) => failed += 1,
        }
    }
    assert!(
        failed >= 2,
        "the marker and the data file reads must surface failures"
    );
}

/// With the cache off every read decodes its files again, and the answers are
/// the same as with it on.
#[test]
fn a_disabled_cache_gives_the_same_answers() {
    let st = mem();
    let on = open_on(st.clone(), "events", Options::default()).unwrap();
    let off = open_on(st.clone(), "events", Options::default().read_cache_bytes(0)).unwrap();
    for c in 0..12 {
        let rows: Vec<Row> = (0..7)
            .map(|i| Row::new(format!("k{:03}", (c * 5 + i) % 31), format!("{c}")))
            .collect();
        on.put(&ctx(), &rows).unwrap();
    }
    for _ in 0..3 {
        assert_eq!(
            as_tuples(on.scan(&ctx(), "k0").unwrap()),
            as_tuples(off.scan(&ctx(), "k0").unwrap())
        );
    }
    assert_eq!(on.dcache.len(), 12);
    assert_eq!(off.dcache.len(), 0);
}

/// The cache stays inside its byte budget however many files pass through it.
#[test]
fn the_cache_is_bounded() {
    let budget = 16 * 40 * 1024;
    let (tb, _) = new_table(Options::default().read_cache_bytes(budget));
    for c in 0..80 {
        let rows: Vec<Row> = (0..50)
            .map(|i| Row::new(format!("c{c:03}k{i:03}"), vec![b'x'; 200]))
            .collect();
        tb.put(&ctx(), &rows).unwrap();
    }
    assert_eq!(tb.scan(&ctx(), "").unwrap().len(), 80 * 50);
    let kept = tb.dcache.len();
    assert!(kept > 0 && kept < 80, "kept {kept} of 80 files");
    // Everything is still readable and correct after eviction.
    assert_eq!(tb.scan(&ctx(), "c079").unwrap().len(), 50);
    assert!(tb.get(&ctx(), "c000k000").unwrap().1);
}

/// A reader on a second handle sees a commit by the first on its very next
/// read: the probe for the next log object finds it.
#[test]
fn a_cached_head_sees_other_writers_at_once() {
    let st = mem();
    let w = open_on(st.clone(), "events", Options::default()).unwrap();
    let rd = open_on(st.clone(), "events", Options::default()).unwrap();
    w.put(&ctx(), &[row("a", b"1")]).unwrap();
    assert_eq!(rd.version(&ctx()).unwrap(), 1);
    for i in 2..=30 {
        w.put(&ctx(), &[row("k", format!("{i}").as_bytes())])
            .unwrap();
        assert_eq!(rd.version(&ctx()).unwrap(), i, "read after commit {i}");
        assert_eq!(
            rd.get(&ctx(), "k").unwrap().0.payload,
            format!("{i}").as_bytes()
        );
    }
}

/// A store error on the probe is not read as "no newer version": the read
/// falls back to the full listing and reports what that reports.
#[test]
fn a_failing_probe_falls_back_to_the_listing() {
    let st = mem();
    let fs = FaultStore::new(st.clone(), "Get");
    let tb = open_on(fs.clone(), "events", Options::default()).unwrap();
    tb.put(&ctx(), &[row("a", b"1")]).unwrap();
    assert_eq!(tb.version(&ctx()).unwrap(), 1);
    // Count the GETs of one warm version() read, then fail each in turn.
    fs.arm(i64::MAX);
    tb.version(&ctx()).unwrap();
    let n = fs.count();
    assert!(n >= 1);
    for trip in 1..=n {
        fs.arm(trip);
        let r = tb.version(&ctx());
        if let Ok(v) = r {
            assert_eq!(v, 1);
        }
    }
    fs.arm(0);
    assert_eq!(tb.version(&ctx()).unwrap(), 1);
}

/// Trusting the cached head is bounded: a table wiped from the store under a
/// live handle is noticed within `FULL_CHECK_EVERY` reads.
#[test]
fn the_full_listing_still_runs_periodically() {
    let (tb, st) = new_table(Options::default());
    tb.put(&ctx(), &[row("a", b"1")]).unwrap();
    assert_eq!(tb.version(&ctx()).unwrap(), 1);
    for k in st.list(&ctx(), "tables/").unwrap() {
        st.delete(&ctx(), &k).unwrap();
    }
    let mut seen_empty = false;
    for _ in 0..=Table::FULL_CHECK_EVERY {
        if tb.version(&ctx()).unwrap() == 0 {
            seen_empty = true;
            break;
        }
    }
    assert!(seen_empty, "the wipe was never noticed");
}

/// A snapshot keeps its version while the handle commits on: the in-place
/// commit never mutates a state somebody else holds.
#[test]
fn commits_do_not_disturb_a_held_snapshot() {
    let (tb, _) = new_table(Options::default());
    tb.put(&ctx(), &[row("a", b"1")]).unwrap();
    let snap = tb.latest(&ctx()).unwrap();
    for i in 0..25 {
        tb.put(&ctx(), &[row(&format!("n{i}"), b"x")]).unwrap();
        assert_eq!(snap.version(), 1);
        assert_eq!(snap.scan(&ctx(), "").unwrap().len(), 1);
        assert_eq!(tb.scan(&ctx(), "").unwrap().len(), 2 + i);
    }
    let old = tb.snapshot(&ctx(), 5).unwrap();
    assert_eq!(old.scan(&ctx(), "").unwrap().len(), 5);
}

/// Racing writers on separate handles of one store: every commit lands once,
/// versions are dense, and every handle reads all rows.
#[test]
fn concurrent_writers_and_readers_agree() {
    let st = mem();
    let handles: Vec<Table> = (0..4)
        .map(|_| open_on(st.clone(), "events", Options::default()).unwrap())
        .collect();
    std::thread::scope(|s| {
        for (w, tb) in handles.iter().enumerate() {
            s.spawn(move || {
                for i in 0..25 {
                    tb.put(&ctx(), &[Row::new(format!("w{w}-{i:02}"), b"v".to_vec())])
                        .unwrap();
                    let _ = tb.get(&ctx(), "w0-00").unwrap();
                    let _ = tb.scan(&ctx(), "w").unwrap();
                }
            });
        }
    });
    for tb in &handles {
        assert_eq!(tb.version(&ctx()).unwrap(), 100);
        let got = tb.scan(&ctx(), "").unwrap();
        assert_eq!(got.len(), 100);
        let keys: BTreeSet<_> = got.iter().map(|r| r.key.clone()).collect();
        assert_eq!(keys.len(), 100);
    }
}

/// `put` encodes straight from the caller's rows: the bytes are those
/// `marshal_row` writes for the equivalent `DataRow`, and a row read back is
/// the row put.
#[test]
fn property_borrowed_rows_encode_like_data_rows() {
    let mut r = Rng::new(0x5ca7_0002);
    for _ in 0..500 {
        let n = r.next() as usize % 40;
        let key: String = (0..1 + n % 7)
            .map(|_| char::from_u32(0x20 + (r.next() % 0x300) as u32).unwrap_or('x'))
            .collect();
        let payload: Vec<u8> = (0..(r.next() % 50) as usize)
            .map(|_| r.next() as u8)
            .collect();
        let (ts, ord) = (r.next() as i64 >> 8, (r.next() % 1000) as i64);
        let mut a = Encoder::new();
        marshal_row(
            &mut a,
            &DataRow {
                key: key.clone(),
                del: false,
                ts,
                payload: payload.clone(),
                ver: 0,
                ord,
            },
        );
        let mut b = Encoder::new();
        marshal_put_row(
            &mut b,
            &PutRow {
                key: &key,
                payload: &payload,
                ts,
                ord,
            },
        );
        assert_eq!(a.bytes(), b.bytes());
    }
    let (tb, _) = new_table(Options::default());
    let rows: Vec<Row> = (0..200)
        .map(|i| {
            Row::new(
                format!("é{i:03}"),
                (0..i % 9).map(|b| b as u8).collect::<Vec<u8>>(),
            )
        })
        .collect();
    tb.put(&ctx(), &rows).unwrap();
    for rw in &rows {
        let (rec, found) = tb.get(&ctx(), &rw.key).unwrap();
        assert!(found);
        assert_eq!(rec.payload, rw.payload);
    }
    let fe = &tb.latest(&ctx()).unwrap().s.sorted_files()[0].clone();
    assert_eq!((fe.rows, fe.dels), (200, 0));
    assert_eq!((fe.min_key.as_str(), fe.max_key.as_str()), ("é000", "é199"));
    assert!(
        tb.put(&ctx(), &[row("", b"x")])
            .unwrap_err()
            .is(ErrorKind::Invalid)
    );
}

/// `MemStore` against a plain ordered map, for random keys that share long
/// prefixes: get, put_if_absent, replace, delete, list by prefix (sorted),
/// object count.
#[test]
fn property_memstore_matches_an_ordered_map() {
    let mut r = Rng::new(0x5ca7_0003);
    let ms = MemStore::new();
    let mut model: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let key = |r: &mut Rng| {
        format!(
            "tables/s/t{}/{}/{:03}",
            r.intn(3),
            ["data", "_log", "_cp"][r.intn(3) as usize],
            r.intn(60)
        )
    };
    for _ in 0..4000 {
        let k = key(&mut r);
        let v = r.next().to_le_bytes().to_vec();
        match r.intn(5) {
            0 => {
                ms.put(&ctx(), &k, &v).unwrap();
                model.insert(k, v);
            }
            1 => {
                let res = ms.put_if_absent(&ctx(), &k, &v);
                match model.entry(k) {
                    std::collections::btree_map::Entry::Occupied(_) => {
                        assert!(res.unwrap_err().is(ErrorKind::Exists));
                    }
                    std::collections::btree_map::Entry::Vacant(e) => {
                        res.unwrap();
                        e.insert(v);
                    }
                }
            }
            2 => {
                ms.delete(&ctx(), &k).unwrap();
                model.remove(&k);
            }
            3 => match (ms.get(&ctx(), &k), model.get(&k)) {
                (Ok(g), Some(w)) => assert_eq!(&g, w),
                (Err(e), None) => assert!(e.is(ErrorKind::NotFound)),
                other => panic!("get {k}: {other:?}"),
            },
            _ => {
                let p = &k[..(r.intn(k.len() as u64) as usize)];
                let want: Vec<&String> = model.keys().filter(|x| x.starts_with(p)).collect();
                let got = ms.list(&ctx(), p).unwrap();
                assert_eq!(got.iter().collect::<Vec<_>>(), want, "prefix {p:?}");
            }
        }
        assert_eq!(ms.num_objects(), model.len());
    }
}

/// Thirty-two threads race to create one key: exactly one wins, and the
/// winner's bytes are what is read back.
#[test]
fn memstore_put_if_absent_is_atomic_across_shards() {
    let ms = MemStore::new();
    for round in 0..50 {
        let k = format!("tables/s/t/_log/{round:020}.json");
        let wins: usize = std::thread::scope(|s| {
            let hs: Vec<_> = (0..32u8)
                .map(|t| {
                    let (ms, k) = (&ms, &k);
                    s.spawn(move || ms.put_if_absent(&ctx(), k, &[t]).is_ok())
                })
                .collect();
            hs.into_iter().map(|h| usize::from(h.join().unwrap())).sum()
        });
        assert_eq!(wins, 1, "round {round}");
        assert_eq!(ms.get(&ctx(), &k).unwrap().len(), 1);
    }
}

/// The same guarantees on the directory store: a second handle (another
/// process would look the same) sees commits at once, a data file changed on
/// disk is noticed by a warm reader, and a reopened store reads the old data.
#[test]
fn the_directory_store_reads_through_the_cache() {
    use super::filestore_test::TempDir;
    let dir = TempDir::new("readpath");
    let open = || {
        let fs = crate::FileStore::new(dir.path()).unwrap();
        open_on(Arc::new(fs), "events", Options::default()).unwrap()
    };
    let (w, rd) = (open(), open());
    for i in 0..15 {
        w.put(&ctx(), &[Row::new(format!("k{i:02}"), format!("{i}"))])
            .unwrap();
        assert_eq!(rd.version(&ctx()).unwrap(), i + 1);
        assert_eq!(rd.scan(&ctx(), "").unwrap().len(), (i + 1) as usize);
    }
    // Warm; now corrupt one data file on disk.
    assert!(rd.get(&ctx(), "k03").unwrap().1);
    let files: Vec<_> = std::fs::read_dir(dir.path().join("tables/acme/events/data"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(files.len(), 15);
    let victim = &files[0];
    let good = std::fs::read(victim).unwrap();
    let mut bad = good.clone();
    let last = bad.len() - 1;
    bad[last] ^= 1;
    std::fs::write(victim, &bad).unwrap();
    assert!(rd.scan(&ctx(), "").unwrap_err().is(ErrorKind::Corrupt));
    std::fs::write(victim, &good).unwrap();
    assert_eq!(rd.scan(&ctx(), "").unwrap().len(), 15);
    // A cold handle on the same directory reads everything.
    assert_eq!(open().scan(&ctx(), "k0").unwrap().len(), 10);
}
