// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Multi-table atomic commit: atomicity under injected
//! failure at every step, concurrent writers, reader consistency at every
//! seq, idempotent retry, compatibility, determinism, decoder fuzzing and
//! redaction. Randomised tests print their seed.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use runi_context::Context;

use super::{ctx, kek, mem, open_on, sealed};
use crate::log::LogEntry;
use crate::mt_record::{GroupCheckpoint, TxRecord};
use crate::obs;
use crate::{Error, ErrorKind, Group, MemStore, Options, Result, Row, SealingStore, Store, Table};

// ── fault-injecting store ───────────────────────────────────────────────────

/// Fails the n-th store call. `after`: a mutating call is performed first and
/// then reported as failed (an ambiguous failure: the write landed). Once it
/// has fired the store is dead, as if the writer crashed.
struct FaultStore {
    inner: Arc<MemStore>,
    ops: AtomicUsize,
    fail_at: usize,
    after: bool,
    dead: AtomicBool,
}

impl FaultStore {
    fn new(inner: Arc<MemStore>, fail_at: usize, after: bool) -> Arc<FaultStore> {
        Arc::new(FaultStore {
            inner,
            ops: AtomicUsize::new(0),
            fail_at,
            after,
            dead: AtomicBool::new(false),
        })
    }

    fn step(&self, mutating: bool) -> std::result::Result<bool, Error> {
        if self.dead.load(Ordering::SeqCst) {
            return Err(Error::new(ErrorKind::Store, "injected: writer is dead"));
        }
        let n = self.ops.fetch_add(1, Ordering::SeqCst);
        if n == self.fail_at {
            self.dead.store(true, Ordering::SeqCst);
            if self.after && mutating {
                return Ok(true); // perform, then fail
            }
            return Err(Error::new(
                ErrorKind::Store,
                "injected: failure before the call",
            ));
        }
        Ok(false)
    }

    fn fail_after(&self) -> Error {
        Error::new(ErrorKind::Store, "injected: failure after the call landed")
    }
}

impl Store for FaultStore {
    fn put(&self, ctx: &Context, key: &str, data: &[u8]) -> Result<()> {
        let fail = self.step(true)?;
        self.inner.put(ctx, key, data)?;
        if fail { Err(self.fail_after()) } else { Ok(()) }
    }
    fn put_if_absent(&self, ctx: &Context, key: &str, data: &[u8]) -> Result<()> {
        let fail = self.step(true)?;
        let r = self.inner.put_if_absent(ctx, key, data);
        if fail && r.is_ok() {
            Err(self.fail_after())
        } else {
            r
        }
    }
    fn get(&self, ctx: &Context, key: &str) -> Result<Vec<u8>> {
        self.step(false)?;
        self.inner.get(ctx, key)
    }
    fn list(&self, ctx: &Context, prefix: &str) -> Result<Vec<String>> {
        self.step(false)?;
        self.inner.list(ctx, prefix)
    }
    fn delete(&self, ctx: &Context, key: &str) -> Result<()> {
        let fail = self.step(true)?;
        self.inner.delete(ctx, key)?;
        if fail { Err(self.fail_after()) } else { Ok(()) }
    }
}

// ── helpers ─────────────────────────────────────────────────────────────────

fn grp(st: Arc<dyn Store>, every: i64) -> Group {
    Group::open_arc(
        st,
        Arc::new(kek()),
        "acme",
        "g",
        Options::default()
            .checkpoint_interval(every)
            .max_attempts(400),
    )
    .expect("open group")
}

/// Table a has pre-group history (v1); a, b, c are adopted; one seed tx.
/// Afterwards (each adoption consumes one version as a fence) a is at v3, b at v2, c at v1, group seq 2.
fn scenario(every: i64) -> Arc<MemStore> {
    let st = mem();
    let a = open_on(st.clone(), "a", Options::default()).expect("a");
    a.put(&ctx(), &[Row::new("old", "x")]).expect("old history");
    let g = grp(st.clone(), every);
    g.adopt(&ctx(), &["a", "b", "c"], true).expect("adopt");
    let mut tx = g.begin().expect("begin");
    tx.put("a", &[Row::new("seed", "0")]).expect("put");
    tx.put("b", &[Row::new("seed", "0")]).expect("put");
    tx.commit(&ctx()).expect("seed commit");
    st
}

fn t1(g: &Group) -> Result<crate::Committed> {
    let mut tx = g.begin()?;
    tx.idempotency_key("req-1");
    for t in ["a", "b", "c"] {
        tx.put(t, &[Row::new("t1", "v")])?;
    }
    tx.commit(&ctx())
}

fn visible(g: &Group) -> usize {
    let snap = g.latest(&ctx()).expect("latest");
    ["a", "b", "c"]
        .iter()
        .filter(|t| snap.get(&ctx(), t, "t1").expect("get").1)
        .count()
}

fn versions(g: &Group) -> Vec<i64> {
    let snap = g.latest(&ctx()).expect("latest");
    ["a", "b", "c"]
        .iter()
        .map(|t| snap.table_version(t).expect("member"))
        .collect()
}

// ── atomicity at every step ─────────────────────────────────────────────────

#[test]
fn kill_at_every_step_leaves_all_or_nothing_and_retry_applies_once() {
    // Count the store calls of one clean commit.
    let st = scenario(2);
    let probe = FaultStore::new(st.clone(), usize::MAX, false);
    t1(&grp(probe.clone(), 2)).expect("clean commit");
    let total = probe.ops.load(Ordering::SeqCst);
    assert!(
        total > 8,
        "a commit touches the store several times, got {total}"
    );

    for after in [false, true] {
        for n in 0..=total {
            let st = scenario(2);
            let fs = FaultStore::new(st.clone(), n, after);
            let first = t1(&grp(fs, 2));
            // Recovery: a fresh handle on the same store, no faults.
            let g2 = grp(st.clone(), 2);
            let seen = visible(&g2);
            assert!(
                seen == 0 || seen == 3,
                "partial commit visible ({seen}/3) after kill at step {n} (after={after}); reproduce: cargo test -p runi-barn kill_at_every_step"
            );
            if first.is_ok() {
                assert_eq!(
                    seen, 3,
                    "an Ok commit must be visible (step {n}, after={after})"
                );
            }
            let before = versions(&g2);
            // The retry (same idempotency key, a NEW transaction object).
            let again = t1(&g2).expect("retry after crash");
            assert_eq!(
                visible(&g2),
                3,
                "retry must make it visible (step {n}, after={after})"
            );
            let v = versions(&g2);
            if seen == 3 {
                assert!(
                    again.replayed,
                    "already landed: the retry must be a no-op (step {n})"
                );
                assert_eq!(
                    v, before,
                    "rerun of the same key double-applied (step {n}, after={after})"
                );
            } else {
                assert_eq!(v, vec![before[0] + 1, before[1] + 1, before[2] + 1]);
            }
            assert_eq!(
                v,
                vec![4, 3, 2],
                "exactly one version per table (step {n}, after={after})"
            );
            // Single-table readers agree once rolled forward.
            let a = open_on(st.clone(), "a", Options::default()).expect("a");
            assert!(a.get(&ctx(), "t1").expect("get").1);
            assert_eq!(a.version(&ctx()).expect("v"), 4);
        }
    }
}

#[test]
fn committing_the_same_tx_twice_is_a_noop() {
    let st = scenario(0);
    let g = grp(st, 0);
    let mut tx = g.begin().expect("begin");
    tx.put("a", &[Row::new("k", "v")]).expect("put");
    let c1 = tx.commit(&ctx()).expect("commit");
    let c2 = tx.commit(&ctx()).expect("again");
    assert_eq!(c1, c2);
    assert_eq!(g.seq(&ctx()).expect("seq"), 3);
}

// ── concurrency ─────────────────────────────────────────────────────────────

#[test]
fn concurrent_writers_on_overlapping_tables_lose_no_update() {
    let st = scenario(5);
    let g = grp(st.clone(), 5);
    let sets: [&[&str]; 4] = [&["a", "b"], &["b", "c"], &["a", "c"], &["a", "b", "c"]];
    let per = 12usize;
    let committed = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for (w, set) in sets.iter().enumerate() {
            let (g, committed) = (&g, &committed);
            s.spawn(move || {
                for i in 0..per {
                    let mut tx = g.begin().expect("begin");
                    for t in *set {
                        tx.put(t, &[Row::new(format!("w{w}-{i}"), "v")])
                            .expect("put");
                    }
                    let c = tx.commit(&ctx()).expect("commit");
                    committed.lock().expect("lock").push((w, i, c));
                }
            });
        }
    });
    let all = committed.into_inner().expect("lock");
    assert_eq!(all.len(), 4 * per);
    // Unique, and no seq reused.
    let mut seqs: Vec<i64> = all.iter().map(|(_, _, c)| c.seq).collect();
    seqs.sort_unstable();
    seqs.dedup();
    assert_eq!(seqs.len(), 4 * per, "two transactions share a seq");
    // Per-table versions are dense in seq order: linearizable outcome.
    for t in ["a", "b", "c"] {
        let mut vs: Vec<(i64, i64)> = all
            .iter()
            .filter_map(|(_, _, c)| {
                c.versions
                    .iter()
                    .find(|(n, _)| n == t)
                    .map(|(_, v)| (c.seq, *v))
            })
            .collect();
        vs.sort_unstable();
        for w in vs.windows(2) {
            assert_eq!(
                w[1].1,
                w[0].1 + 1,
                "table {t}: versions not dense in seq order"
            );
        }
    }
    // Nothing lost: every row of every committed tx is present.
    let snap = g.latest(&ctx()).expect("latest");
    for (w, i, c) in &all {
        for (t, _) in &c.versions {
            assert!(
                snap.get(&ctx(), t, &format!("w{w}-{i}")).expect("get").1,
                "lost update: w{w}-{i} missing from {t}"
            );
        }
    }
    // The audit shows no void record among all-append transactions.
    assert!(
        g.audit(&ctx())
            .expect("audit")
            .records
            .iter()
            .all(|r| r.void_reason.is_none())
    );
}

#[test]
fn racing_the_same_idempotency_key_applies_once() {
    let st = scenario(0);
    let g = grp(st, 0);
    let res = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..4 {
            let (g, res) = (&g, &res);
            s.spawn(move || {
                let c = t1(g).expect("commit");
                res.lock().expect("lock").push(c);
            });
        }
    });
    let res = res.into_inner().expect("lock");
    assert!(
        res.iter().all(|c| c.seq == res[0].seq),
        "all callers see the one commit"
    );
    assert_eq!(res.iter().filter(|c| !c.replayed).count(), 1);
    assert_eq!(versions(&g), vec![4, 3, 2]);
}

// ── reader consistency at every seq ─────────────────────────────────────────

#[test]
fn every_seq_is_an_atomic_cut() {
    let st = scenario(3);
    let g = grp(st, 3);
    for i in 0..15 {
        let mut tx = g.begin().expect("begin");
        for t in ["a", "b", "c"] {
            tx.put(t, &[Row::new("m", format!("{i}"))]).expect("put");
        }
        tx.commit(&ctx()).expect("commit");
    }
    let head = g.seq(&ctx()).expect("seq");
    let mut last: Option<Vec<i64>> = None;
    for seq in 0..=head {
        let snap = g.snapshot(&ctx(), seq).expect("snapshot");
        if seq < 2 {
            continue; // before the seed tx the tables may not be members yet
        }
        let vals: Vec<Option<Vec<u8>>> = ["a", "b", "c"]
            .iter()
            .map(|t| {
                let (r, f) = snap.get(&ctx(), t, "m").expect("get");
                f.then_some(r.payload)
            })
            .collect();
        assert!(
            vals.windows(2).all(|w| w[0] == w[1]),
            "torn cut at seq {seq}: {vals:?}"
        );
        let vs: Vec<i64> = ["a", "b", "c"]
            .iter()
            .map(|t| snap.table_version(t).expect("m"))
            .collect();
        if let Some(l) = &last {
            assert!(
                vs.iter().zip(l).all(|(n, o)| n - o <= 1 && n >= o),
                "versions jumped at seq {seq}"
            );
        }
        last = Some(vs);
    }
    assert!(
        g.snapshot(&ctx(), head + 1)
            .unwrap_err()
            .is(ErrorKind::NoVersion)
    );
}

// ── compatibility ───────────────────────────────────────────────────────────

#[test]
fn adopted_table_keeps_history_and_old_readers_read_it() {
    let st = mem();
    let a = open_on(st.clone(), "a", Options::default()).expect("a");
    a.put(&ctx(), &[Row::new("old", "1")]).expect("put");
    let old_key = a.log_key(1);
    let old_bytes = st.get(&ctx(), &old_key).expect("old log");
    let g = grp(st.clone(), 0);
    g.adopt(&ctx(), &["a"], true).expect("adopt");
    g.adopt(&ctx(), &["a"], true).expect("adopt is idempotent");
    let mut tx = g.begin().expect("begin");
    tx.put("a", &[Row::new("new", "2")]).expect("put");
    let c = tx.commit(&ctx()).expect("commit");
    assert_eq!(
        c.versions,
        vec![("a".to_owned(), 3)],
        "history kept: v1, fence v2, then v3"
    );
    // The pre-adoption object is untouched.
    assert_eq!(st.get(&ctx(), &old_key).expect("still there"), old_bytes);
    // A plain table handle (an old reader) reads the whole table.
    let plain = open_on(st.clone(), "a", Options::default()).expect("plain");
    assert_eq!(plain.version(&ctx()).expect("v"), 3);
    assert_eq!(plain.scan(&ctx(), "").expect("scan").len(), 2);
    // The materialised entry is byte-for-byte the existing log format.
    let raw = crate::tests::unsealed(
        &plain.log_key(3),
        &st.get(&ctx(), &plain.log_key(3)).expect("log 2"),
    );
    let text = String::from_utf8(raw.clone()).expect("utf8");
    assert!(
        text.starts_with("{\"version\":3,\"parent\":2,\"ts\":"),
        "{text}"
    );
    assert!(text.ends_with("\"op\":\"append\"}"), "{text}");
    LogEntry::from_json(&raw).expect("parses with the existing decoder");
    // Direct commits on a member are refused with the stable code.
    let e = plain.put(&ctx(), &[Row::new("x", "y")]).unwrap_err();
    assert!(e.to_string().contains("BARN-MT-004"), "{e}");
    assert!(
        plain
            .vacuum(&ctx(), crate::MIN_RETENTION)
            .unwrap_err()
            .to_string()
            .contains("BARN-MT-004")
    );
}

#[test]
fn a_table_of_another_group_is_refused() {
    let st = mem();
    grp(st.clone(), 0)
        .adopt(&ctx(), &["a"], true)
        .expect("adopt");
    let other =
        Group::open_arc(st, Arc::new(kek()), "acme", "other", Options::default()).expect("open");
    let e = other.adopt(&ctx(), &["a"], true).unwrap_err();
    assert!(e.to_string().contains("BARN-MT-016"), "{e}");
}

#[test]
fn group_objects_are_sealed_and_bound_to_their_key() {
    let st = scenario(0);
    let keys = st.list(&ctx(), "groups/acme/g/_tx/").expect("list");
    assert_eq!(keys.len(), 2);
    let body = st.get(&ctx(), &keys[0]).expect("get");
    assert!(
        !String::from_utf8_lossy(&body).contains("participants"),
        "record stored in plaintext"
    );
    // Moving a sealed record to another seq fails to open.
    let g = grp(st.clone(), 0);
    let copy = st.get(&ctx(), &keys[0]).expect("get");
    st.overwrite(&keys[1], &copy);
    let e = g
        .latest(&ctx())
        .expect_err("moved record must not be served");
    assert!(e.is(ErrorKind::Corrupt), "{e}");
}

#[test]
fn sealing_store_mode_works_and_the_store_sees_plain_objects() {
    let st = mem();
    let g = Group::open_on_sealing_store(
        Arc::clone(&st) as Arc<MemStore>,
        "acme",
        "g",
        Options::default(),
    );
    // MemStore is a SealingStore; Arc<MemStore> too.
    fn assert_sealing<S: SealingStore>(_: &S) {}
    assert_sealing(&st);
    let g = g.expect("open");
    g.adopt(&ctx(), &["a", "b"], true).expect("adopt");
    let mut tx = g.begin().expect("begin");
    tx.put("a", &[Row::new("k", "1")]).expect("put");
    tx.put("b", &[Row::new("k", "2")]).expect("put");
    tx.commit(&ctx()).expect("commit");
    let snap = g.latest(&ctx()).expect("latest");
    assert_eq!(snap.get(&ctx(), "b", "k").expect("get").0.payload, b"2");
    let keys = st.list(&ctx(), "groups/acme/g/_tx/").expect("list");
    let body = st.get(&ctx(), &keys[1]).expect("get");
    assert!(String::from_utf8_lossy(&body).starts_with("{\"fmt\":\"mt1\""));
    // A table handle in the same mode reads the rolled-forward log.
    let t = Table::open_on_sealing_store(
        Arc::clone(&st) as Arc<MemStore>,
        "acme",
        "a",
        Options::default(),
    )
    .expect("t");
    assert_eq!(t.get(&ctx(), "k").expect("get").0.payload, b"1");
}

// ── roll-forward, determinism, checkpoints, void ────────────────────────────

#[test]
fn a_crash_after_the_record_is_completed_by_any_reader_byte_identically() {
    let st = scenario(0);
    let g = grp(st.clone(), 0);
    t1(&g).expect("commit");
    let a = open_on(st.clone(), "a", Options::default()).expect("a");
    let key = a.log_key(4);
    let original = crate::tests::unsealed(&key, &st.get(&ctx(), &key).expect("log 3"));
    // Simulate: the record landed but the committer died before materialising.
    st.delete(&ctx(), &key).expect("delete");
    st.delete(&ctx(), &a.log_key(4).replace("/a/", "/c/"))
        .expect("delete c");
    let g2 = grp(st.clone(), 0);
    let snap = g2.latest(&ctx()).expect("a reader rolls forward");
    assert!(snap.get(&ctx(), "a", "t1").expect("get").1);
    let rebuilt = crate::tests::unsealed(&key, &st.get(&ctx(), &key).expect("rebuilt"));
    assert_eq!(rebuilt, original, "roll-forward is not deterministic");
}

#[test]
fn replay_from_checkpoint_equals_full_replay() {
    let st = scenario(2);
    let g = grp(st.clone(), 2);
    for i in 0..9 {
        let mut tx = g.begin().expect("begin");
        tx.put("a", &[Row::new(format!("k{i}"), "v")]).expect("put");
        tx.put("c", &[Row::new(format!("k{i}"), "v")]).expect("put");
        tx.commit(&ctx()).expect("commit");
    }
    let cps = st.list(&ctx(), "groups/acme/g/_checkpoint/").expect("list");
    assert!(!cps.is_empty(), "checkpoints were written");
    let with = g.latest(&ctx()).expect("latest");
    let want: Vec<_> = ["a", "b", "c"]
        .iter()
        .map(|t| {
            (
                with.table_version(t),
                with.scan(&ctx(), t, "").expect("scan").len(),
            )
        })
        .collect();
    for k in &cps {
        st.delete(&ctx(), k).expect("delete");
    }
    let fresh = grp(st.clone(), 0);
    let without = fresh.latest(&ctx()).expect("full replay");
    let got: Vec<_> = ["a", "b", "c"]
        .iter()
        .map(|t| {
            (
                without.table_version(t),
                without.scan(&ctx(), t, "").expect("scan").len(),
            )
        })
        .collect();
    assert_eq!(want, got);
    // A corrupt checkpoint only costs replay.
    st.put(
        &ctx(),
        "groups/acme/g/_checkpoint/00000000000000000004.json",
        b"junk",
    )
    .expect("junk");
    assert_eq!(
        grp(st, 0)
            .latest(&ctx())
            .expect("latest")
            .table_version("a"),
        with.table_version("a")
    );
}

#[test]
fn a_void_record_is_ignored_kept_for_audit_and_never_visible() {
    let st = scenario(0);
    let g = grp(st.clone(), 0);
    let head = g.seq(&ctx()).expect("seq");
    // A record that loses a deterministic rule: it removes a file that is not live.
    let rec = TxRecord {
        seq: head + 1,
        txid: "ffff".into(),
        parent_seq: head,
        ts: 1,
        writer: "w".into(),
        idem: "void-key".into(),
        trace: "t".into(),
        participants: vec![crate::mt_record::Participant {
            table: "a".into(),
            op: "compact".into(),
            base_version: None,
            add: Vec::new(),
            remove: vec!["data/not-live.avro".into()],
        }],
    };
    let key = format!("groups/acme/g/_tx/{:020}.json", rec.seq);
    st.overwrite(&key, &sealed(&key, &rec.to_json()));
    let before = versions(&g);
    let audit = g.audit(&ctx()).expect("audit").records;
    assert_eq!(
        audit.last().expect("last").void_reason.as_deref(),
        Some("table \"a\": removes a file that is not live")
    );
    assert_eq!(versions(&g), before, "a void record changed a version");
    // The stream continues densely after it.
    let c = t1(&g).expect("commit after void");
    assert_eq!(c.seq, head + 2);
    assert_eq!(versions(&g), vec![4, 3, 2]);
}

#[test]
fn a_writer_outside_the_group_is_detected_not_masked() {
    let st = scenario(0);
    let g = grp(st.clone(), 0);
    // An old writer ignores the marker and commits v3 of `a` directly.
    let direct = open_on(st.clone(), "a", Options::default()).expect("a");
    let rogue = LogEntry {
        version: 4,
        parent: 3,
        ts: 5,
        writer: "rogue".into(),
        add: Vec::new(),
        remove: Vec::new(),
        op: "append".into(),
    };
    let key = direct.log_key(4);
    st.overwrite(&key, &sealed(&key, &rogue.to_json()));
    // The group commit stands (the record is the commit point); roll-forward
    // refuses to paper over the fork and says so.
    t1(&g).expect("the commit stands");
    assert!(
        obs::flight_recorder().join("\n").contains("BARN-MT-006"),
        "the divergence was not logged"
    );
}

// ── fuzz-style decoders ─────────────────────────────────────────────────────

struct Xs(u64);
impl Xs {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

#[test]
fn decoders_never_panic_on_random_or_mutated_bytes() {
    let seed = 0x9E37_79B9_7F4A_7C15u64
        ^ std::env::var("BARN_FUZZ_SEED")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(1);
    eprintln!(
        "fuzz seed {seed}; reproduce: BARN_FUZZ_SEED=<n> cargo test -p runi-barn decoders_never_panic"
    );
    let mut r = Xs(seed);
    let valid_rec = TxRecord {
        seq: 2,
        txid: "t".into(),
        parent_seq: 1,
        ts: 3,
        writer: "w".into(),
        idem: "i".into(),
        trace: "x".into(),
        participants: vec![crate::mt_record::Participant {
            table: "a".into(),
            op: "append".into(),
            base_version: None,
            ..Default::default()
        }],
    }
    .to_json();
    let valid_cp = GroupCheckpoint {
        seq: 1,
        ..Default::default()
    }
    .to_json();
    for _ in 0..20_000 {
        let len = (r.next() % 96) as usize;
        let rnd: Vec<u8> = (0..len).map(|_| r.next() as u8).collect();
        let _ = TxRecord::from_json(&rnd);
        let _ = GroupCheckpoint::from_json(&rnd);
        for base in [&valid_rec, &valid_cp] {
            let mut m = base.clone();
            for _ in 0..1 + r.next() % 4 {
                let i = (r.next() as usize) % m.len();
                m[i] = r.next() as u8;
            }
            if r.next().is_multiple_of(5) {
                m.truncate((r.next() as usize) % m.len());
            }
            let _ = TxRecord::from_json(&m);
            let _ = GroupCheckpoint::from_json(&m);
        }
    }
    // The unmutated forms still decode.
    assert!(TxRecord::from_json(&valid_rec).is_ok());
    assert!(GroupCheckpoint::from_json(&valid_cp).is_ok());
}

// ── invalid input, observability ────────────────────────────────────────────

#[test]
fn invalid_transactions_are_refused_with_stable_codes() {
    let st = scenario(0);
    let g = grp(st, 0);
    let mut tx = g.begin().expect("begin");
    assert!(
        tx.commit(&ctx())
            .unwrap_err()
            .to_string()
            .contains("BARN-MT-012")
    );
    let mut tx = g.begin().expect("begin");
    tx.put("nope", &[Row::new("k", "v")]).expect("put");
    assert!(
        tx.commit(&ctx())
            .unwrap_err()
            .to_string()
            .contains("BARN-MT-005")
    );
    let mut tx = g.begin().expect("begin");
    assert!(tx.put("a", &[Row::new("", "v")]).is_err(), "empty key");
    assert!(
        tx.put("../x", &[Row::new("k", "v")]).is_err(),
        "bad table name"
    );
}

#[test]
fn events_metrics_and_redaction() {
    let secret_payload = "SECRET-PAYLOAD-7f3a";
    let secret_key = "SECRET-KEY-91bc";
    let st = scenario(0);
    let g = grp(st.clone(), 0);
    let mut tx = g.begin().expect("begin");
    tx.put("a", &[Row::new(secret_key, secret_payload)])
        .expect("put");
    tx.put("nope", &[Row::new(secret_key, secret_payload)])
        .expect("put");
    let trace = tx.trace_id().to_owned();
    let _ = tx.commit(&ctx()); // BARN-MT-005 path
    // Store failure path.
    let fs = FaultStore::new(st.clone(), 3, true);
    let g2 = grp(fs, 0);
    let mut tx = g2.begin().expect("begin");
    tx.put("a", &[Row::new(secret_key, secret_payload)])
        .expect("put");
    let _ = tx.commit(&ctx());
    // Success path.
    let mut tx = g.begin().expect("begin");
    tx.put("a", &[Row::new(secret_key, secret_payload)])
        .expect("put");
    tx.commit(&ctx()).expect("commit");

    let ring = obs::flight_recorder();
    let mine: Vec<&String> = ring.iter().filter(|l| l.contains(&trace)).collect();
    assert!(!mine.is_empty(), "no event carries the trace id");
    let all = ring.join("\n") + &obs::metrics_text();
    assert!(
        !all.contains(secret_payload),
        "payload leaked into events or metrics"
    );
    assert!(
        !all.contains(secret_key),
        "row key leaked into events or metrics"
    );
    // Field order: ts, level, component, event, msg.
    let line = mine[0];
    let order: Vec<usize> = [
        "\"ts\":",
        "\"level\":",
        "\"component\":",
        "\"event\":",
        "\"msg\":",
    ]
    .iter()
    .map(|k| line.find(k).expect("field present"))
    .collect();
    assert!(order.windows(2).all(|w| w[0] < w[1]), "{line}");
    assert!(
        mine.iter()
            .any(|l| l.contains("\"error_code\":\"BARN-MT-005\"")),
        "refusal lacks its code"
    );
    let m = obs::metrics_text();
    assert!(m.contains("barn_mt_tx_total{outcome=\"committed\"}"), "{m}");
    assert!(m.contains("barn_mt_commit_duration_seconds_count"), "{m}");
}

// ── review regressions ───────────────────────────────────────

use crate::log::OP_APPEND;
use crate::mt_record::IdemHit;
use crate::table::{Action, rows_to_data};

#[test]
fn adopt_fence_refuses_a_racing_direct_writer() {
    let st = mem();
    let a = open_on(st.clone(), "a", Options::default()).expect("a");
    a.put(&ctx(), &[Row::new("old", "x")]).expect("put");
    let g = grp(st.clone(), 0);
    g.adopt(&ctx(), &["a", "b"], true).expect("adopt");
    // A writer that passed the marker check before it existed: its data file
    // is written, its commit is refused at the next attempt.
    let rs = rows_to_data(&[Row::new("direct", "1")], 5).expect("rows");
    let fe = a.write_data_file(&ctx(), &rs).expect("file");
    let act = Action {
        op: OP_APPEND,
        add: vec![fe],
        remove: vec![],
        ts: None,
    };
    let (r, _) = a.commit_tracked(&ctx(), &act);
    assert!(r.unwrap_err().to_string().contains("BARN-MT-004"));
    // An older writer that never looks at the marker loses the slot to
    // the adopt tombstone (put_if_absent), it cannot take it.
    let slot = a.log_key(2);
    assert!(
        st.put_if_absent(&ctx(), &slot, b"x")
            .unwrap_err()
            .is(ErrorKind::Exists)
    );
    let mut tx = g.begin().expect("begin");
    tx.put("a", &[Row::new("g1", "v")]).expect("put");
    tx.put("b", &[Row::new("g1", "v")]).expect("put");
    tx.commit(&ctx()).expect("commit");
    let m = g
        .maintain(&ctx(), std::time::Duration::from_secs(3600))
        .expect("maintain");
    assert!(m.faulted_tables.is_empty());
}

#[test]
fn a_forked_table_faults_alone_and_maintain_does_not_wedge() {
    let st = mem();
    let a = open_on(st.clone(), "a", Options::default()).expect("a");
    a.put(&ctx(), &[Row::new("old", "x")]).expect("put");
    let g = grp(st.clone(), 0);
    g.adopt(&ctx(), &["a", "b"], true).expect("adopt");
    // A writer that bypasses everything lands at a's next slot (v3).
    let rogue = LogEntry {
        version: 3,
        parent: 2,
        ts: 5,
        writer: "rogue".into(),
        op: "append".into(),
        ..LogEntry::default()
    };
    let key = a.log_key(3);
    st.overwrite(&key, &sealed(&key, &rogue.to_json()));
    for i in 0..3 {
        let mut tx = g.begin().expect("begin");
        tx.put("a", &[Row::new(format!("k{i}"), "v")]).expect("put");
        tx.put("b", &[Row::new(format!("k{i}"), "v")]).expect("put");
        tx.commit(&ctx()).expect("the commit stands");
    }
    let m = g
        .maintain(&ctx(), std::time::Duration::from_secs(3600))
        .expect("maintain must not error");
    assert_eq!(m.faulted_tables, vec!["a".to_owned()]);
    assert_eq!(m.checkpoint, None, "no checkpoint while a table is forked");
    let b = open_on(st, "b", Options::default()).expect("b");
    assert_eq!(b.version(&ctx()).expect("v"), 4, "b keeps rolling forward");
}

#[test]
fn hostile_checkpoint_idem_seq_does_not_overflow() {
    let st = mem();
    let g = grp(st.clone(), 0);
    g.adopt(&ctx(), &["a"], true).expect("adopt");
    let mut tx = g.begin().expect("begin");
    tx.put("a", &[Row::new("k", "v")]).expect("put");
    tx.commit(&ctx()).expect("commit");
    let mut cp = GroupCheckpoint {
        seq: 1,
        ..Default::default()
    };
    cp.tables.push(crate::mt_record::CpTable {
        table: "a".into(),
        version: 1,
        floor: 1,
        files: vec![],
    });
    cp.idem.insert(
        "x".into(),
        IdemHit {
            seq: i64::MAX,
            txid: "t".into(),
            versions: vec![],
        },
    );
    let key = "groups/acme/g/_checkpoint/00000000000000000001.json";
    st.overwrite(key, &sealed(key, &cp.to_json()));
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let g2 = grp(st.clone(), 0);
        let mut tx = g2.begin().expect("begin");
        tx.idempotency_key("x");
        tx.put("a", &[Row::new("k2", "v")]).expect("put");
        let _ = tx.commit(&ctx());
        let _ = g2.audit(&ctx());
    }));
    assert!(r.is_ok(), "panicked on a hostile checkpoint");
}

#[test]
fn key_checked_read_modify_write_loses_no_update() {
    let st = scenario(4);
    let g = grp(st, 4);
    let (threads, per) = (4usize, 8usize);
    let conflicts = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for w in 0..threads {
            let (g, conflicts) = (&g, &conflicts);
            s.spawn(move || {
                for i in 0..per {
                    loop {
                        let snap = g.latest(&ctx()).expect("latest");
                        let (rec, found) = snap.get(&ctx(), "a", "ctr").expect("get");
                        let n: u64 = if found {
                            String::from_utf8(rec.payload)
                                .expect("utf8")
                                .parse()
                                .expect("n")
                        } else {
                            0
                        };
                        let v = snap.table_version("a").expect("member");
                        let mut tx = g.begin().expect("begin");
                        tx.put("a", &[Row::new("ctr", (n + 1).to_string())])
                            .expect("put");
                        tx.put("b", &[Row::new(format!("w{w}-{i}"), "v")])
                            .expect("put");
                        tx.expect_version("a", v).expect("expect");
                        match tx.commit(&ctx()) {
                            Ok(_) => break,
                            Err(e) if e.is(ErrorKind::Conflict) => {
                                conflicts.fetch_add(1, Ordering::SeqCst);
                            }
                            Err(e) => panic!("commit: {e}"),
                        }
                    }
                }
            });
        }
    });
    let snap = g.latest(&ctx()).expect("latest");
    let (rec, _) = snap.get(&ctx(), "a", "ctr").expect("get");
    assert_eq!(
        rec.payload,
        (threads * per).to_string().into_bytes(),
        "a counter update was lost"
    );
    assert_eq!(
        snap.scan(&ctx(), "b", "w").expect("scan").len(),
        threads * per
    );
    eprintln!(
        "rmw conflicts retried: {}",
        conflicts.load(Ordering::SeqCst)
    );
    // A stale expectation is refused before anything lands.
    let mut tx = g.begin().expect("begin");
    tx.put("a", &[Row::new("ctr", "0")]).expect("put");
    tx.expect_version("a", 1).expect("expect");
    assert!(tx.commit(&ctx()).unwrap_err().is(ErrorKind::Conflict));
    let mut tx = g.begin().expect("begin");
    tx.put("a", &[Row::new("ctr", "0")]).expect("put");
    tx.expect_version("zzz", 1).expect("expect");
    assert!(
        tx.commit(&ctx())
            .unwrap_err()
            .to_string()
            .contains("BARN-MT-012")
    );
}

#[test]
fn plain_table_readers_catch_up_with_the_group() {
    let st = scenario(0);
    let g = grp(st.clone(), 0);
    t1(&g).expect("commit");
    // The committer died after rolling a forward but before b and c.
    let b = open_on(st.clone(), "b", Options::default()).expect("b");
    let c = open_on(st.clone(), "c", Options::default()).expect("c");
    st.delete(&ctx(), &b.log_key(3)).expect("delete b");
    st.delete(&ctx(), &c.log_key(2)).expect("delete c");
    let fresh_b = open_on(st.clone(), "b", Options::default()).expect("b");
    assert!(
        fresh_b.get(&ctx(), "t1").expect("get").1,
        "a plain reader disagrees with the group"
    );
    assert_eq!(fresh_b.version(&ctx()).expect("v"), 3);
    let fresh_c = open_on(st, "c", Options::default()).expect("c");
    assert_eq!(fresh_c.scan(&ctx(), "t1").expect("scan").len(), 1);
}

// ── second review round ─────────────────────────────────────────────────────

struct Ro(Arc<MemStore>);
impl Store for Ro {
    fn put(&self, _: &Context, _: &str, _: &[u8]) -> Result<()> {
        Err(Error::new(ErrorKind::Store, "read-only"))
    }
    fn put_if_absent(&self, _: &Context, _: &str, _: &[u8]) -> Result<()> {
        Err(Error::new(ErrorKind::Store, "read-only"))
    }
    fn get(&self, c: &Context, k: &str) -> Result<Vec<u8>> {
        self.0.get(c, k)
    }
    fn list(&self, c: &Context, p: &str) -> Result<Vec<String>> {
        self.0.list(c, p)
    }
    fn delete(&self, _: &Context, _: &str) -> Result<()> {
        Err(Error::new(ErrorKind::Store, "read-only"))
    }
}

#[derive(Default)]
struct Counts {
    gets: AtomicUsize,
    lists: AtomicUsize,
    puts: AtomicUsize,
}
struct Counting(Arc<MemStore>, Arc<Counts>);
impl Store for Counting {
    fn put(&self, c: &Context, k: &str, d: &[u8]) -> Result<()> {
        self.1.puts.fetch_add(1, Ordering::SeqCst);
        self.0.put(c, k, d)
    }
    fn put_if_absent(&self, c: &Context, k: &str, d: &[u8]) -> Result<()> {
        self.1.puts.fetch_add(1, Ordering::SeqCst);
        self.0.put_if_absent(c, k, d)
    }
    fn get(&self, c: &Context, k: &str) -> Result<Vec<u8>> {
        self.1.gets.fetch_add(1, Ordering::SeqCst);
        self.0.get(c, k)
    }
    fn list(&self, c: &Context, p: &str) -> Result<Vec<String>> {
        self.1.lists.fetch_add(1, Ordering::SeqCst);
        self.0.list(c, p)
    }
    fn delete(&self, c: &Context, k: &str) -> Result<()> {
        self.0.delete(c, k)
    }
}

#[test]
fn read_only_plain_reader_reads_a_lagging_member() {
    let st = mem();
    let g = grp(st.clone(), 0);
    g.adopt(&ctx(), &["a"], true).expect("adopt");
    let mut tx = g.begin().expect("begin");
    tx.put("a", &[Row::new("k", "v")]).expect("put");
    tx.commit(&ctx()).expect("commit");
    let a = open_on(st.clone(), "a", Options::default()).expect("a");
    st.delete(&ctx(), &a.log_key(2)).expect("delete"); // died before roll-forward
    let ro = open_on(Arc::new(Ro(st.clone())), "a", Options::default()).expect("ro");
    let (rec, found) = ro
        .get(&ctx(), "k")
        .expect("a read must not fail for want of a write");
    assert!(found && rec.payload == b"v");
    assert_eq!(ro.version(&ctx()).expect("v"), 2);
    assert!(
        st.get(&ctx(), &a.log_key(2)).is_err(),
        "the read-only reader wrote nothing"
    );
}

#[test]
fn adopt_requires_the_writers_upgraded_acknowledgement() {
    let st = mem();
    let g = grp(st.clone(), 0);
    let e = g.adopt(&ctx(), &["a"], false).unwrap_err();
    assert!(e.to_string().contains("BARN-MT-017"), "{e}");
    assert_eq!(
        st.list(&ctx(), "tables/acme/a/").expect("list").len(),
        0,
        "a refused adopt wrote nothing"
    );
    g.adopt(&ctx(), &["a"], true).expect("adopt");
    g.adopt(&ctx(), &["a"], false)
        .expect("an already-adopted table needs no acknowledgement");
}

/// The DOCUMENTED behaviour for a writer that ignores the marker (an older
/// writer after adopt): it cannot be prevented, so it is detected and reported
/// loudly, never silently ignored.
#[test]
fn an_old_writer_after_adopt_is_reported_as_a_fork() {
    let st = mem();
    let a = open_on(st.clone(), "a", Options::default()).expect("a");
    a.put(&ctx(), &[Row::new("old", "x")]).expect("put");
    let g = grp(st.clone(), 0);
    g.adopt(&ctx(), &["a"], true).expect("adopt"); // fence v2
    // The old writer appends the next dense slot without a marker check.
    let rs = rows_to_data(&[Row::new("oldw", "1")], 5).expect("rows");
    let fe = a.write_data_file(&ctx(), &rs).expect("file");
    let e = LogEntry {
        version: 3,
        parent: 2,
        ts: 5,
        writer: "old".into(),
        add: vec![fe],
        remove: vec![],
        op: "append".into(),
    };
    a.write_new(&ctx(), &a.log_key(3), &e.to_json())
        .expect("acked");
    // Reported before the group even writes there.
    let faults = g.faults(&ctx()).expect("faults");
    assert_eq!(faults.len(), 1);
    assert_eq!(faults[0].table, "a");
    let mut tx = g.begin().expect("begin");
    tx.put("a", &[Row::new("g", "v")]).expect("put");
    tx.commit(&ctx()).expect("the group commit stands");
    // After the collision: typed fault in audit() and maintain(), never silent.
    let audit = g.audit(&ctx()).expect("audit");
    assert_eq!(
        audit
            .faults
            .iter()
            .map(|f| f.table.as_str())
            .collect::<Vec<_>>(),
        vec!["a"]
    );
    let m = g
        .maintain(&ctx(), std::time::Duration::from_secs(3600))
        .expect("maintain");
    assert_eq!(m.faulted_tables, vec!["a".to_owned()]);
    // Group readers see the group's truth; the forked write is reported, not merged.
    let snap = g.latest(&ctx()).expect("latest");
    assert!(snap.get(&ctx(), "a", "g").expect("get").1);
    assert!(!snap.get(&ctx(), "a", "oldw").expect("get").1);
}

#[test]
fn plain_read_store_call_counts_cold_and_warm() {
    let st = scenario(0);
    let g = grp(st.clone(), 0);
    t1(&g).expect("commit");
    let n = Arc::new(Counts::default());
    let reader = open_on(
        Arc::new(Counting(st.clone(), n.clone())),
        "b",
        Options::default(),
    )
    .expect("b");
    let snap = |n: &Counts| {
        (
            n.gets.load(Ordering::SeqCst),
            n.lists.load(Ordering::SeqCst),
            n.puts.load(Ordering::SeqCst),
        )
    };
    reader.get(&ctx(), "t1").expect("cold");
    let cold = snap(&n);
    let before = snap(&n);
    for _ in 0..5 {
        assert!(reader.get(&ctx(), "t1").expect("warm").1);
    }
    let after = snap(&n);
    let per = (
        (after.0 - before.0) / 5,
        (after.1 - before.1) / 5,
        (after.2 - before.2) / 5,
    );
    eprintln!(
        "plain read of a grouped table: cold (gets, lists, puts) = {cold:?}; warm per read = {per:?} (includes the table's own data-file reads)"
    );
    // Warm: no LIST of _tx/_checkpoint, no write, no replay. Group re-check =
    // marker + hint + one probe GET; the rest are the table's own log/data reads.
    assert_eq!(per.1, 0, "warm: no LIST at all");
    assert_eq!(
        per.0, 4,
        "warm: marker + hint + probe + the one data file of b"
    );
    assert_eq!(per.2, 0, "warm: no writes");
    let group_part = {
        let c = Arc::new(Counts::default());
        let g2 = Group::open_arc(
            Arc::new(Counting(st, c.clone())),
            Arc::new(kek()),
            "acme",
            "g",
            Options::default(),
        )
        .expect("g2");
        let seq = g2.seq(&ctx()).expect("seq");
        c.gets.store(0, Ordering::SeqCst);
        c.lists.store(0, Ordering::SeqCst);
        assert!(g2.head_is(&ctx(), seq).expect("head_is"));
        (
            c.gets.load(Ordering::SeqCst),
            c.lists.load(Ordering::SeqCst),
        )
    };
    assert_eq!(
        group_part,
        (2, 0),
        "an unchanged group is re-checked with 2 GETs and no LIST"
    );
}
