// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! New here: every object a table writes is sealed, and nothing unsealed,
//! tampered, foreign or misplaced is ever read. Each test can fail: the
//! controls show the check would see plaintext if it were there.

use runi_seal::KeyRing;

use super::*;

pub(crate) const MARKER: &[u8] = b"PLAINTEXT-MARKER-4242";
pub(crate) const KEY_MARKER: &str = "customer-KEYMARKER-77";

pub(crate) fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// Every plaintext shape a barn object could leak in.
pub(crate) fn leaks(b: &[u8]) -> Option<&'static str> {
    if contains(b, MARKER) {
        return Some("payload marker");
    }
    if contains(b, KEY_MARKER.as_bytes()) {
        return Some("key marker");
    }
    if contains(b, b"Obj\x01") {
        return Some("Avro OCF magic");
    }
    if contains(b, b"\"version\"") {
        return Some("JSON log entry");
    }
    None
}

/// A table that has written every kind of object: data files, log entries,
/// checkpoints and the hint, a compaction output and tombstones.
pub(crate) fn busy_table(st: Arc<dyn Store>) -> Table {
    let tb = open_on(
        st,
        "orders",
        Options::default()
            .checkpoint_interval(2)
            .compaction(1 << 20, 0.0),
    )
    .unwrap();
    tb.put(&ctx(), &[Row::new(KEY_MARKER, MARKER)]).unwrap();
    for i in 0..4 {
        put1(&tb, &format!("k{i}"), MARKER);
    }
    tb.delete(&ctx(), &["k0"]).unwrap();
    tb.compact(&ctx()).unwrap();
    put1(&tb, "after", MARKER);
    tb
}

#[test]
fn no_object_at_rest_is_plaintext() {
    let ms = mem();
    let tb = busy_table(ms.clone());
    let keys = ms.list(&ctx(), "").unwrap();
    let kinds = ["/data/", "/_log/", "/_checkpoint/0", "/_checkpoint/_last"];
    for kind in kinds {
        assert!(
            keys.iter().any(|k| k.contains(kind)),
            "no {kind} object written"
        );
    }
    for k in &keys {
        let b = ms.get(&ctx(), k).unwrap();
        assert!(b.starts_with(&runi_seal::MAGIC), "{k} is not sealed");
        assert_eq!(leaks(&b), None, "{k} leaks plaintext");
        assert_eq!(runi_seal::sealed_key_id(&b).unwrap(), "barn-test");
    }
    // The table still reads it all.
    assert_eq!(tb.get(&ctx(), KEY_MARKER).unwrap().0.payload, MARKER);

    // Control: the check sees plaintext when it is there — the same objects
    // opened, and a raw object planted beside them.
    let opened: Vec<_> = keys
        .iter()
        .map(|k| tb.read_object(&ctx(), k).unwrap())
        .collect();
    assert!(
        opened
            .iter()
            .any(|b| leaks(b) == Some("payload marker") || leaks(b) == Some("key marker"))
    );
    assert!(opened.iter().any(|b| leaks(b) == Some("JSON log entry")));
    ms.put(&ctx(), "tables/acme/orders/planted", MARKER)
        .unwrap();
    let planted = ms.get(&ctx(), "tables/acme/orders/planted").unwrap();
    assert_eq!(leaks(&planted), Some("payload marker"));
}

fn data_keys(ms: &MemStore) -> Vec<String> {
    ms.list(&ctx(), "tables/acme/orders/data/").unwrap()
}

#[test]
fn a_flipped_ciphertext_byte_is_refused() {
    for target in ["/data/", "/_log/"] {
        let ms = mem();
        let tb = orders(&ms, Options::default());
        put1(&tb, "a", MARKER);
        let k = ms
            .list(&ctx(), "")
            .unwrap()
            .into_iter()
            .find(|k| k.contains(target))
            .unwrap();
        let mut b = ms.get(&ctx(), &k).unwrap();
        let last = b.len() - 20; // inside the ciphertext
        b[last] ^= 0x01;
        ms.overwrite(&k, &b);
        let err = orders(&ms, Options::default())
            .scan(&ctx(), "")
            .unwrap_err();
        assert!(err.is(ErrorKind::Corrupt), "{target}: {err:?}");
        let src = err.find::<runi_seal::Error>();
        assert_eq!(src, Some(&runi_seal::Error::Authentication), "{target}");
    }
}

#[test]
fn the_wrong_kek_opens_nothing() {
    let ms = mem();
    let tb = orders(&ms, Options::default());
    put1(&tb, "a", MARKER);
    // Same id, other bytes: authentication fails.
    let impostor = Kek::from_bytes([1; 32], "barn-test").unwrap();
    let t2 = Table::open_arc(
        ms.clone(),
        Arc::new(impostor),
        "acme",
        "orders",
        Options::default(),
    )
    .unwrap();
    let err = t2.scan(&ctx(), "").unwrap_err();
    assert!(err.is(ErrorKind::Corrupt), "{err:?}");
    // Another id altogether: the key is unknown.
    let other = Kek::from_bytes([42; 32], "other").unwrap();
    let t3 = Table::open_arc(
        ms.clone(),
        Arc::new(other),
        "acme",
        "orders",
        Options::default(),
    )
    .unwrap();
    let err = t3.scan(&ctx(), "").unwrap_err();
    assert!(
        matches!(
            err.find::<runi_seal::Error>(),
            Some(runi_seal::Error::UnknownKey(_))
        ),
        "{err:?}"
    );
    // Control: the right key reads it.
    assert_eq!(
        orders(&ms, Options::default())
            .scan(&ctx(), "")
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn raw_plaintext_objects_are_refused() {
    let ms = mem();
    let tb = orders(&ms, Options::default());
    put1(&tb, "a", MARKER);
    put1(&tb, "b", MARKER);
    // What an unsealed barn would have written: the same bytes, unsealed.
    let k = data_keys(&ms).remove(0);
    let plain = tb.read_object(&ctx(), &k).unwrap();
    assert!(plain.starts_with(b"Obj\x01"));
    ms.overwrite(&k, &plain);
    let err = orders(&ms, Options::default())
        .scan(&ctx(), "")
        .unwrap_err();
    assert!(err.is(ErrorKind::Corrupt), "{err:?}");
    assert_eq!(
        err.find::<runi_seal::Error>(),
        Some(&runi_seal::Error::NotSealed)
    );

    let ms = mem();
    let tb = orders(&ms, Options::default());
    put1(&tb, "a", MARKER);
    let plain = tb.read_object(&ctx(), &log_key(1)).unwrap();
    ms.overwrite(&log_key(1), &plain);
    let err = orders(&ms, Options::default()).version(&ctx()).unwrap_err();
    assert!(err.is(ErrorKind::Corrupt), "{err:?}");
}

#[test]
fn an_object_moved_to_another_key_does_not_open() {
    // Into another scope's table: copy every object across.
    let ms = mem();
    let tb = orders(&ms, Options::default());
    put1(&tb, "a", MARKER);
    for k in ms.list(&ctx(), "tables/acme/orders/").unwrap() {
        let b = ms.get(&ctx(), &k).unwrap();
        let moved = k.replacen("tables/acme/", "tables/evil/", 1);
        ms.put(&ctx(), &moved, &b).unwrap();
    }
    let stolen = Table::open_arc(
        ms.clone(),
        Arc::new(kek()),
        "evil",
        "orders",
        Options::default(),
    )
    .unwrap();
    assert!(stolen.scan(&ctx(), "").unwrap_err().is(ErrorKind::Corrupt));

    // Within the table: one data file swapped for another's bytes.
    put1(&tb, "b", b"other");
    let ks = data_keys(&ms);
    let b0 = ms.get(&ctx(), &ks[0]).unwrap();
    ms.overwrite(&ks[1], &b0);
    assert!(
        orders(&ms, Options::default())
            .scan(&ctx(), "")
            .unwrap_err()
            .is(ErrorKind::Corrupt)
    );
}

#[test]
fn a_rotated_key_ring_reads_old_objects_and_seals_new_ones() {
    let ms = mem();
    let ring = Arc::new(KeyRing::new(Kek::from_bytes([3; 32], "kek-1").unwrap()));
    let tb = Table::open_arc(
        ms.clone(),
        ring.clone(),
        "acme",
        "orders",
        Options::default(),
    )
    .unwrap();
    put1(&tb, "a", MARKER);
    ring.rotate(Kek::from_bytes([4; 32], "kek-2").unwrap())
        .unwrap();
    put1(&tb, "b", MARKER);
    assert_eq!(tb.scan(&ctx(), "").unwrap().len(), 2);
    let kids: std::collections::HashSet<String> = ms
        .list(&ctx(), "")
        .unwrap()
        .iter()
        .map(|k| {
            runi_seal::sealed_key_id(&ms.get(&ctx(), k).unwrap())
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(kids, ["kek-1".to_owned(), "kek-2".to_owned()].into());
    // Retiring the old key makes its objects unreadable: the ring is the key.
    ring.retire("kek-1");
    let old = tb.snapshot(&ctx(), 1).and_then(|s| s.scan(&ctx(), ""));
    assert!(old.unwrap_err().is(ErrorKind::Corrupt));
}
