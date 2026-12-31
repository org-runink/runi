// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Store-call accounting for the read and commit paths (the linear-replay test
//! is in tests/alloc.rs, which owns a counting allocator).

use std::collections::HashMap;

use super::*;
use crate::log::FileEntry;

/// countingStore — counts store calls by kind of key.
pub(crate) struct CountingStore {
    inner: Arc<dyn Store>,
    pub(crate) listed: AtomicI64,
    pub(crate) log_read: AtomicI64,
    pub(crate) obj_read: AtomicI64,
}

impl CountingStore {
    pub(crate) fn new(inner: Arc<dyn Store>) -> Arc<Self> {
        Arc::new(CountingStore {
            inner,
            listed: AtomicI64::new(0),
            log_read: AtomicI64::new(0),
            obj_read: AtomicI64::new(0),
        })
    }
}

impl Store for CountingStore {
    fn put(&self, ctx: &Context, k: &str, d: &[u8]) -> Result<()> {
        self.inner.put(ctx, k, d)
    }
    fn put_if_absent(&self, ctx: &Context, k: &str, d: &[u8]) -> Result<()> {
        self.inner.put_if_absent(ctx, k, d)
    }
    fn delete(&self, ctx: &Context, k: &str) -> Result<()> {
        self.inner.delete(ctx, k)
    }
    fn list(&self, ctx: &Context, p: &str) -> Result<Vec<String>> {
        self.listed.fetch_add(1, Ordering::SeqCst);
        self.inner.list(ctx, p)
    }
    fn get(&self, ctx: &Context, k: &str) -> Result<Vec<u8>> {
        self.obj_read.fetch_add(1, Ordering::SeqCst);
        if k.contains("/_log/") {
            self.log_read.fetch_add(1, Ordering::SeqCst);
        }
        self.inner.get(ctx, k)
    }
}

#[test]
fn commit_does_not_re_read_the_log() {
    let cs = CountingStore::new(mem());
    let tb = open_on(cs.clone(), "events", Options::default()).unwrap();
    put1(&tb, "k0", b"v");
    let after_first = cs.listed.load(Ordering::SeqCst);
    for i in 1..50 {
        put1(&tb, &format!("k{i}"), b"v");
    }
    assert_eq!(cs.listed.load(Ordering::SeqCst), after_first);
    assert_eq!(tb.version(&ctx()).unwrap(), 50);
}

#[test]
fn a_speculative_commit_that_loses_falls_back_to_the_head() {
    let ms = mem();
    let a = open_on(ms.clone(), "events", Options::default()).unwrap();
    let b = open_on(ms.clone(), "events", Options::default()).unwrap();
    put1(&a, "a", b"1");
    assert_eq!(put1(&b, "b", b"2"), 2);
    assert_eq!(put1(&a, "c", b"3"), 3);
    let got = a.scan(&ctx(), "").unwrap();
    let want: HashMap<&str, &str> = [("a", "1"), ("b", "2"), ("c", "3")].into();
    assert_eq!(got.len(), want.len());
    for r in got {
        assert_eq!(r.payload, want[r.key.as_str()].as_bytes());
    }
}

#[test]
fn after_losing_a_guess_the_next_commit_reads_the_head() {
    let cs = CountingStore::new(mem());
    let a = open_on(cs.clone(), "events", Options::default()).unwrap();
    let b = open_on(cs.clone(), "events", Options::default()).unwrap();
    put1(&a, "a", b"1");
    put1(&b, "b", b"2");
    let before = cs.listed.load(Ordering::SeqCst);
    put1(&a, "c", b"3");
    assert_ne!(cs.listed.load(Ordering::SeqCst), before);
}

#[test]
fn a_cold_read_replays_only_past_the_checkpoint() {
    let ms = mem();
    let tb = open_on(
        ms.clone(),
        "events",
        Options::default().checkpoint_interval(10),
    )
    .unwrap();
    for i in 0..25 {
        put1(&tb, &format!("k{i:02}"), b"v");
    }
    let cs = CountingStore::new(ms);
    let cold = open_on(cs.clone(), "events", Options::default()).unwrap();
    assert_eq!(cold.scan(&ctx(), "").unwrap().len(), 25);
    assert_eq!(cs.log_read.load(Ordering::SeqCst), 5);
}

fn fill_in_key_order(tb: &Table, commits: usize) {
    for i in 0..commits {
        let rows: Vec<Row> = (0..5)
            .map(|j| row(&format!("k{:03}", i * 5 + j), b"v"))
            .collect();
        tb.put(&ctx(), &rows).unwrap();
    }
}

#[test]
fn merge_returns_winners_in_first_appearance_order() {
    let (tb, _) = new_table(Options::default());
    fill_in_key_order(&tb, 20);
    let snap = tb.latest(&ctx()).unwrap();
    let files: Vec<&FileEntry> = snap.s.sorted_files().iter().collect();
    let winners = tb.merge(&ctx(), &files, |_| true).unwrap();
    assert_eq!(winners.len(), 100);
    assert!(winners.windows(2).all(|w| w[0].key <= w[1].key));
    let mut seen = std::collections::HashSet::new();
    assert!(winners.iter().all(|w| seen.insert(w.key.clone())));
}

#[test]
fn merge_keeps_the_newest_row_of_each_key() {
    let mut r = Rng::new(7 << 32 | 11);
    let (tb, _) = new_table(Options::default());
    let mut want = HashMap::new();
    for i in 0..40 {
        let mut rows = Vec::new();
        for j in 0..3 {
            let k = format!("k{}", r.intn(15));
            let v = format!("v{}", i * 3 + j);
            rows.push(row(&k, v.as_bytes()));
            want.insert(k, v);
        }
        tb.put(&ctx(), &rows).unwrap();
    }
    let got = tb.scan(&ctx(), "").unwrap();
    assert_eq!(got.len(), want.len());
    assert!(got.windows(2).all(|w| w[0].key < w[1].key));
    for rec in got {
        assert_eq!(rec.payload, want[&rec.key].as_bytes());
    }
}

#[test]
fn a_scan_reads_each_live_file_once() {
    let ms = mem();
    let tb = open_on(ms.clone(), "events", Options::default()).unwrap();
    const FILES: i64 = 12;
    fill_in_key_order(&tb, FILES as usize);
    let cs = CountingStore::new(ms);
    let reader = open_on(cs.clone(), "events", Options::default()).unwrap();
    reader.scan(&ctx(), "").unwrap();
    let data_reads = cs.obj_read.load(Ordering::SeqCst) - cs.log_read.load(Ordering::SeqCst);
    assert!(
        // 12 data files + the _checkpoint/_last hint + one checkpoint object
        // (10-version interval) + the group-marker probe every plain read now
        // makes (one GET, NotFound for an ungrouped table).
        data_reads <= FILES + 3,
        "{data_reads} non-log reads for {FILES} files"
    );
}

#[test]
fn commit_stops_when_the_caller_cancels_during_backoff() {
    let ms = mem();
    let tb = orders(&ms, TestClock::new().opts().max_attempts(20));
    put1(&tb, "seed", b"0");
    let (cctx, cancel) = ctx().with_cancel();
    let n = Arc::new(AtomicI64::new(0));
    ms.set_fail_put_if_absent(hook(move |key| {
        if key.contains("_log/") {
            if n.fetch_add(1, Ordering::SeqCst) + 1 == 2 {
                cancel.cancel(); // 1 was the guess; this one is inside the retry loop
            }
            return Err(Error::exists(key));
        }
        Ok(())
    }));
    let err = tb.put(&cctx, &[row("x", b"1")]).unwrap_err();
    assert!(err.is(ErrorKind::Canceled), "{err:?}");
}
