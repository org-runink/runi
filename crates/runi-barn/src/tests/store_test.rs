// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Contract checks for the `Store` trait, written against `dyn Store` so that
//! filestore_test runs the same ones on a directory.

use super::*;

pub(crate) fn honours_context(st: &dyn Store) {
    st.put_if_absent(&ctx(), "k", b"v").unwrap();
    let (dead, cancel) = ctx().with_cancel();
    cancel.cancel();
    let canceled = |r: Result<()>| assert!(r.unwrap_err().is(ErrorKind::Canceled));
    canceled(st.put(&dead, "a", b"x"));
    canceled(st.put_if_absent(&dead, "b", b"x"));
    canceled(st.get(&dead, "k").map(drop));
    canceled(st.list(&dead, "").map(drop));
    canceled(st.delete(&dead, "k"));
    assert!(
        st.get(&ctx(), "a").is_err(),
        "a write on a cancelled context landed"
    );
    assert!(
        st.get(&ctx(), "k").is_ok(),
        "a delete on a cancelled context landed"
    );
}

pub(crate) fn copies_writes(st: &dyn Store) {
    let mut buf = b"one".to_vec();
    st.put(&ctx(), "p", &buf).unwrap();
    st.put_if_absent(&ctx(), "q", &buf).unwrap();
    buf.copy_from_slice(b"two");
    for k in ["p", "q"] {
        assert_eq!(st.get(&ctx(), k).unwrap(), b"one");
    }
}

pub(crate) fn semantics(st: &dyn Store) {
    st.put_if_absent(&ctx(), "a", b"1").unwrap();
    assert!(
        st.put_if_absent(&ctx(), "a", b"2")
            .unwrap_err()
            .is(ErrorKind::Exists)
    );
    assert_eq!(st.get(&ctx(), "a").unwrap(), b"1");
    st.put(&ctx(), "a", b"3").unwrap();
    assert_eq!(st.get(&ctx(), "a").unwrap(), b"3");
    assert!(
        st.get(&ctx(), "missing")
            .unwrap_err()
            .is(ErrorKind::NotFound)
    );
    for k in ["p/1", "p/2", "q/1"] {
        st.put_if_absent(&ctx(), k, b"x").unwrap();
    }
    let got = st.list(&ctx(), "p/").unwrap();
    assert_eq!(got, ["p/1", "p/2"]);
    st.delete(&ctx(), "a").unwrap();
    st.delete(&ctx(), "a").unwrap();
    assert!(st.get(&ctx(), "a").unwrap_err().is(ErrorKind::NotFound));
}

/// The one guarantee the table rests on, under real contention: of many
/// threads racing to create one key, exactly one wins.
pub(crate) fn atomic_create_under_contention(st: &dyn Store) {
    for round in 0..20 {
        let key = format!("race/{round}");
        let wins: usize = std::thread::scope(|s| {
            let hs: Vec<_> = (0..8)
                .map(|i| {
                    let key = &key;
                    s.spawn(move || {
                        st.put_if_absent(&ctx(), key, format!("w{i}").as_bytes())
                            .is_ok() as usize
                    })
                })
                .collect();
            hs.into_iter().map(|h| h.join().unwrap()).sum()
        });
        assert_eq!(wins, 1, "round {round}: {wins} writers won one key");
    }
}

#[test]
fn mem_store_honours_context() {
    honours_context(&MemStore::new());
}

#[test]
fn mem_store_copies_writes() {
    copies_writes(&MemStore::new());
}

#[test]
fn mem_store_semantics() {
    semantics(&MemStore::new());
}

#[test]
fn mem_store_atomic_create_under_contention() {
    atomic_create_under_contention(&MemStore::new());
}

// (Rust: MemStore::default()).
#[test]
fn mem_store_zero_value() {
    for first_write in [0, 1] {
        let ms = MemStore::default();
        assert!(ms.get(&ctx(), "k").unwrap_err().is(ErrorKind::NotFound));
        assert!(ms.list(&ctx(), "").unwrap().is_empty());
        ms.delete(&ctx(), "k").unwrap();
        if first_write == 0 {
            ms.put(&ctx(), "k", b"v").unwrap();
        } else {
            ms.put_if_absent(&ctx(), "k", b"v").unwrap();
        }
        assert_eq!(ms.num_objects(), 1);
    }
    let ms = MemStore::default();
    ms.overwrite("k", b"v");
    assert_eq!(ms.num_objects(), 1);

    let tb = Table::open(
        MemStore::default(),
        kek(),
        "acme",
        "orders",
        Options::default(),
    )
    .unwrap();
    put1(&tb, "a", b"1");
    let (rec, ok) = tb.get(&ctx(), "a").unwrap();
    assert!(ok && rec.payload == b"1");
}

// A nil-store case has no
// Rust analogue: a store is a value, never null.
#[test]
fn open_rejects_bad_arguments() {
    for (scope, table) in [
        ("", "orders"),
        ("acme", ""),
        ("../etc", "orders"),
        ("acme", "../../secrets"),
        ("acme/orders", "x"),
        ("UPPER CASE", "orders"),
        ("acme", "has space"),
    ] {
        let err =
            Table::open(MemStore::new(), kek(), scope, table, Options::default()).unwrap_err();
        assert!(
            err.is(ErrorKind::Invalid),
            "accepted scope={scope:?} table={table:?}"
        );
    }
    let long = "a".repeat(129);
    assert!(Table::open(MemStore::new(), kek(), &long, "x", Options::default()).is_err());
    Table::open(
        MemStore::new(),
        kek(),
        &"a".repeat(128),
        "orders",
        Options::default(),
    )
    .unwrap();
    Table::open(MemStore::new(), kek(), "acme", "orders", Options::default()).unwrap();
}
