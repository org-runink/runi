// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! New here: an unknown-outcome `put_if_absent(_log/<n>)` whose retry sees
//! `Exists` for the writer's OWN commit. The fault store applies the write,
//! then answers the way a client does whose first response was lost and whose
//! retry met the object it had just created: `Exists`.

use std::sync::atomic::{AtomicBool, Ordering};

use super::*;

/// Applies the next `_log/` create, then reports `Exists` once (the lost
/// response followed by a retry that finds the writer's own object).
/// With `hide_readback`, `get` of that log key fails afterwards, so the
/// read-back cannot tell whose entry it is.
struct LostResponse {
    inner: Arc<MemStore>,
    armed: AtomicBool,
    hide_readback: bool,
    tripped: Mutex<Option<String>>,
}

impl LostResponse {
    fn new(inner: &Arc<MemStore>, hide_readback: bool) -> Arc<Self> {
        Arc::new(LostResponse {
            inner: inner.clone(),
            armed: AtomicBool::new(false),
            hide_readback,
            tripped: Mutex::new(None),
        })
    }
    fn arm(&self) {
        self.armed.store(true, Ordering::SeqCst);
    }
}

impl Store for LostResponse {
    fn put(&self, ctx: &Context, key: &str, data: &[u8]) -> Result<()> {
        self.inner.put(ctx, key, data)
    }
    fn put_if_absent(&self, ctx: &Context, key: &str, data: &[u8]) -> Result<()> {
        if key.contains("_log/") && self.armed.swap(false, Ordering::SeqCst) {
            self.inner.put_if_absent(ctx, key, data)?; // applied
            *self.tripped.lock().unwrap_or_else(PoisonError::into_inner) = Some(key.to_owned());
            return self.inner.put_if_absent(ctx, key, data); // the retry: Exists
        }
        self.inner.put_if_absent(ctx, key, data)
    }
    fn get(&self, ctx: &Context, key: &str) -> Result<Vec<u8>> {
        let hidden = self.tripped.lock().unwrap_or_else(PoisonError::into_inner);
        if self.hide_readback && hidden.as_deref() == Some(key) {
            return Err(err_io());
        }
        drop(hidden);
        self.inner.get(ctx, key)
    }
    fn list(&self, ctx: &Context, prefix: &str) -> Result<Vec<String>> {
        self.inner.list(ctx, prefix)
    }
    fn delete(&self, ctx: &Context, key: &str) -> Result<()> {
        self.inner.delete(ctx, key)
    }
}

fn setup(hide: bool, opts: Options) -> (Table, Arc<MemStore>, Arc<LostResponse>) {
    let ms = mem();
    let fs = LostResponse::new(&ms, hide);
    let tb = open_on(fs.clone(), "orders", opts).expect("open");
    (tb, ms, fs)
}

fn data_files(ms: &MemStore) -> Vec<String> {
    ms.list(&ctx(), "tables/acme/orders/data/").expect("list")
}

fn log_versions(ms: &MemStore) -> Vec<String> {
    ms.list(&ctx(), "tables/acme/orders/_log/").expect("list")
}

/// Every referenced data file exists and the log is dense 1..=head.
fn assert_sound(tb: &Table, ms: &MemStore, head: i64) {
    assert_eq!(tb.version(&ctx()).unwrap(), head);
    let logs = log_versions(ms);
    assert_eq!(logs.len() as i64, head, "log must be dense: {logs:?}");
    for v in 1..=head {
        assert!(
            logs.contains(&log_key(v)),
            "v{v} missing from the log: {logs:?}"
        );
    }
    // Reading every live row proves every referenced data file is present.
    tb.scan(&ctx(), "").expect("every live file is readable");
}

#[test]
fn append_whose_own_log_write_is_retried_commits_once() {
    let (tb, ms, fs) = setup(false, Options::default());
    put1(&tb, "seed", b"0");
    fs.arm();
    let v = tb
        .put(&ctx(), &[row("k", b"mine")])
        .expect("own commit is a success");
    assert_eq!(v, 2, "committed once, at the version it wrote");
    assert_sound(&tb, &ms, 2);
    assert_eq!(data_files(&ms).len(), 2, "the committed data file is kept");
    let (rec, ok) = tb.get(&ctx(), "k").unwrap();
    assert!(ok);
    assert_eq!(rec.payload, b"mine");
    // A later commit continues densely.
    assert_eq!(put1(&tb, "after", b"1"), 3);
    assert_sound(&tb, &ms, 3);
}

#[test]
fn compact_whose_own_log_write_is_retried_is_not_a_conflict() {
    let (tb, ms, fs) = setup(false, Options::default().compaction(1 << 20, 0.0));
    for k in ["a", "b", "c"] {
        put1(&tb, k, k.as_bytes());
    }
    fs.arm();
    let r = tb.compact(&ctx()).expect("own compaction is a success");
    assert_eq!(r.version, 4);
    assert_eq!((r.removed, r.added), (3, 1));
    assert_sound(&tb, &ms, 4);
    assert_eq!(
        tb.latest(&ctx()).unwrap().s.files.len(),
        1,
        "one compacted file live"
    );
    assert_eq!(data_files(&ms).len(), 4, "old files stay until vacuum");
    assert_eq!(tb.scan(&ctx(), "").unwrap().len(), 3);
}

#[test]
fn remove_only_compaction_whose_own_log_write_is_retried_is_not_a_conflict() {
    let (tb, ms, fs) = setup(false, Options::default().compaction(1 << 20, 0.0));
    put1(&tb, "k", b"v");
    tb.delete(&ctx(), &["k"]).unwrap();
    fs.arm();
    let r = tb.compact(&ctx()).expect("own remove is a success");
    assert_eq!(r.version, 3);
    assert_eq!((r.removed, r.added), (2, 0));
    assert_sound(&tb, &ms, 3);
    assert!(tb.latest(&ctx()).unwrap().s.files.is_empty());
    assert!(tb.scan(&ctx(), "").unwrap().is_empty());
}

#[test]
fn a_genuine_race_still_loses_and_redrives() {
    let ms = mem();
    let a = orders(&ms, Options::default());
    let b = orders(&ms, Options::default());
    put1(&a, "seed", b"0");
    // `a` is at the head it just won; `b` commits v2 behind its back.
    assert_eq!(put1(&b, "theirs", b"1"), 2);
    let s = a.latest(&ctx()).unwrap();
    drop(s);
    // attempt_commit against a stale head: another writer's entry holds v2.
    let stale = std::sync::Arc::new(crate::log::State::at(
        1,
        1,
        a.latest(&ctx()).unwrap().s.files.clone(),
    ));
    let fe = a
        .write_data_file(
            &ctx(),
            &crate::table::rows_to_data(&[row("mine", b"x")], 5).unwrap(),
        )
        .unwrap();
    let act = crate::table::Action {
        op: crate::log::OP_APPEND,
        add: vec![fe],
        ..Default::default()
    };
    assert!(
        a.attempt_commit(&ctx(), &act, &stale, &mut false)
            .unwrap()
            .is_none(),
        "a foreign entry at the version is a lost race"
    );
    // The public path re-drives onto the next version.
    assert_eq!(put1(&a, "mine2", b"y"), 3);
    assert_eq!(a.scan(&ctx(), "").unwrap().len(), 3);
}

#[test]
fn unreadable_readback_is_an_error_and_deletes_nothing() {
    let (tb, ms, fs) = setup(true, Options::default().max_attempts(3));
    put1(&tb, "seed", b"0");
    fs.arm();
    let err = tb.put(&ctx(), &[row("k", b"mine")]).unwrap_err();
    assert!(err.is(ErrorKind::Store), "{err:?}");
    assert_eq!(
        data_files(&ms).len(),
        2,
        "the entry may have landed: keep its file"
    );
    assert_eq!(log_versions(&ms).len(), 2);
}

#[test]
fn guard_never_deletes_after_exists_was_seen() {
    let (tb, ms, _fs) = setup(false, Options::default());
    let fe = tb
        .write_data_file(
            &ctx(),
            &crate::table::rows_to_data(&[row("k", b"v")], 5).unwrap(),
        )
        .unwrap();
    let a = crate::table::Action {
        op: crate::log::OP_APPEND,
        add: vec![fe],
        ..Default::default()
    };
    tb.delete_unreferenced(&ctx(), &a, true);
    assert_eq!(
        data_files(&ms).len(),
        1,
        "Exists seen: nothing may be deleted"
    );
    tb.delete_unreferenced(&ctx(), &a, false);
    assert!(
        data_files(&ms).is_empty(),
        "no Exists seen: provably unreferenced"
    );
}

/// The flag must survive the Err path: an unreadable read-back is an error,
/// yet Exists WAS seen, so a cleanup filter that lists `Store` must still keep
/// the data. Fails if `saw_exists` is only set on `Ok(None)`.
#[test]
fn exists_seen_flag_survives_an_unreadable_readback() {
    let (tb, ms, fs) = setup(true, Options::default().max_attempts(2));
    put1(&tb, "seed", b"0");
    let fe = tb
        .write_data_file(
            &ctx(),
            &crate::table::rows_to_data(&[row("k", b"v")], 5).unwrap(),
        )
        .unwrap();
    let a = crate::table::Action {
        op: crate::log::OP_APPEND,
        add: vec![fe],
        ..Default::default()
    };
    fs.arm();
    let (r, saw_exists) = tb.commit_tracked(&ctx(), &a);
    assert!(r.unwrap_err().is(ErrorKind::Store));
    assert!(
        saw_exists,
        "Exists was observed before the read-back failed"
    );
    // A cleanup filter that DOES list Store would call this; nothing may go.
    tb.delete_unreferenced(&ctx(), &a, saw_exists);
    assert_eq!(data_files(&ms).len(), 2, "committed data file must be kept");
}
