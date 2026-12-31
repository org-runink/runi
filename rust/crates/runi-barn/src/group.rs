// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Multi-table atomic commit: commit groups.
//!
//! A [`Group`] is a named set of tables in one scope that share ONE commit
//! stream, `groups/<scope>/<group>/_tx/%020d.json`. A [`Tx`] writes its data
//! files first (immutable and unreferenced, so invisible), then commits with a
//! single `put_if_absent(_tx/<seq>)`: that one object is the commit point for
//! every table it touches. Nothing here needs a second coordination
//! primitive.
//!
//! Replay is deterministic. A record is VALID iff every participant applies to
//! the group state left by the preceding valid records (a member, base version
//! matching when asserted, removed files live, idempotency key unused inside
//! the window); otherwise it is VOID: ignored by every reader, kept as audit.
//! Per-table versions are dense: a valid record gives each participant
//! `version = previous + 1`. Group sequence numbers are dense too, void records
//! included.
//!
//! The per-table `_log/<v>` entries are rolled forward from valid records by
//! the committer, or by anyone who finds them missing, with `put_if_absent` of
//! byte-identical content. They exist so that single-table readers
//! keep working; they are never the commit point.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use runi_context::Context;
use runi_seal::Sealer;

use crate::data::{DataRow, data_file_created, micros};
use crate::error::{Error, ErrorKind, Result};
use crate::log::{LogEntry, State, corrupt};
use crate::mt_record::{
    CpTable, GroupCheckpoint, IdemHit, MAX_PARTICIPANTS, PART_ADOPT, PART_APPEND, PART_COMPACT,
    Participant, TxRecord, bad_record,
};
use crate::obs::{self, Level};
use crate::store::{SealingStore, Store};
use crate::table::{
    Options, Sealing, Snapshot, Table, keys_to_tombstones, rows_to_data, same_commit,
};
use crate::{ErrorKind as K, MAX_COMMIT_AGE, MIN_RETENTION, Record, Row};

const COMP: &str = "barn.group";
const OP_ADOPT: &str = "adopt";

/// How many group sequence numbers an idempotency key is remembered for. It is
/// part of the replay rule (a record reusing a key committed within this many
/// records earlier is void), so it is a format constant, not an option: full
/// replay and replay from a checkpoint must always agree.
pub const IDEM_WINDOW: i64 = 10_000;

fn mt(kind: ErrorKind, code: &str, msg: impl std::fmt::Display) -> Error {
    Error::new(kind, format!("barn: {code}: {msg}"))
}

/// The outcome of a record's replay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Applied; the version each participant reached.
    Valid(Vec<(String, i64)>),
    /// Ignored, and why.
    Void(String),
}

#[derive(Clone, Default)]
struct GState {
    seq: i64,
    tables: BTreeMap<String, Arc<State>>,
    idem: BTreeMap<String, IdemHit>,
}

struct Replay {
    /// The group seq the replay started from (a checkpoint's, or 0).
    base: i64,
    state: GState,
    tail: Vec<(TxRecord, Outcome)>,
}

/// What a commit returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Committed {
    /// The group sequence number of the commit record.
    pub seq: i64,
    /// The transaction id (of the original commit when `replayed`).
    pub txid: String,
    /// The version each participating table reached.
    pub versions: Vec<(String, i64)>,
    /// The idempotency key had already committed: nothing was written.
    pub replayed: bool,
}

/// What [`Group::maintain`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GroupMaintainResult {
    /// Per-table log entries written because they were missing.
    pub rolled_forward: usize,
    /// The group checkpoint written, if any.
    pub checkpoint: Option<i64>,
    /// Orphan data files deleted, across member tables.
    pub orphans_deleted: usize,
    /// Member tables whose `_log` was forked by a writer outside the group
    /// (BARN-MT-006); their roll-forward is stopped until repaired, and no
    /// checkpoint is written while any exists.
    pub faulted_tables: Vec<String>,
}

#[derive(Default)]
struct RollResult {
    written: usize,
    faulted: Vec<String>,
}

/// A handle on one commit group. `Send + Sync`.
pub struct Group {
    /// IO only: seals and reads group objects (the anchor table's own log is
    /// never used).
    io: Table,
    scope: String,
    name: String,
    root: String,
    writer: String,
    tables: Mutex<HashMap<String, Arc<Table>>>,
}

impl std::fmt::Debug for Group {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Group")
            .field("scope", &self.scope)
            .field("group", &self.name)
            .finish_non_exhaustive()
    }
}

impl Group {
    /// Opens group `group` of `scope`, sealing every object with `sealer`
    /// (same key ring and context rule as tables). No I/O.
    pub fn open(
        store: impl Store + 'static,
        sealer: impl Sealer + 'static,
        scope: &str,
        group: &str,
        opts: Options,
    ) -> Result<Group> {
        Self::open_arc(Arc::new(store), Arc::new(sealer), scope, group, opts)
    }

    /// [`Group::open`] for a store and sealer already behind `Arc`s.
    pub fn open_arc(
        store: Arc<dyn Store>,
        sealer: Arc<dyn Sealer>,
        scope: &str,
        group: &str,
        opts: Options,
    ) -> Result<Group> {
        Self::open_with(store, Sealing::Barn(sealer), scope, group, opts)
    }

    /// Opens a group on a store that seals every object itself.
    pub fn open_on_sealing_store(
        store: impl SealingStore + 'static,
        scope: &str,
        group: &str,
        opts: Options,
    ) -> Result<Group> {
        Self::open_with(Arc::new(store), Sealing::Store, scope, group, opts)
    }

    pub(crate) fn open_with(
        store: Arc<dyn Store>,
        sealing: Sealing,
        scope: &str,
        group: &str,
        opts: Options,
    ) -> Result<Group> {
        let io = Table::open_with(store, sealing, scope, group, opts)?;
        let writer = io.rand_hex(8)?;
        Ok(Group {
            io,
            scope: scope.to_owned(),
            name: group.to_owned(),
            root: format!("groups/{scope}/{group}/"),
            writer,
            tables: Mutex::new(HashMap::new()),
        })
    }

    /// The group name.
    pub fn name(&self) -> &str {
        &self.name
    }

    fn tx_key(&self, seq: i64) -> String {
        format!("{}_tx/{seq:020}.json", self.root)
    }

    fn cp_key(&self, seq: i64) -> String {
        format!("{}_checkpoint/{seq:020}.json", self.root)
    }

    fn member(&self, name: &str) -> Result<Arc<Table>> {
        let mut m = self.tables.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(t) = m.get(name) {
            return Ok(Arc::clone(t));
        }
        let t = Arc::new(self.io.sibling(name)?);
        m.insert(name.to_owned(), Arc::clone(&t));
        Ok(t)
    }

    fn list_nums(&self, ctx: &Context, dir: &str, ext: &str) -> Result<Vec<i64>> {
        let prefix = format!("{}{dir}", self.root);
        let keys = self
            .io
            .st
            .list(ctx, &prefix)
            .map_err(|e| e.context(format_args!("barn: list group {dir}")))?;
        let mut out: Vec<i64> = keys
            .iter()
            .filter_map(|k| {
                let name = k.strip_prefix(&prefix)?.strip_suffix(ext)?;
                if name.len() != 20 {
                    return None;
                }
                name.parse::<i64>().ok().filter(|&v| v > 0)
            })
            .collect();
        out.sort_unstable();
        Ok(out)
    }

    fn read_record(&self, ctx: &Context, seq: i64) -> Result<TxRecord> {
        let body = self
            .io
            .read_object(ctx, &self.tx_key(seq))
            .map_err(|e| e.context(format_args!("barn: read group record {seq}")))?;
        let rec = TxRecord::from_json(&body).map_err(|m| bad_record(seq, &m))?;
        if rec.seq != seq {
            return Err(bad_record(seq, &format!("object says seq {}", rec.seq)));
        }
        Ok(rec)
    }

    // ── replay ──────────────────────────────────────────────────────────────

    fn head(&self, ctx: &Context) -> Result<i64> {
        let seqs = self.list_nums(ctx, "_tx/", ".json")?;
        let Some(&last) = seqs.last() else {
            return Ok(0);
        };
        if seqs[0] != 1 || last != seqs.len() as i64 {
            return Err(mt(
                K::Corrupt,
                "BARN-MT-003",
                format!(
                    "group {:?}: {} records but head is {last} (gap in _tx)",
                    self.name,
                    seqs.len()
                ),
            ));
        }
        Ok(last)
    }

    fn load_checkpoint(&self, ctx: &Context, seq: i64) -> Result<GState> {
        let body = self.io.read_object(ctx, &self.cp_key(seq))?;
        let cp = GroupCheckpoint::from_json(&body)
            .map_err(|m| mt(K::Corrupt, "BARN-MT-014", format!("checkpoint {seq}: {m}")))?;
        if cp.seq != seq {
            return Err(mt(
                K::Corrupt,
                "BARN-MT-014",
                format!("checkpoint {seq} says {}", cp.seq),
            ));
        }
        let mut tables = BTreeMap::new();
        for t in cp.tables {
            let mut files = HashMap::with_capacity(t.files.len());
            for f in t.files {
                files.insert(f.path.clone(), f);
            }
            tables.insert(t.table, Arc::new(State::at(t.version, t.floor, files)));
        }
        Ok(GState {
            seq,
            tables,
            idem: cp.idem,
        })
    }

    /// The group state at `target` (`None` = head) and the records replayed to
    /// get there from the newest usable checkpoint.
    fn replay(&self, ctx: &Context, target: Option<i64>) -> Result<Replay> {
        let head = self.head(ctx)?;
        let target = target.unwrap_or(head);
        if target > head || target < 0 {
            return Err(Error::new(
                ErrorKind::NoVersion,
                format!("barn: no such group seq: {target} (head is {head})"),
            ));
        }
        let mut state = GState::default();
        let cps = self.list_nums(ctx, "_checkpoint/", ".json")?;
        for cp in cps.into_iter().rev().filter(|&c| c <= target) {
            match self.load_checkpoint(ctx, cp) {
                Ok(s) => {
                    state = s;
                    break;
                }
                // A checkpoint is a cache: an unreadable one only costs replay.
                Err(e) if e.is(ErrorKind::NotFound) || e.is(ErrorKind::Corrupt) => {
                    obs::event!(
                        Level::Warn,
                        COMP,
                        "checkpoint_skipped",
                        "a group checkpoint could not be used; replaying from an older base",
                        error_code = "BARN-MT-014",
                        group = self.name.as_str(),
                        seq = cp,
                        cause = e.to_string(),
                        hint = "delete the bad _checkpoint object or run Group::maintain"
                    );
                }
                Err(e) => return Err(e),
            }
        }
        let base = state.seq;
        let mut tail = Vec::new();
        for seq in base + 1..=target {
            let rec = self.read_record(ctx, seq)?;
            let out = self.apply_record(ctx, &mut state, &rec)?;
            tail.push((rec, out));
        }
        Ok(Replay { base, state, tail })
    }

    /// Applies one record to `st`. Deterministic: the same record on the same
    /// state always has the same outcome, whoever replays it.
    fn apply_record(&self, ctx: &Context, st: &mut GState, rec: &TxRecord) -> Result<Outcome> {
        if rec.seq != st.seq + 1 || rec.parent_seq != st.seq {
            return Err(bad_record(
                rec.seq,
                &format!(
                    "seq {} parent {} does not follow {}",
                    rec.seq, rec.parent_seq, st.seq
                ),
            ));
        }
        st.seq = rec.seq;
        let void = |why: String| Ok(Outcome::Void(why));
        if let Some(h) = st.idem.get(&rec.idem)
            && h.seq.saturating_add(IDEM_WINDOW) > rec.seq
        {
            return void(format!(
                "idempotency key already committed at seq {}",
                h.seq
            ));
        }
        if rec.participants.is_empty() {
            return void("record has no participants".into());
        }
        let mut work: BTreeMap<String, Arc<State>> = BTreeMap::new();
        let mut versions: Vec<(String, i64)> = Vec::with_capacity(rec.participants.len());
        let mut seen = BTreeSet::new();
        for p in &rec.participants {
            if !seen.insert(p.table.as_str()) {
                return void(format!("table {:?} appears twice", p.table));
            }
            match p.op.as_str() {
                PART_ADOPT => {
                    if st.tables.contains_key(&p.table) {
                        return void(format!("table {:?} is already a member", p.table));
                    }
                    let Some(v) = p.base_version else {
                        return void("adopt without a base version".into());
                    };
                    let t = self.member(&p.table)?;
                    let s = t.load_state(ctx, Some(v)).map_err(|e| {
                        if e.is(ErrorKind::NoVersion) {
                            mt(
                                K::Corrupt,
                                "BARN-MT-007",
                                format!(
                                    "adopted table {:?} has no version {v} in its log",
                                    p.table
                                ),
                            )
                        } else {
                            e
                        }
                    })?;
                    if s.version != v {
                        return Err(mt(K::Corrupt, "BARN-MT-007", "adopted version mismatch"));
                    }
                    versions.push((p.table.clone(), v));
                    work.insert(p.table.clone(), s);
                }
                PART_APPEND | PART_COMPACT => {
                    let Some(cur) = work.get(&p.table).or_else(|| st.tables.get(&p.table)) else {
                        return void(format!("table {:?} is not a member", p.table));
                    };
                    if let Some(b) = p.base_version
                        && b != cur.version
                    {
                        return void(format!(
                            "table {:?} base_version {b} but table is at {}",
                            p.table, cur.version
                        ));
                    }
                    if p.remove.iter().any(|r| !cur.files.contains_key(r)) {
                        return void(format!(
                            "table {:?}: removes a file that is not live",
                            p.table
                        ));
                    }
                    let e = log_entry(rec, p, cur.version);
                    let Ok(next) = cur.apply(&e) else {
                        return void(format!("table {:?}: entry does not apply", p.table));
                    };
                    versions.push((p.table.clone(), next.version));
                    work.insert(p.table.clone(), Arc::new(next));
                }
                other => return void(format!("unknown participant op {other:?}")),
            }
        }
        for (t, s) in work {
            st.tables.insert(t, s);
        }
        st.idem.insert(
            rec.idem.clone(),
            IdemHit {
                seq: rec.seq,
                txid: rec.txid.clone(),
                versions: versions.clone(),
            },
        );
        Ok(Outcome::Valid(versions))
    }

    // ── landing, roll-forward, checkpoint ───────────────────────────────────

    /// `put_if_absent(_tx/<seq>)`. `Ok(true)`: the record at `seq` is ours
    /// (we created it, or an earlier ambiguous attempt of this txid did).
    /// `Ok(false)`: another writer holds the seq.
    fn land(&self, ctx: &Context, rec: &TxRecord) -> Result<bool> {
        let key = self.tx_key(rec.seq);
        match self.io.write_new(ctx, &key, &rec.to_json()) {
            Ok(()) => Ok(true),
            Err(e) if e.is(ErrorKind::Exists) => {
                let got = self.read_record(ctx, rec.seq)?;
                Ok(got.txid == rec.txid)
            }
            Err(e) => Err(e.context(format_args!("barn: commit group record {}", rec.seq))),
        }
    }

    /// Writes every valid record's per-table `_log` entries that are missing.
    fn roll_forward(&self, ctx: &Context, rp: &Replay, write: bool) -> Result<RollResult> {
        let mut res = RollResult::default();
        for (rec, out) in &rp.tail {
            let Outcome::Valid(versions) = out else {
                continue;
            };
            for (p, (_, v)) in rec.participants.iter().zip(versions) {
                if p.op == PART_ADOPT || res.faulted.contains(&p.table) {
                    continue;
                }
                let t = self.member(&p.table)?;
                let e = log_entry(rec, p, *v - 1);
                let existing = if write {
                    match t.write_new(ctx, &t.log_key(e.version), &e.to_json()) {
                        Ok(()) => {
                            res.written += 1;
                            None
                        }
                        Err(err) if err.is(ErrorKind::Exists) => Some(t.read_log(ctx, e.version)?),
                        Err(err) => {
                            return Err(err.context(format_args!("barn: roll forward {}", p.table)));
                        }
                    }
                } else {
                    match t.read_log(ctx, e.version) {
                        Ok(got) => Some(got),
                        Err(err) if err.is(ErrorKind::NotFound) => None,
                        Err(err) => return Err(err),
                    }
                };
                if let Some(got) = existing
                    && !same_commit(&got, &e)
                {
                    // A typed per-table fault: this table's log was forked by
                    // a writer outside the group. Other tables and records
                    // carry on.
                    obs::counter!("barn_mt_table_faults_total");
                    obs::event!(
                        Level::Error,
                        COMP,
                        "table_log_forked",
                        "a member table's _log entry differs from the group record; roll-forward of this table is stopped, other tables continue",
                        error_code = "BARN-MT-006",
                        group = self.name.as_str(),
                        table = p.table.as_str(),
                        version = e.version,
                        seq = rec.seq,
                        hint = "stop the writer that bypassed the group; delete the stray _log object and run Group::maintain"
                    );
                    res.faulted.push(p.table.clone());
                }
            }
        }
        if res.written > 0 {
            obs::counter!("barn_mt_roll_forward_entries_total");
            obs::event!(
                Level::Info,
                COMP,
                "group_roll_forward",
                "per-table log entries were missing and have been written from valid group records",
                group = self.name.as_str(),
                entries = res.written,
                head_seq = rp.state.seq
            );
        }
        Ok(res)
    }

    /// What a plain [`Table`] reader needs before it reads: the group's view
    /// of every member at the head. Bringing the members' `_log` up to date is
    /// BEST EFFORT: a read-only credential (or any store write failure) skips
    /// the write and the reader is served from this in-memory group view, so
    /// a read never fails because it could not repair.
    pub(crate) fn catch_up(&self, ctx: &Context) -> Result<GroupCache> {
        let rp = self.replay(ctx, None)?;
        if let Err(e) = self.roll_forward(ctx, &rp, true) {
            obs::event!(
                Level::Warn,
                COMP,
                "reader_roll_forward_skipped",
                "a read found member logs behind the group and could not repair them (read-only store?); serving from the group view",
                group = self.name.as_str(),
                cause = e.to_string()
            );
        }
        self.write_hint(ctx, rp.state.seq);
        Ok(GroupCache {
            name: self.name.clone(),
            seq: rp.state.seq,
            tables: Arc::new(rp.state.tables),
        })
    }

    fn hint_key(&self) -> String {
        format!("{}_head", self.root)
    }

    /// Advisory: the newest seq this handle knew landed. Never trusted alone
    /// (see [`Group::head_is`]); losing or regressing it only costs a replay.
    fn write_hint(&self, ctx: &Context, seq: i64) {
        let _ = self
            .io
            .write_replace(ctx, &self.hint_key(), seq.to_string().as_bytes());
    }

    /// Whether `seq` is exactly the head, with two GETs and no LIST: the hint
    /// names `seq` and `_tx/<seq+1>` does not exist (the stream is dense, and
    /// the hint is only written after a record landed).
    pub(crate) fn head_is(&self, ctx: &Context, seq: i64) -> Result<bool> {
        match self.io.read_object(ctx, &self.hint_key()) {
            Ok(b) => {
                if std::str::from_utf8(&b)
                    .ok()
                    .and_then(|s| s.trim().parse::<i64>().ok())
                    != Some(seq)
                {
                    return Ok(false);
                }
            }
            Err(e) if e.is(ErrorKind::NotFound) || e.is(ErrorKind::Corrupt) => return Ok(false),
            Err(e) => return Err(e),
        }
        match self.io.st.get(ctx, &self.tx_key(seq + 1)) {
            Ok(_) => Ok(false),
            Err(e) if e.is(ErrorKind::NotFound) => Ok(true),
            Err(e) => Err(e),
        }
    }

    /// Member tables whose `_log` has been forked by a writer outside the
    /// group (BARN-MT-006): an entry that differs from a valid record, or log
    /// entries past what the group has committed. Read-only: nothing is
    /// written.
    pub fn faults(&self, ctx: &Context) -> Result<Vec<TableFault>> {
        let rp = self.replay(ctx, None)?;
        let rr = self.roll_forward(ctx, &rp, false)?;
        let mut out: Vec<TableFault> = rr
            .faulted
            .into_iter()
            .map(|t| TableFault {
                version: rp.state.tables.get(&t).map_or(0, |s| s.version),
                table: t,
                reason: "a _log entry differs from the group record".to_owned(),
            })
            .collect();
        for (name, s) in &rp.state.tables {
            if out.iter().any(|f| &f.table == name) {
                continue;
            }
            let (_, head) = self.member(name)?.log_extent(ctx)?;
            if head > s.version {
                out.push(TableFault {
                    table: name.clone(),
                    version: s.version + 1,
                    reason: format!(
                        "_log has entries up to v{head} but the group has committed only v{}: a writer outside the group appended",
                        s.version
                    ),
                });
            }
        }
        for f in &out {
            obs::event!(
                Level::Error,
                COMP,
                "table_fault_reported",
                "a member table was written outside the group",
                error_code = "BARN-MT-006",
                group = self.name.as_str(),
                table = f.table.as_str(),
                version = f.version
            );
        }
        Ok(out)
    }

    /// Makes the table's next `_log` slot unwritable for any writer that has
    /// not seen the marker (including older writers): writes an `adopt`
    /// tombstone at head+1 with `put_if_absent`. A racing direct commit for
    /// that slot loses, and its retry meets the marker check. Returns the
    /// version the table has after the tombstone, which is the adoption base.
    fn fence(&self, ctx: &Context, tb: &Table) -> Result<i64> {
        let who = format!("adopt:{}", self.name);
        for _ in 0..self.io.cfg.max_attempts {
            let (_, head) = tb.log_extent(ctx)?;
            if head > 0 {
                let last = tb.read_log(ctx, head)?;
                if last.op == OP_ADOPT && last.writer == who {
                    return Ok(head);
                }
            }
            let e = LogEntry {
                version: head + 1,
                parent: head,
                ts: micros(self.io.now()),
                writer: who.clone(),
                op: OP_ADOPT.to_owned(),
                ..LogEntry::default()
            };
            match tb.write_new(ctx, &tb.log_key(e.version), &e.to_json()) {
                Ok(()) => return Ok(e.version),
                Err(err) if err.is(ErrorKind::Exists) => {}
                Err(err) => return Err(err.context("barn: write adopt fence")),
            }
        }
        Err(mt(
            K::RetriesExhausted,
            "BARN-MT-009",
            "could not fence the table's log",
        ))
    }

    fn write_checkpoint(&self, ctx: &Context, st: &GState) -> Result<()> {
        let mut tables = Vec::with_capacity(st.tables.len());
        for (name, s) in &st.tables {
            tables.push(CpTable {
                table: name.clone(),
                version: s.version,
                floor: s.floor,
                files: s.sorted_files().to_vec(),
            });
        }
        let idem: BTreeMap<String, IdemHit> = st
            .idem
            .iter()
            .filter(|(_, h)| h.seq.saturating_add(IDEM_WINDOW) > st.seq)
            .map(|(k, h)| (k.clone(), h.clone()))
            .collect();
        let cp = GroupCheckpoint {
            seq: st.seq,
            tables,
            idem,
        };
        match self.io.write_new(ctx, &self.cp_key(st.seq), &cp.to_json()) {
            Ok(()) => {}
            Err(e) if e.is(ErrorKind::Exists) => {}
            Err(e) => return Err(e),
        }
        obs::counter!("barn_mt_checkpoints_total");
        obs::event!(
            Level::Info,
            COMP,
            "group_checkpoint_written",
            "a group checkpoint (one consistent cut of every member table) was written",
            group = self.name.as_str(),
            seq = st.seq,
            tables = st.tables.len()
        );
        Ok(())
    }

    /// After a record landed: replay to it, roll forward, checkpoint when due.
    /// The roll-forward and checkpoint are best effort: the commit stands
    /// without them and any later reader or maintainer repeats them.
    fn finish(&self, ctx: &Context, seq: i64, trace: &str) -> Result<Replay> {
        let rp = self.replay(ctx, Some(seq))?;
        match self.roll_forward(ctx, &rp, true) {
            Ok(rr) => {
                self.write_hint(ctx, rp.state.seq);
                let every = self.io.cfg.checkpoint_every;
                if every > 0
                    && rr.faulted.is_empty()
                    && rp.state.seq - rp.base >= every
                    && let Err(e) = self.write_checkpoint(ctx, &rp.state)
                {
                    obs::event!(
                        Level::Warn,
                        COMP,
                        "checkpoint_failed",
                        "writing a group checkpoint failed; the commit stands",
                        error_code = "BARN-MT-014",
                        group = self.name.as_str(),
                        trace_id = trace,
                        cause = e.to_string(),
                        hint =
                            "run Group::maintain; reads replay from the older checkpoint meanwhile"
                    );
                }
            }
            Err(e) => {
                obs::event!(
                    Level::Warn,
                    COMP,
                    "roll_forward_failed",
                    "the commit landed but its per-table log entries were not all written; any reader or Group::maintain completes them",
                    error_code = "BARN-MT-011",
                    group = self.name.as_str(),
                    trace_id = trace,
                    seq = seq,
                    cause = e.to_string(),
                    hint = "no action needed unless this repeats; check the store"
                );
            }
        }
        Ok(rp)
    }

    // ── reads ───────────────────────────────────────────────────────────────

    /// The group head: the newest commit sequence number (0 for none).
    pub fn seq(&self, ctx: &Context) -> Result<i64> {
        self.head(ctx)
    }

    /// One consistent snapshot of every member table at the group head.
    pub fn latest(&self, ctx: &Context) -> Result<GroupSnapshot<'_>> {
        self.snapshot_at(ctx, None)
    }

    /// One consistent snapshot of every member table as of group `seq`. A
    /// transaction is entirely inside it or entirely outside it.
    pub fn snapshot(&self, ctx: &Context, seq: i64) -> Result<GroupSnapshot<'_>> {
        self.snapshot_at(ctx, Some(seq))
    }

    fn snapshot_at(&self, ctx: &Context, seq: Option<i64>) -> Result<GroupSnapshot<'_>> {
        let rp = self.replay(ctx, seq)?;
        // Anyone who finds log entries missing completes them (idempotent).
        if self.roll_forward(ctx, &rp, true).is_ok() {
            self.write_hint(ctx, rp.state.seq);
        }
        Ok(GroupSnapshot {
            g: self,
            seq: rp.state.seq,
            tables: rp.state.tables,
        })
    }

    /// Every record in `_tx/` with its outcome, oldest first: the audit view
    /// (void records included). The payload is never in a record.
    pub fn audit(&self, ctx: &Context) -> Result<Audit> {
        let records = self.audit_records(ctx)?;
        Ok(Audit {
            records,
            faults: self.faults(ctx)?,
        })
    }

    fn audit_records(&self, ctx: &Context) -> Result<Vec<AuditRecord>> {
        let rp = self.replay(ctx, None)?;
        if rp.base > 0 {
            // Outcomes before the checkpoint are not retained in it: replay
            // the whole stream for the audit.
            let mut st = GState::default();
            let mut out = Vec::new();
            for seq in 1..=rp.state.seq {
                let rec = self.read_record(ctx, seq)?;
                let o = self.apply_record(ctx, &mut st, &rec)?;
                out.push(AuditRecord::new(&rec, &o));
            }
            return Ok(out);
        }
        Ok(rp
            .tail
            .iter()
            .map(|(r, o)| AuditRecord::new(r, o))
            .collect())
    }

    // ── adopt ───────────────────────────────────────────────────────────────

    /// Makes `tables` members of this group, keeping their history: each
    /// table's version continues from where it is. Idempotent. After it, those
    /// tables refuse direct commits ([`Table::put`] and friends return
    /// BARN-MT-004) and are written only through the group.
    ///
    /// The tables must have no other writer while they are adopted: a direct
    /// commit racing the adoption is the one case this protocol cannot order.
    pub fn adopt(&self, ctx: &Context, tables: &[&str], writers_upgraded: bool) -> Result<()> {
        let trace = self.io.rand_hex(16)?;
        let rp = self.replay(ctx, None)?;
        let pending: Vec<&str> = tables
            .iter()
            .copied()
            .filter(|t| !rp.state.tables.contains_key(*t))
            .collect();
        if !pending.is_empty() && !writers_upgraded {
            return Err(mt(
                K::Invalid,
                "BARN-MT-017",
                "adopt is a one-way step: pass writers_upgraded = true only after EVERY writer of these tables checks the group marker (this release or later). An older writer that does not will fork the table log after adoption",
            ));
        }
        if pending.len() > MAX_PARTICIPANTS {
            return Err(mt(
                K::Invalid,
                "BARN-MT-012",
                "too many tables in one adopt",
            ));
        }
        // The marker first: from here a direct writer is refused. A crash
        // leaves a marker with no record, which refuses writes (safe) until
        // adopt is run again.
        for t in &pending {
            let tb = self.member(t)?;
            match tb.write_new(ctx, &tb.group_marker_key(), self.name.as_bytes()) {
                Ok(()) => {}
                Err(e) if e.is(ErrorKind::Exists) => {
                    let got = tb.read_object(ctx, &tb.group_marker_key())?;
                    if got != self.name.as_bytes() {
                        return Err(mt(
                            K::Invalid,
                            "BARN-MT-016",
                            format!("table {t:?} belongs to another commit group"),
                        ));
                    }
                }
                Err(e) => return Err(e.context("barn: write group marker")),
            }
        }
        for attempt in 0..self.io.cfg.max_attempts {
            if attempt > 0 {
                self.io.backoff(ctx, attempt)?;
            }
            let rp = self.replay(ctx, None)?;
            let mut parts = Vec::new();
            for t in &pending {
                if rp.state.tables.contains_key(*t) {
                    continue;
                }
                let tb = self.member(t)?;
                let head = self.fence(ctx, &tb)?;
                parts.push(Participant {
                    table: (*t).to_owned(),
                    op: PART_ADOPT.to_owned(),
                    base_version: Some(head),
                    ..Participant::default()
                });
            }
            if parts.is_empty() {
                return Ok(());
            }
            let txid = self.io.rand_hex(16)?;
            let rec = TxRecord {
                seq: rp.state.seq + 1,
                txid: txid.clone(),
                parent_seq: rp.state.seq,
                ts: micros(self.io.now()),
                writer: self.writer.clone(),
                idem: txid,
                trace: trace.clone(),
                participants: parts,
            };
            if !self.land(ctx, &rec)? {
                continue;
            }
            self.finish(ctx, rec.seq, &trace)?;
            obs::event!(
                Level::Info,
                COMP,
                "tables_adopted",
                "tables joined the commit group; their history is kept and direct commits are now refused",
                group = self.name.as_str(),
                trace_id = trace.as_str(),
                seq = rec.seq,
                tables = rec.participants.len()
            );
        }
        Err(mt(
            K::RetriesExhausted,
            "BARN-MT-009",
            "adopt retries exhausted",
        ))
    }

    // ── transactions ────────────────────────────────────────────────────────

    /// Starts a transaction. Nothing is written until [`Tx::commit`].
    pub fn begin(&self) -> Result<Tx<'_>> {
        Ok(Tx {
            g: self,
            txid: self.io.rand_hex(16)?,
            trace: self.io.rand_hex(16)?,
            idem: None,
            ts: micros(self.io.now()),
            ops: Vec::new(),
            expect: BTreeMap::new(),
            prepared: None,
            done: None,
        })
    }

    fn prepare(&self, ctx: &Context, ops: &[(String, Vec<DataRow>)]) -> Result<Vec<Participant>> {
        let mut parts = Vec::with_capacity(ops.len());
        for (table, rows) in ops {
            let t = self.member(table)?;
            let fe = t.write_data_file(ctx, rows)?;
            parts.push(Participant {
                table: table.clone(),
                op: PART_APPEND.to_owned(),
                base_version: None,
                add: vec![fe],
                remove: Vec::new(),
            });
        }
        Ok(parts)
    }

    fn check_fresh(&self, parts: &[Participant]) -> Result<()> {
        let now = self.io.now();
        for p in parts {
            for f in &p.add {
                if let Some(created) = data_file_created(&f.path)
                    && let Ok(age) = now.duration_since(created)
                    && age > MAX_COMMIT_AGE
                {
                    return Err(mt(
                        K::StaleCommit,
                        "BARN-MT-010",
                        format!(
                            "data file {} written {age:?} ago is no longer vacuum-safe; start a new transaction",
                            f.path
                        ),
                    ));
                }
            }
        }
        Ok(())
    }

    // ── maintenance ─────────────────────────────────────────────────────────

    /// Rolls forward, checkpoints (one consistent cut), and sweeps orphans:
    /// data files of member tables that no valid record references and that
    /// are older than `orphan_grace` (at least [`MIN_RETENTION`]; it must
    /// exceed the longest commit plus clock skew). Void records are kept.
    pub fn maintain(&self, ctx: &Context, orphan_grace: Duration) -> Result<GroupMaintainResult> {
        if orphan_grace < MIN_RETENTION {
            return Err(mt(
                K::Invalid,
                "BARN-MT-012",
                format!("orphan_grace {orphan_grace:?} is below the {MIN_RETENTION:?} minimum"),
            ));
        }
        let rp = self.replay(ctx, None)?;
        let rolled = self.roll_forward(ctx, &rp, true)?;
        let faults = self.faults(ctx)?;
        let mut res = GroupMaintainResult {
            rolled_forward: rolled.written,
            faulted_tables: faults.iter().map(|f| f.table.clone()).collect(),
            ..Default::default()
        };
        if rp.state.seq > 0 && rp.state.seq != rp.base && res.faulted_tables.is_empty() {
            self.write_checkpoint(ctx, &rp.state)?;
            res.checkpoint = Some(rp.state.seq);
        }
        for name in rp.state.tables.keys() {
            let t = self.member(name)?;
            res.orphans_deleted += t.vacuum_unchecked(ctx, orphan_grace)?.deleted.len();
        }
        obs::event!(
            Level::Info,
            COMP,
            "group_maintain",
            "group maintenance finished",
            group = self.name.as_str(),
            rolled_forward = res.rolled_forward,
            orphans_deleted = res.orphans_deleted,
            head_seq = rp.state.seq
        );
        Ok(res)
    }
}

fn check_table(name: &str) -> Result<()> {
    let b = name.as_bytes();
    let ok = !b.is_empty()
        && b.len() <= 128
        && b[0].is_ascii_alphanumeric()
        && b[1..]
            .iter()
            .all(|&c| c.is_ascii_alphanumeric() || c == b'.' || c == b'_' || c == b'-');
    if ok {
        Ok(())
    } else {
        Err(mt(
            K::Invalid,
            "BARN-MT-012",
            format!("invalid table name {name:?}"),
        ))
    }
}

/// The per-table log entry a valid record's participant materialises as.
fn log_entry(rec: &TxRecord, p: &Participant, parent: i64) -> LogEntry {
    LogEntry {
        version: parent + 1,
        parent,
        ts: rec.ts,
        writer: rec.writer.clone(),
        add: p.add.clone(),
        remove: p.remove.clone(),
        op: p.op.clone(),
    }
}

/// One line of the audit view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditRecord {
    /// Group sequence number.
    pub seq: i64,
    /// Transaction id.
    pub txid: String,
    /// Writer handle id.
    pub writer: String,
    /// Correlation id.
    pub trace_id: String,
    /// Record timestamp, unix µs.
    pub ts: i64,
    /// Tables touched.
    pub tables: Vec<String>,
    /// `None` when the record is valid, else the rule that voided it.
    pub void_reason: Option<String>,
}

impl AuditRecord {
    fn new(r: &TxRecord, o: &Outcome) -> Self {
        AuditRecord {
            seq: r.seq,
            txid: r.txid.clone(),
            writer: r.writer.clone(),
            trace_id: r.trace.clone(),
            ts: r.ts,
            tables: r.participants.iter().map(|p| p.table.clone()).collect(),
            void_reason: match o {
                Outcome::Valid(_) => None,
                Outcome::Void(w) => Some(w.clone()),
            },
        }
    }
}

/// A multi-table transaction under construction (appends and deletes only).
/// One transaction commits one version of every table it touched.
pub struct Tx<'a> {
    g: &'a Group,
    txid: String,
    trace: String,
    idem: Option<String>,
    ts: i64,
    ops: Vec<(String, Vec<DataRow>)>,
    expect: BTreeMap<String, i64>,
    prepared: Option<Vec<Participant>>,
    done: Option<Committed>,
}

impl Tx<'_> {
    /// The transaction id.
    pub fn txid(&self) -> &str {
        &self.txid
    }

    /// The correlation id carried through every event this transaction causes.
    pub fn trace_id(&self) -> &str {
        &self.trace
    }

    /// Sets the idempotency key: committing a second transaction with the same
    /// key within [`IDEM_WINDOW`] records is a no-op that returns the first
    /// result. Without one the transaction id is the key (which makes
    /// re-running [`Tx::commit`] after an ambiguous failure safe).
    pub fn idempotency_key(&mut self, key: &str) -> &mut Self {
        self.idem = Some(key.to_owned());
        self
    }

    fn slot(&mut self, table: &str) -> Result<&mut Vec<DataRow>> {
        if self.prepared.is_some() {
            return Err(mt(
                K::Invalid,
                "BARN-MT-012",
                "the transaction is already being committed",
            ));
        }
        check_table(table)?;
        let i = match self.ops.iter().position(|(t, _)| t == table) {
            Some(i) => i,
            None => {
                if self.ops.len() >= MAX_PARTICIPANTS {
                    return Err(mt(
                        K::Invalid,
                        "BARN-MT-012",
                        "too many tables in one transaction",
                    ));
                }
                self.ops.push((table.to_owned(), Vec::new()));
                self.ops.len() - 1
            }
        };
        Ok(&mut self.ops[i].1)
    }

    /// Key-checked (read-modify-write) commit: the transaction is valid only
    /// if `table` is still at `version` when it commits, that is, no other
    /// transaction touched the table since the reader saw `version` (take it
    /// from [`GroupSnapshot::table_version`]). Otherwise nothing is written
    /// visible and [`Tx::commit`] fails with BARN-MT-008 (`Conflict`): re-read
    /// and retry. This is table granularity, the spec's `base_version`.
    pub fn expect_version(&mut self, table: &str, version: i64) -> Result<&mut Self> {
        if self.prepared.is_some() {
            return Err(mt(
                K::Invalid,
                "BARN-MT-012",
                "the transaction is already being committed",
            ));
        }
        check_table(table)?;
        self.expect.insert(table.to_owned(), version);
        Ok(self)
    }

    /// Upserts rows in `table` (a repeated key resolves to its last occurrence).
    pub fn put(&mut self, table: &str, rows: &[Row]) -> Result<&mut Self> {
        let ts = self.ts;
        let slot = self.slot(table)?;
        let base = slot.len() as i64;
        let mut rs = rows_to_data(rows, ts)?;
        for (i, r) in rs.iter_mut().enumerate() {
            r.ord = base + i as i64;
        }
        slot.extend(rs);
        Ok(self)
    }

    /// Writes tombstones for `keys` in `table`.
    pub fn delete<K2: AsRef<str>>(&mut self, table: &str, keys: &[K2]) -> Result<&mut Self> {
        let ts = self.ts;
        let slot = self.slot(table)?;
        let base = slot.len() as i64;
        let mut rs = keys_to_tombstones(keys, ts)?;
        for (i, r) in rs.iter_mut().enumerate() {
            r.ord = base + i as i64;
        }
        slot.extend(rs);
        Ok(self)
    }

    /// Commits: every table's new version becomes visible together, or none
    /// does. Safe to call again after any error: the same transaction id is
    /// recognised if the first attempt landed (nothing is applied twice).
    pub fn commit(&mut self, ctx: &Context) -> Result<Committed> {
        if let Some(c) = &self.done {
            return Ok(c.clone());
        }
        let started = Instant::now();
        let r = self.commit_inner(ctx);
        obs::observe("barn_mt_commit_duration_seconds", started.elapsed());
        match &r {
            Ok(c) => {
                let outcome = if c.replayed { "replayed" } else { "committed" };
                obs::counter!("barn_mt_tx_total", "outcome" => outcome);
                obs::event!(
                    Level::Info,
                    COMP,
                    if c.replayed {
                        "tx_idempotent_replay"
                    } else {
                        "tx_committed"
                    },
                    if c.replayed {
                        "the idempotency key had already committed; nothing was written"
                    } else {
                        "a multi-table transaction committed atomically"
                    },
                    group = self.g.name.as_str(),
                    trace_id = self.trace.as_str(),
                    txid = c.txid.as_str(),
                    seq = c.seq,
                    tables = c.versions.len(),
                    duration_us = started.elapsed().as_micros() as u64
                );
            }
            Err(e) => {
                obs::counter!("barn_mt_tx_total", "outcome" => "failed");
                let code = code_of(e);
                obs::event!(
                    Level::Error,
                    COMP,
                    "tx_failed",
                    "a multi-table transaction did not commit; if the cause is a store error it may have landed, so call commit again",
                    error_code = code,
                    group = self.g.name.as_str(),
                    trace_id = self.trace.as_str(),
                    txid = self.txid.as_str(),
                    cause = e.to_string(),
                    hint = "see ERRORS.md for this code"
                );
            }
        }
        if let Ok(c) = &r {
            self.done = Some(c.clone());
        }
        r
    }

    fn commit_inner(&mut self, ctx: &Context) -> Result<Committed> {
        let g = self.g;
        if self.ops.is_empty() || self.ops.iter().any(|(_, r)| r.is_empty()) {
            return Err(mt(
                K::Invalid,
                "BARN-MT-012",
                "a transaction needs at least one row per table it names",
            ));
        }
        let parts = match &self.prepared {
            Some(p) => p.clone(),
            None => {
                let p = g.prepare(ctx, &self.ops)?;
                obs::event!(
                    Level::Debug,
                    COMP,
                    "tx_data_written",
                    "data files written; they are invisible until the record commits",
                    group = g.name.as_str(),
                    trace_id = self.trace.as_str(),
                    txid = self.txid.as_str(),
                    files = p.len()
                );
                self.prepared = Some(p.clone());
                p
            }
        };
        let mut parts = parts;
        for t in self.expect.keys() {
            if !parts.iter().any(|p| &p.table == t) {
                return Err(mt(
                    K::Invalid,
                    "BARN-MT-012",
                    format!(
                        "expect_version names table {t:?}, which the transaction does not write"
                    ),
                ));
            }
        }
        for p in &mut parts {
            p.base_version = self.expect.get(&p.table).copied();
        }
        let idem = self.idem.clone().unwrap_or_else(|| self.txid.clone());
        for attempt in 0..g.io.cfg.max_attempts {
            if attempt > 0 {
                g.io.backoff(ctx, attempt)?;
            }
            let rp = g.replay(ctx, None)?;
            if let Some(h) = rp.state.idem.get(&idem)
                && h.seq.saturating_add(IDEM_WINDOW) > rp.state.seq
            {
                return Ok(Committed {
                    seq: h.seq,
                    txid: h.txid.clone(),
                    versions: h.versions.clone(),
                    replayed: h.txid != self.txid,
                });
            }
            for p in &parts {
                if !rp.state.tables.contains_key(&p.table) {
                    return Err(mt(
                        K::Invalid,
                        "BARN-MT-005",
                        format!(
                            "table {:?} is not a member of group {:?}; call Group::adopt first",
                            p.table, g.name
                        ),
                    ));
                }
            }
            for p in &parts {
                if let (Some(b), Some(cur)) = (p.base_version, rp.state.tables.get(&p.table))
                    && cur.version != b
                {
                    obs::counter!("barn_mt_tx_total", "outcome" => "expectation_failed");
                    return Err(mt(
                        K::Conflict,
                        "BARN-MT-008",
                        format!(
                            "table {:?} is at version {} but the transaction expected {b}; re-read and retry",
                            p.table, cur.version
                        ),
                    ));
                }
            }
            g.check_fresh(&parts)?;
            let rec = TxRecord {
                seq: rp.state.seq + 1,
                txid: self.txid.clone(),
                parent_seq: rp.state.seq,
                ts: self.ts,
                writer: g.writer.clone(),
                idem: idem.clone(),
                trace: self.trace.clone(),
                participants: parts.clone(),
            };
            if !g.land(ctx, &rec)? {
                obs::counter!("barn_mt_lost_race_total");
                obs::event!(
                    Level::Debug,
                    COMP,
                    "tx_lost_race",
                    "another writer took the next group seq; re-reading the head",
                    group = g.name.as_str(),
                    trace_id = self.trace.as_str(),
                    seq = rec.seq,
                    attempt = attempt
                );
                continue;
            }
            let after = g.finish(ctx, rec.seq, &self.trace).map_err(|e| {
                mt(
                    K::Store,
                    "BARN-MT-011",
                    format!("record {} landed but its outcome could not be read ({e}); call commit again to resolve", rec.seq),
                )
            })?;
            return match after.tail.last() {
                Some((_, Outcome::Valid(v))) => Ok(Committed {
                    seq: rec.seq,
                    txid: self.txid.clone(),
                    versions: v.clone(),
                    replayed: false,
                }),
                Some((_, Outcome::Void(why))) => {
                    if let Some(h) = after.state.idem.get(&idem) {
                        return Ok(Committed {
                            seq: h.seq,
                            txid: h.txid.clone(),
                            versions: h.versions.clone(),
                            replayed: true,
                        });
                    }
                    obs::counter!("barn_mt_void_total");
                    obs::event!(
                        Level::Warn,
                        COMP,
                        "tx_void",
                        "the record landed but replays as void; nothing is visible",
                        error_code = "BARN-MT-008",
                        group = g.name.as_str(),
                        trace_id = self.trace.as_str(),
                        seq = rec.seq,
                        rule = why.as_str(),
                        hint = "re-plan the transaction on the new head"
                    );
                    Err(mt(
                        K::Conflict,
                        "BARN-MT-008",
                        format!("record {} is void: {why}", rec.seq),
                    ))
                }
                None => Err(corrupt(
                    "BARN-MT-003: record landed but is not in the replay",
                )),
            };
        }
        Err(mt(
            K::RetriesExhausted,
            "BARN-MT-009",
            format!(
                "commit retries exhausted after {} attempts",
                g.io.cfg.max_attempts
            ),
        ))
    }
}

fn code_of(e: &Error) -> &'static str {
    let m = e.message();
    for c in [
        "BARN-MT-001",
        "BARN-MT-003",
        "BARN-MT-004",
        "BARN-MT-005",
        "BARN-MT-006",
        "BARN-MT-007",
        "BARN-MT-008",
        "BARN-MT-009",
        "BARN-MT-010",
        "BARN-MT-011",
        "BARN-MT-012",
        "BARN-MT-014",
        "BARN-MT-016",
        "BARN-MT-017",
    ] {
        if m.contains(c) {
            return c;
        }
    }
    "BARN-MT-011"
}

/// One consistent view of every member table at one group seq.
#[derive(Debug)]
pub struct GroupSnapshot<'a> {
    g: &'a Group,
    seq: i64,
    tables: BTreeMap<String, Arc<State>>,
}

impl GroupSnapshot<'_> {
    /// The group seq this snapshot reflects.
    pub fn seq(&self) -> i64 {
        self.seq
    }

    /// The member tables at this seq.
    pub fn tables(&self) -> Vec<&str> {
        self.tables.keys().map(String::as_str).collect()
    }

    /// The version `table` had at this seq.
    pub fn table_version(&self, table: &str) -> Option<i64> {
        self.tables.get(table).map(|s| s.version)
    }

    fn snap(&self, table: &str) -> Result<(Arc<Table>, Arc<State>)> {
        let s = self.tables.get(table).ok_or_else(|| {
            mt(
                K::NoVersion,
                "BARN-MT-005",
                format!(
                    "table {table:?} is not a member of this group at seq {}",
                    self.seq
                ),
            )
        })?;
        Ok((self.g.member(table)?, Arc::clone(s)))
    }

    /// The live value of `key` in `table` at this seq.
    pub fn get(&self, ctx: &Context, table: &str, key: &str) -> Result<(Record, bool)> {
        let (t, s) = self.snap(table)?;
        Snapshot { t: &t, s }.get(ctx, key)
    }

    /// Every live row of `table` whose key starts with `prefix`, at this seq.
    pub fn scan(&self, ctx: &Context, table: &str, prefix: &str) -> Result<Vec<Record>> {
        let (t, s) = self.snap(table)?;
        Snapshot { t: &t, s }.scan(ctx, prefix)
    }
}

/// The group's view of every member at one seq, cached by a plain table
/// handle so an unchanged group costs two GETs to re-check.
#[derive(Clone)]
pub(crate) struct GroupCache {
    pub(crate) name: String,
    pub(crate) seq: i64,
    pub(crate) tables: Arc<BTreeMap<String, Arc<State>>>,
}

/// A member table written outside the group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableFault {
    /// The table.
    pub table: String,
    /// The version at which the fork starts.
    pub version: i64,
    /// What was found.
    pub reason: String,
}

/// The audit view: every record, and every table fault found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Audit {
    /// Records, oldest first (void ones included).
    pub records: Vec<AuditRecord>,
    /// Member tables written outside the group; empty when healthy.
    pub faults: Vec<TableFault>,
}
