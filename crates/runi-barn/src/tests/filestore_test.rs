// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! New here: the directory store, held to the same contract as MemStore, and
//! the on-disk bytes checked for plaintext.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use super::seal_test::{MARKER, busy_table, leaks};
use super::store_test;
use super::*;
use crate::FileStore;

/// A fresh directory, removed on drop.
pub(crate) struct TempDir(PathBuf);

impl TempDir {
    pub(crate) fn new(tag: &str) -> Self {
        let mut r = [0u8; 8];
        runi_seal::random(&mut r).unwrap();
        let p = std::env::temp_dir().join(format!(
            "runi-barn-{tag}-{}-{}",
            std::process::id(),
            crate::filestore::hex(&r)
        ));
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn store(tag: &str) -> (TempDir, FileStore) {
    let d = TempDir::new(tag);
    let st = FileStore::new(d.path().join("root")).unwrap();
    (d, st)
}

fn files_under(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            files_under(&p, out);
        } else {
            out.push(p);
        }
    }
}

#[test]
fn file_store_contract() {
    let (_d, st) = store("contract");
    store_test::semantics(&st);
    let (_d, st) = store("ctx");
    store_test::honours_context(&st);
    let (_d, st) = store("copies");
    store_test::copies_writes(&st);
    let (_d, st) = store("race");
    store_test::atomic_create_under_contention(&st);
}

#[test]
fn file_store_refuses_keys_that_escape_or_hide() {
    let (_d, st) = store("keys");
    for bad in [
        "",
        "/abs",
        "a//b",
        "a/./b",
        "../x",
        "a/..",
        "a/b/",
        "x\0y",
        "a/.tmp-123",
    ] {
        let err = st.put(&ctx(), bad, b"x").unwrap_err();
        assert!(err.is(ErrorKind::Invalid), "{bad:?}: {err:?}");
        assert!(st.get(&ctx(), bad).unwrap_err().is(ErrorKind::Invalid));
    }
    // A key is stored exactly where it says, and nothing leaves the root.
    st.put(&ctx(), "tables/a/b/c.json", b"x").unwrap();
    assert!(st.root().join("tables/a/b/c.json").is_file());
    let mut all = Vec::new();
    files_under(st.root().parent().unwrap(), &mut all);
    assert!(all.iter().all(|p| p.starts_with(st.root())));
}

#[test]
fn file_store_list_is_a_string_prefix_and_skips_staging() {
    let (_d, st) = store("list");
    for k in ["p/1", "p/2/x", "pq/1", "q/1", "p0"] {
        st.put_if_absent(&ctx(), k, b"x").unwrap();
    }
    std::fs::write(st.root().join("p/.tmp-leftover"), b"half").unwrap();
    assert_eq!(st.list(&ctx(), "p/").unwrap(), ["p/1", "p/2/x"]);
    assert_eq!(
        st.list(&ctx(), "p").unwrap(),
        ["p/1", "p/2/x", "p0", "pq/1"]
    );
    assert_eq!(st.list(&ctx(), "").unwrap().len(), 5);
    assert!(st.list(&ctx(), "nothing/").unwrap().is_empty());
}

#[test]
fn file_store_writes_private_files() {
    let (_d, st) = store("perm");
    st.put_if_absent(&ctx(), "a/b", b"x").unwrap();
    st.put(&ctx(), "a/c", b"x").unwrap();
    for k in ["a/b", "a/c"] {
        let m = std::fs::metadata(st.root().join(k)).unwrap();
        assert_eq!(m.permissions().mode() & 0o777, 0o600, "{k}");
    }
    let m = std::fs::metadata(st.root().join("a")).unwrap();
    assert_eq!(m.permissions().mode() & 0o777, 0o700);
}

#[test]
fn a_table_on_disk_persists_and_holds_no_plaintext() {
    let (d, st) = store("table");
    let tb = busy_table(Arc::new(st.clone()));
    let want = tb.scan(&ctx(), "").unwrap();
    drop(tb);
    // A new process would open the same directory: a new store and handle.
    let again = open_on(
        Arc::new(FileStore::new(st.root()).unwrap()),
        "orders",
        Options::default(),
    )
    .unwrap();
    assert_eq!(again.scan(&ctx(), "").unwrap(), want);

    let mut files = Vec::new();
    files_under(d.path(), &mut files);
    assert!(files.len() > 5);
    for f in &files {
        let b = std::fs::read(f).unwrap();
        assert!(
            b.starts_with(&runi_seal::MAGIC),
            "{} is not sealed",
            f.display()
        );
        assert_eq!(leaks(&b), None, "{} leaks plaintext", f.display());
    }
    // Control: a plaintext file on disk is seen by the same check.
    let planted = d.path().join("planted");
    std::fs::write(&planted, MARKER).unwrap();
    assert_eq!(
        leaks(&std::fs::read(&planted).unwrap()),
        Some("payload marker")
    );
}

#[test]
fn a_flipped_byte_on_disk_is_refused() {
    let (_d, st) = store("flip");
    let tb = open_on(Arc::new(st.clone()), "orders", Options::default()).unwrap();
    put1(&tb, "a", MARKER);
    let k = st
        .list(&ctx(), "tables/acme/orders/data/")
        .unwrap()
        .remove(0);
    let p = st.root().join(&k);
    let mut b = std::fs::read(&p).unwrap();
    let i = b.len() - 1;
    b[i] ^= 0x80;
    std::fs::write(&p, &b).unwrap();
    let fresh = open_on(Arc::new(st.clone()), "orders", Options::default()).unwrap();
    assert!(fresh.scan(&ctx(), "").unwrap_err().is(ErrorKind::Corrupt));
    // And a plaintext file planted as a log entry is refused.
    std::fs::write(st.root().join(log_key(2)), br#"{"version":2,"parent":1}"#).unwrap();
    assert!(fresh.version(&ctx()).unwrap_err().is(ErrorKind::Corrupt));
}

#[test]
fn concurrent_writers_on_disk_commit_exactly_once() {
    let (_d, st) = store("writers");
    let st: Arc<dyn Store> = Arc::new(st);
    let vs: Vec<i64> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..6)
            .map(|i| {
                let st = st.clone();
                s.spawn(move || {
                    let tb = open_on(st, "orders", Options::default().max_attempts(64)).unwrap();
                    put1(&tb, &format!("k{i}"), b"v")
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let mut sorted = vs.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, [1, 2, 3, 4, 5, 6]);
    let tb = open_on(st, "orders", Options::default()).unwrap();
    assert_eq!(tb.scan(&ctx(), "").unwrap().len(), 6);
}
