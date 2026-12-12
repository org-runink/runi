// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The table handle: open, commit, checkpoint, read, merge.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError, RwLock, Weak};
use std::time::{Duration, SystemTime};

use runi_avro::CODEC_DEFLATE;
use runi_context::{Context, Wake};
use runi_seal::Sealer;

use crate::cache::{DataFile, Run, merge_runs};
use crate::data::{
    DataRow, PutRow, ROW_SCHEMA, data_file_created, marshal_put_row, marshal_row, micros,
    unmarshal_row,
};
use crate::error::{Error, ErrorKind, Result, check};
use crate::filestore::hex;
use crate::log::{
    CHECKPOINT_SCHEMA, FileEntry, LogEntry, OP_APPEND, OP_IMPORT, State, corrupt, marshal_cp,
    unmarshal_cp,
};
use crate::store::{SealingStore, Store};
use crate::{Change, MAX_COMMIT_AGE, Record, Row};

/// A clock: `SystemTime::now` unless a test winds its own.
pub type Clock = Arc<dyn Fn() -> SystemTime + Send + Sync>;

/// How a [`Table`] behaves. Build it from `Options::default()`.
#[derive(Clone)]
pub struct Options {
    pub(crate) max_attempts: u32,
    pub(crate) checkpoint_every: i64,
    pub(crate) small_file_bytes: i64,
    pub(crate) tombstone_ratio: f64,
    pub(crate) clock: Clock,
    pub(crate) backoff_base: Duration,
    pub(crate) backoff_max: Duration,
    pub(crate) read_cache_bytes: usize,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            max_attempts: 32,
            checkpoint_every: 10,
            small_file_bytes: 1 << 20,
            tombstone_ratio: 0.3,
            clock: Arc::new(SystemTime::now),
            backoff_base: Duration::from_millis(2),
            backoff_max: Duration::from_millis(250),
            read_cache_bytes: crate::cache::DEFAULT_CACHE_BYTES,
        }
    }
}

impl std::fmt::Debug for Options {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Options")
            .field("max_attempts", &self.max_attempts)
            .field("checkpoint_every", &self.checkpoint_every)
            .field("small_file_bytes", &self.small_file_bytes)
            .field("tombstone_ratio", &self.tombstone_ratio)
            .field("read_cache_bytes", &self.read_cache_bytes)
            .finish_non_exhaustive()
    }
}

impl Options {
    /// Bounds how many times a commit retries after losing the race for the
    /// next version (default 32; below 1 means 1).
    #[must_use]
    pub fn max_attempts(mut self, n: u32) -> Self {
        self.max_attempts = n.max(1);
        self
    }

    /// Writes a checkpoint every `k` versions (default 10; 0 disables writing
    /// them — reading still uses any that exist).
    #[must_use]
    pub fn checkpoint_interval(mut self, k: i64) -> Self {
        self.checkpoint_every = k;
        self
    }

    /// Which files [`Table::compact`] merges: files smaller than
    /// `small_file_bytes`, and files whose tombstone fraction is at least
    /// `tombstone_ratio`. Defaults: 1 MiB and 0.3.
    #[must_use]
    pub fn compaction(mut self, small_file_bytes: i64, tombstone_ratio: f64) -> Self {
        self.small_file_bytes = small_file_bytes;
        self.tombstone_ratio = tombstone_ratio;
        self
    }

    /// Bounds the decoded rows a table handle keeps in memory between reads
    /// (default 64 MiB; 0 keeps nothing, so every read decodes its files again).
    /// Data files never change, so a kept file is exactly what a read would
    /// decode again.
    #[must_use]
    pub fn read_cache_bytes(mut self, bytes: usize) -> Self {
        self.read_cache_bytes = bytes;
        self
    }

    /// Replaces `SystemTime::now` (tests).
    #[must_use]
    pub fn clock(mut self, now: impl Fn() -> SystemTime + Send + Sync + 'static) -> Self {
        self.clock = Arc::new(now);
        self
    }
}

/// Fault switches for the paths no caller can reach (tests only).
#[cfg(test)]
#[derive(Default)]
pub(crate) struct TestHooks {
    pub(crate) fail_rand: std::sync::atomic::AtomicBool,
    pub(crate) fail_encode_rows: std::sync::atomic::AtomicBool,
    pub(crate) fail_encode_cp: std::sync::atomic::AtomicBool,
    pub(crate) fail_marshal_log: std::sync::atomic::AtomicBool,
    #[allow(clippy::type_complexity)]
    pub(crate) wait_between_plans: Mutex<Option<Box<dyn Fn(u32) -> Result<()> + Send + Sync>>>,
}

#[derive(Default)]
struct Head {
    /// Newest head this handle has read; immutable once set.
    cache: Option<Arc<State>>,
    /// The cache is a version this handle itself published, so the next commit
    /// may guess the next version instead of reading the head.
    at_head: bool,
}

/// What a commit publishes.
#[derive(Debug, Clone, Default)]
pub(crate) struct Action {
    pub(crate) op: &'static str,
    pub(crate) add: Vec<FileEntry>,
    pub(crate) remove: Vec<String>,
    /// The log entry's timestamp; the clock when `None`.
    pub(crate) ts: Option<i64>,
}

/// Who encrypts a table's objects at rest.
#[derive(Clone)]
pub(crate) enum Sealing {
    /// barn seals every object with runi-seal before the store sees it
    /// (for stores that hold plaintext bytes).
    Barn(Arc<dyn Sealer>),
    /// The store seals every object itself ([`SealingStore`]); barn hands it
    /// its plaintext objects.
    Store,
}

/// A handle on one scope's table. It is `Send + Sync`, and any number of
/// tables — in this process or others — may write the same table.
pub struct Table {
    pub(crate) st: Arc<dyn Store>,
    pub(crate) sealing: Sealing,
    pub(crate) root: String,
    scope: String,
    table: String,
    writer: String,
    pub(crate) cfg: Options,
    head: RwLock<Head>,
    cp_err: Mutex<Option<Error>>,
    jitter: AtomicU64,
    gcache: Mutex<Option<crate::group::GroupCache>>,
    pub(crate) dcache: crate::cache::DataCache,
    #[cfg(test)]
    pub(crate) hooks: TestHooks,
}

impl std::fmt::Debug for Table {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Table")
            .field("scope", &self.scope)
            .field("table", &self.table)
            .field("writer", &self.writer)
            .finish_non_exhaustive()
    }
}

/// `^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$`
fn valid_name(n: &str) -> bool {
    let b = n.as_bytes();
    !b.is_empty()
        && b.len() <= 128
        && b[0].is_ascii_alphanumeric()
        && b[1..]
            .iter()
            .all(|&c| c.is_ascii_alphanumeric() || c == b'.' || c == b'_' || c == b'-')
}

fn rand_hex_raw(n: usize) -> Result<String> {
    let mut b = vec![0u8; n];
    // Data file names and writer ids must be unpredictable: two writers that
    // pick the same name overwrite each other's data outside the commit
    // protocol. There is no safe fallback, so the write stops.
    runi_seal::random(&mut b)
        .map_err(|e| Error::with_source(ErrorKind::Seal, e).context("barn: random source"))?;
    Ok(hex(&b))
}

/// The AAD an object is sealed under: domain, NUL, the object's full key.
pub(crate) fn aad(key: &str) -> Vec<u8> {
    let mut a = Vec::with_capacity(10 + key.len());
    a.extend_from_slice(b"runi-barn\0");
    a.extend_from_slice(key.as_bytes());
    a
}

fn workers_max() -> usize {
    static N: OnceLock<usize> = OnceLock::new();
    *N.get_or_init(|| std::thread::available_parallelism().map_or(1, |n| n.get()))
}

/// Reads at most this many data files at once.
const READ_PARALLELISM: usize = 8;

struct Sleeper {
    m: Mutex<()>,
    cv: Condvar,
}

impl Wake for Sleeper {
    fn wake(&self) {
        let _g = self.m.lock().unwrap_or_else(PoisonError::into_inner);
        self.cv.notify_all();
    }
}

/// Sleeps `d`, returning early with the context's error if it ends.
pub(crate) fn sleep_ctx(ctx: &Context, d: Duration) -> Result<()> {
    check(ctx)?;
    if !ctx.can_end() {
        std::thread::sleep(d);
        return Ok(());
    }
    let (timer, _cancel) = ctx.with_timeout(d);
    let s = Arc::new(Sleeper {
        m: Mutex::new(()),
        cv: Condvar::new(),
    });
    let w = Arc::downgrade(&s);
    let r = timer.wait(|| w as Weak<dyn Wake>, &s.m, &s.cv, |_| false);
    match r {
        Ok(_) => Ok(()),
        Err(_) => check(ctx), // the timer's own deadline is not an error
    }
}

/// The smallest byte string greater than every string with prefix `p`, and
/// `None` when there is none (`p` empty or all 0xff).
pub(crate) fn prefix_end(p: &str) -> Option<Vec<u8>> {
    let mut b = p.as_bytes().to_vec();
    while let Some(&last) = b.last() {
        if last < 0xff {
            *b.last_mut()? += 1;
            return Some(b);
        }
        b.pop();
    }
    None
}

/// Whether a file with keys in [min, max] can hold a key with `prefix`.
pub(crate) fn may_hold(f: &FileEntry, prefix: &str, end: Option<&[u8]>) -> bool {
    if f.max_key.as_str() < prefix {
        return false;
    }
    !matches!(end, Some(e) if f.min_key.as_bytes() >= e)
}

impl Table {
    /// Opens a handle on `tables/<scope>/<table>/` in `store`, sealing every
    /// object with `sealer`. It does no I/O: an empty table is simply one with
    /// no log entries yet (version 0). Names must match
    /// `^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$`.
    pub fn open(
        store: impl Store + 'static,
        sealer: impl Sealer + 'static,
        scope: &str,
        table: &str,
        opts: Options,
    ) -> Result<Table> {
        Self::open_arc(Arc::new(store), Arc::new(sealer), scope, table, opts)
    }

    /// Opens `tables/<scope>/<table>/` on a store that seals every object
    /// itself. barn adds no runi-seal layer: the store receives exactly the
    /// objects barn writes (JSON log entries, Avro OCF data and checkpoints,
    /// the `_checkpoint/_last` hint).
    pub fn open_on_sealing_store(
        store: impl SealingStore + 'static,
        scope: &str,
        table: &str,
        opts: Options,
    ) -> Result<Table> {
        Self::open_on_sealing_store_arc(Arc::new(store), scope, table, opts)
    }

    /// [`Table::open_on_sealing_store`] for a store already behind an `Arc`.
    pub fn open_on_sealing_store_arc(
        store: Arc<dyn SealingStore>,
        scope: &str,
        table: &str,
        opts: Options,
    ) -> Result<Table> {
        Self::open_with(store, Sealing::Store, scope, table, opts)
    }

    /// [`Table::open`] for a store and sealer already behind `Arc`s.
    pub fn open_arc(
        store: Arc<dyn Store>,
        sealer: Arc<dyn Sealer>,
        scope: &str,
        table: &str,
        opts: Options,
    ) -> Result<Table> {
        Self::open_with(store, Sealing::Barn(sealer), scope, table, opts)
    }

    pub(crate) fn open_with(
        store: Arc<dyn Store>,
        sealing: Sealing,
        scope: &str,
        table: &str,
        mut opts: Options,
    ) -> Result<Table> {
        for n in [scope, table] {
            if !valid_name(n) {
                return Err(Error::new(
                    ErrorKind::Invalid,
                    format!(
                        "barn: invalid scope/table name {n:?} (want ^[A-Za-z0-9][A-Za-z0-9._-]{{0,127}}$)"
                    ),
                ));
            }
        }
        opts.max_attempts = opts.max_attempts.max(1);
        let opts_cache = opts.read_cache_bytes;
        let mut seed = [0u8; 8];
        runi_seal::random(&mut seed).map_err(|e| Error::with_source(ErrorKind::Seal, e))?;
        Ok(Table {
            st: store,
            sealing,
            root: format!("tables/{scope}/{table}/"),
            scope: scope.to_owned(),
            table: table.to_owned(),
            writer: rand_hex_raw(8)?,
            cfg: opts,
            head: RwLock::new(Head::default()),
            cp_err: Mutex::new(None),
            jitter: AtomicU64::new(u64::from_le_bytes(seed)),
            gcache: Mutex::new(None),
            dcache: crate::cache::DataCache::new(opts_cache),
            #[cfg(test)]
            hooks: TestHooks::default(),
        })
    }

    /// The scope this handle addresses.
    pub fn scope(&self) -> &str {
        &self.scope
    }

    /// The table name this handle addresses.
    pub fn name(&self) -> &str {
        &self.table
    }

    /// The object that marks this table as a member of a commit group.
    pub(crate) fn group_marker_key(&self) -> String {
        format!("{}_group", self.root)
    }

    /// Refuses a direct commit on a table that belongs to a commit group
    /// (BARN-MT-004): the group's `_tx` stream is that table's commit point,
    /// and a second writer on `_log/` would fork it.
    pub(crate) fn ensure_ungrouped(&self, ctx: &Context) -> Result<()> {
        match self.read_object(ctx, &self.group_marker_key()) {
            Err(e) if e.is(ErrorKind::NotFound) => Ok(()),
            Ok(_) => Err(Error::new(
                ErrorKind::Invalid,
                format!(
                    "barn: BARN-MT-004: table {:?} belongs to a commit group; commit through the group (Group::begin)",
                    self.table
                ),
            )),
            Err(e) => Err(e.context("barn: read group marker")),
        }
    }

    /// A member table's `_log` is a cache of its group's commit stream. Before
    /// a plain reader reads, bring it up to the group head, so a crash between
    /// two tables' roll-forwards never shows a plain reader a different table
    /// than a group reader sees. An ungrouped table costs one failed GET; the group's view (not the possibly lagging `_log`) is what is served.
    pub(crate) fn group_view(&self, ctx: &Context) -> Result<Option<Arc<State>>> {
        let body = match self.read_object(ctx, &self.group_marker_key()) {
            Err(e) if e.is(ErrorKind::NotFound) => return Ok(None),
            Ok(body) => body,
            Err(e) => return Err(e.context("barn: read group marker")),
        };
        let name = String::from_utf8(body).map_err(|_| corrupt("group marker is not UTF-8"))?;
        let g = crate::group::Group::open_with(
            Arc::clone(&self.st),
            self.sealing.clone(),
            &self.scope,
            &name,
            self.cfg.clone(),
        )?;
        // Warm path: an unchanged group costs the hint and one probe GET.
        let cached = self
            .gcache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(c) = cached
            && c.name == name
            && g.head_is(ctx, c.seq)?
        {
            return Ok(c.tables.get(&self.table).cloned());
        }
        let c = g.catch_up(ctx)?;
        let s = c.tables.get(&self.table).cloned();
        *self.gcache.lock().unwrap_or_else(PoisonError::into_inner) = Some(c);
        Ok(s)
    }

    /// A handle on another table of the same scope, same store, same sealing.
    pub(crate) fn sibling(&self, table: &str) -> Result<Table> {
        Self::open_with(
            Arc::clone(&self.st),
            self.sealing.clone(),
            &self.scope,
            table,
            self.cfg.clone(),
        )
    }

    pub(crate) fn rand_hex(&self, n: usize) -> Result<String> {
        #[cfg(test)]
        if self.hooks.fail_rand.load(Ordering::Relaxed) {
            return Err(Error::new(
                ErrorKind::Seal,
                "barn: random source: entropy pool drained",
            ));
        }
        rand_hex_raw(n)
    }

    pub(crate) fn now(&self) -> SystemTime {
        (self.cfg.clock)()
    }

    // ── sealed objects ──────────────────────────────────────────────────────

    pub(crate) fn seal(&self, key: &str, plaintext: &[u8]) -> Result<Vec<u8>> {
        match &self.sealing {
            Sealing::Barn(s) => s.seal(&aad(key), plaintext).map_err(|e| {
                Error::with_source(ErrorKind::Seal, e).context(format_args!("barn: seal {key}"))
            }),
            Sealing::Store => Ok(plaintext.to_vec()),
        }
    }

    pub(crate) fn open_sealed(&self, key: &str, sealed: &[u8]) -> Result<Vec<u8>> {
        match &self.sealing {
            Sealing::Barn(s) => s.open(&aad(key), sealed).map_err(|e| {
                Error::with_source(ErrorKind::Corrupt, e)
                    .context(format_args!("barn: corrupt table: {key} does not open"))
            }),
            Sealing::Store => Ok(sealed.to_vec()),
        }
    }

    /// Seals `plaintext` and atomically creates `key` with it.
    pub(crate) fn write_new(&self, ctx: &Context, key: &str, plaintext: &[u8]) -> Result<()> {
        let sealed = self.seal(key, plaintext)?;
        self.st.put_if_absent(ctx, key, &sealed)
    }

    /// Seals `plaintext` and stores it under `key`, replacing what is there.
    pub(crate) fn write_replace(&self, ctx: &Context, key: &str, plaintext: &[u8]) -> Result<()> {
        let sealed = self.seal(key, plaintext)?;
        self.st.put(ctx, key, &sealed)
    }

    /// Reads and opens `key`. A store failure keeps its kind; an object that
    /// does not open (not sealed, tampered, wrong key ring, moved from another
    /// key) is `Corrupt`.
    pub(crate) fn read_object(&self, ctx: &Context, key: &str) -> Result<Vec<u8>> {
        let sealed = self.st.get(ctx, key)?;
        self.open_sealed(key, &sealed)
    }

    // ── keys ────────────────────────────────────────────────────────────────

    pub(crate) fn log_key(&self, v: i64) -> String {
        format!("{}_log/{v:020}.json", self.root)
    }

    pub(crate) fn checkpoint_key(&self, v: i64) -> String {
        format!("{}_checkpoint/{v:020}.avro", self.root)
    }

    pub(crate) fn last_key(&self) -> String {
        format!("{}_checkpoint/_last", self.root)
    }

    /// Lists `dir` (under the root) and returns the versions of objects named
    /// `%020d<ext>`, ascending. Other names are ignored.
    pub(crate) fn list_versions(&self, ctx: &Context, dir: &str, ext: &str) -> Result<Vec<i64>> {
        let prefix = format!("{}{dir}", self.root);
        let keys = self
            .st
            .list(ctx, &prefix)
            .map_err(|e| e.context(format_args!("barn: list {dir}")))?;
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

    pub(crate) fn read_log(&self, ctx: &Context, v: i64) -> Result<LogEntry> {
        let body = self
            .read_object(ctx, &self.log_key(v))
            .map_err(|e| e.context(format_args!("barn: read log v{v}")))?;
        let e = LogEntry::from_json(&body).map_err(|m| corrupt(format!("log v{v}: {m}")))?;
        if e.version != v {
            return Err(corrupt(format!(
                "log object v{v} says version {}",
                e.version
            )));
        }
        Ok(e)
    }

    // ── state ───────────────────────────────────────────────────────────────

    /// The log's extent: (floor, head). The floor is the first version the log
    /// holds — 1, or the version a snapshot import restored the table at.
    pub(crate) fn log_extent(&self, ctx: &Context) -> Result<(i64, i64)> {
        let logs = self.list_versions(ctx, "_log/", ".json")?;
        let (Some(&floor), Some(&head)) = (logs.first(), logs.last()) else {
            return Ok((1, 0));
        };
        if head - floor + 1 != logs.len() as i64 {
            return Err(corrupt(format!(
                "{} log entries but head is v{head} (gap in the log)",
                logs.len()
            )));
        }
        Ok((floor, head))
    }

    /// The state at `target` (`None` = head).
    ///
    /// Head discovery is a LIST of `_log/`; the base it replays from is the
    /// newest of (this handle's cached head, the checkpoint the `_last` hint
    /// names — or, for time travel, the newest checkpoint ≤ target). Log
    /// entries are never deleted, so a missing or stale hint or checkpoint only
    /// costs replay, never correctness.
    pub(crate) fn load_state(&self, ctx: &Context, target: Option<i64>) -> Result<Arc<State>> {
        if target.is_none()
            && let Some(s) = self.unchanged_head(ctx)
        {
            return Ok(s);
        }
        let (floor, head) = self.log_extent(ctx)?;
        let at_head = target.is_none_or(|t| t == head);
        let target = target.unwrap_or(head);
        if target > head {
            return Err(Error::new(
                ErrorKind::NoVersion,
                format!("barn: no such version: v{target} (head is v{head})"),
            ));
        }
        if floor > 1 && target < floor {
            return Err(Error::new(
                ErrorKind::NoVersion,
                format!("barn: no such version: v{target} (the table was restored at v{floor})"),
            ));
        }

        let mut base = {
            let h = self.head.read().unwrap_or_else(PoisonError::into_inner);
            match &h.cache {
                Some(c) if c.version <= target && c.floor == floor => Some(Arc::clone(c)),
                _ => None,
            }
        }
        .unwrap_or_else(|| Arc::new(State::at(floor - 1, floor, HashMap::new())));

        // A base already at the target needs no checkpoint: the hint and the
        // listing could only name an older one.
        let cp = if base.version == target {
            0
        } else {
            self.best_checkpoint(ctx, target, at_head)?
        };
        if cp > base.version && cp >= floor {
            match self.read_checkpoint(ctx, cp, floor) {
                Ok(s) => base = Arc::new(s),
                // A checkpoint that is missing or does not decode (or open) is
                // skipped: replay from the older base is still correct.
                Err(e) if e.is(ErrorKind::NotFound) || e.is(ErrorKind::Corrupt) => {}
                // The store failed. Falling back would hide that and quietly
                // turn every read into a replay of the whole log.
                Err(e) => return Err(e.context(format_args!("barn: read checkpoint v{cp}"))),
            }
        }

        let mut owned: Option<State> = None;
        for v in base.version + 1..=target {
            let e = self.read_log(ctx, v)?;
            if v == floor && floor > 1 && e.op != OP_IMPORT {
                return Err(corrupt(format!(
                    "the log starts at v{floor}, which is not an import (entries are missing)"
                )));
            }
            // base is shared; the replay's own copy is not.
            let s = owned.get_or_insert_with(|| (*base).clone());
            s.apply_here(&e)?;
        }
        let s = owned.map_or(base, Arc::new);
        if at_head {
            self.remember(&s);
        }
        Ok(s)
    }

    /// How many head reads in a row may trust the cached head before the log
    /// is listed in full again (the listing also checks the whole extent).
    pub(crate) const FULL_CHECK_EVERY: u64 = 4096; // a power of two

    /// The cached head, when the log provably has nothing newer: the object
    /// that would be the next version does not exist. A newer version, any
    /// store error, or every `FULL_CHECK_EVERY`th read falls back to the full
    /// listing, which then answers (and reports errors) exactly as before.
    fn unchanged_head(&self, ctx: &Context) -> Option<Arc<State>> {
        let c = {
            let h = self.head.read().unwrap_or_else(PoisonError::into_inner);
            Arc::clone(h.cache.as_ref()?)
        };
        // Counted per thread: a shared counter would be the one cache line every
        // concurrent reader fights over.
        thread_local! {
            static READS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
        }
        let n = READS.with(|c| {
            c.set(c.get().wrapping_add(1));
            c.get()
        });
        if n & (Self::FULL_CHECK_EVERY - 1) == 0 || check(ctx).is_err() {
            return None;
        }
        match self.st.get(ctx, &self.log_key(c.version + 1)) {
            Err(e) if e.is(ErrorKind::NotFound) => Some(c),
            _ => None,
        }
    }

    fn remember(&self, s: &Arc<State>) {
        let mut h = self.head.write().unwrap_or_else(PoisonError::into_inner);
        if h.cache
            .as_ref()
            .is_none_or(|c| s.version > c.version || c.floor != s.floor)
        {
            h.cache = Some(Arc::clone(s));
        }
    }

    /// The state this handle may commit on top of without re-reading the log
    /// (set only by a commit this handle won), taken out of the cache so a commit that holds the only reference can extend it in place. The
    /// commit puts the new head back when it wins; if it does not, the next
    /// read loads the head again.
    fn take_speculative_head(&self) -> Option<Arc<State>> {
        let mut h = self.head.write().unwrap_or_else(PoisonError::into_inner);
        if h.at_head { h.cache.take() } else { None }
    }

    fn won_version(&self, s: Arc<State>) {
        let mut h = self.head.write().unwrap_or_else(PoisonError::into_inner);
        if h.cache
            .as_ref()
            .is_none_or(|c| s.version > c.version || c.floor != s.floor)
        {
            h.cache = Some(s);
        }
        h.at_head = true;
    }

    fn lost_speculation(&self) {
        self.head
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .at_head = false;
    }

    /// Picks the checkpoint to start from, 0 for none. At the head it trusts
    /// the `_last` hint if present, parseable and ≤ target; otherwise (and for
    /// time travel) it lists `_checkpoint/`.
    fn best_checkpoint(&self, ctx: &Context, target: i64, at_head: bool) -> Result<i64> {
        if at_head
            && let Some(v) = self.read_hint(ctx)?
            && v > 0
            && v <= target
        {
            return Ok(v);
        }
        let cps = self.list_versions(ctx, "_checkpoint/", ".avro")?;
        Ok(cps.into_iter().filter(|&v| v <= target).max().unwrap_or(0))
    }

    /// Reads the `_checkpoint/_last` hint. `None` when there is no hint or it
    /// does not open or parse; an error only when the store failed.
    pub(crate) fn read_hint(&self, ctx: &Context) -> Result<Option<i64>> {
        match self.read_object(ctx, &self.last_key()) {
            Ok(body) => Ok(std::str::from_utf8(&body)
                .ok()
                .and_then(|s| s.trim().parse::<i64>().ok())),
            Err(e) if e.is(ErrorKind::NotFound) || e.is(ErrorKind::Corrupt) => Ok(None),
            Err(e) => Err(e.context("barn: read checkpoint hint")),
        }
    }

    pub(crate) fn read_checkpoint(&self, ctx: &Context, v: i64, floor: i64) -> Result<State> {
        let body = self.read_object(ctx, &self.checkpoint_key(v))?;
        let (_, files) = runi_avro::read_ocf_bytes(&body, unmarshal_cp)
            .map_err(|e| corrupt(format!("checkpoint v{v}: {e}")))?;
        let mut m = HashMap::with_capacity(files.len());
        for f in files {
            if f.version < floor.max(1) || f.version > v {
                return Err(corrupt(format!(
                    "checkpoint v{v} lists {} at v{}",
                    f.path, f.version
                )));
            }
            m.insert(f.path.clone(), f);
        }
        Ok(State::at(v, floor, m))
    }

    /// Stores `s` as `_checkpoint/<v>.avro` and advances the hint. A concurrent
    /// writer of the same checkpoint is fine (same content, first wins).
    pub(crate) fn write_checkpoint(&self, ctx: &Context, s: &State) -> Result<()> {
        #[cfg(test)]
        if self.hooks.fail_encode_cp.load(Ordering::Relaxed) {
            return Err(Error::new(
                ErrorKind::Encode,
                "barn: encode checkpoint: no entropy for the sync marker",
            ));
        }
        let mut buf = Vec::with_capacity(64 + s.files.len() * 96);
        runi_avro::write_ocf(
            &mut buf,
            CHECKPOINT_SCHEMA,
            CODEC_DEFLATE,
            s.sorted_files(),
            marshal_cp,
        )
        .map_err(|e| {
            Error::new(
                ErrorKind::Encode,
                format!("barn: encode checkpoint v{}: {e}", s.version),
            )
        })?;
        match self.write_new(ctx, &self.checkpoint_key(s.version), &buf) {
            Ok(()) => {}
            Err(e) if e.is(ErrorKind::Exists) => {}
            Err(e) => return Err(e),
        }
        // The hint is advisory: only move it forward. A store that cannot say
        // what the hint is fails the checkpoint write rather than overwrite a
        // hint it could not read.
        if let Some(cur) = self.read_hint(ctx)?
            && cur >= s.version
        {
            return Ok(());
        }
        self.write_replace(ctx, &self.last_key(), s.version.to_string().as_bytes())
    }

    // ── commit ──────────────────────────────────────────────────────────────

    /// Publishes `a` as the next log version, retrying lost races with jittered
    /// exponential backoff. A compaction whose removed files are no longer
    /// live returns `Conflict` for the caller to re-plan.
    ///
    /// A handle that has just won a version guesses the next one without
    /// listing the log: versions are dense, so if v+1 does not exist then v IS
    /// the head, and the atomic create decides. Losing the guess costs one
    /// create and falls back to reading the head.
    #[cfg(test)]
    pub(crate) fn commit(&self, ctx: &Context, a: &Action) -> Result<i64> {
        self.commit_tracked(ctx, a).0
    }

    /// Like `commit`, but also says whether any attempt saw `Exists` on its
    /// log key. Callers that clean up after a failed commit MUST pass that flag
    /// to [`Table::delete_unreferenced`].
    pub(crate) fn commit_tracked(&self, ctx: &Context, a: &Action) -> (Result<i64>, bool) {
        let mut saw_exists = false;
        if let Some(s) = self.take_speculative_head() {
            match self.attempt_commit_arc(ctx, a, s, &mut saw_exists) {
                Ok(Some(v)) => return (Ok(v), saw_exists),
                Ok(None) => {}
                Err(e) => return (Err(e), saw_exists),
            }
            self.lost_speculation();
        }
        for attempt in 0..self.cfg.max_attempts {
            if attempt > 0
                && let Err(e) = self.backoff(ctx, attempt)
            {
                return (Err(e), saw_exists);
            }
            let s = match self.load_state(ctx, None) {
                Ok(s) => s,
                Err(e) => return (Err(e), saw_exists),
            };
            match self.attempt_commit(ctx, a, &s, &mut saw_exists) {
                Ok(Some(v)) => return (Ok(v), saw_exists),
                Ok(None) => {}
                Err(e) => return (Err(e), saw_exists),
            }
        }
        (
            Err(Error::new(
                ErrorKind::RetriesExhausted,
                format!(
                    "barn: commit retries exhausted after {} attempts",
                    self.cfg.max_attempts
                ),
            )),
            saw_exists,
        )
    }

    /// Tries to publish `a` as the version after `s`. `Ok(None)` means another
    /// writer's entry holds the version (read back and compared, see
    /// [`Table::exists_is_ours`]) and the caller should re-read the head; an
    /// `Exists` that is this writer's own landed entry is `Ok(Some(version))`.
    /// Everything else is final.
    pub(crate) fn attempt_commit(
        &self,
        ctx: &Context,
        a: &Action,
        s: &Arc<State>,
        saw_exists: &mut bool,
    ) -> Result<Option<i64>> {
        self.attempt_commit_arc(ctx, a, Arc::clone(s), saw_exists)
    }

    /// [`Table::attempt_commit`] on a state the caller hands over. When nothing
    /// else holds it the next state is built in place, not copied.
    fn attempt_commit_arc(
        &self,
        ctx: &Context,
        a: &Action,
        s: Arc<State>,
        saw_exists: &mut bool,
    ) -> Result<Option<i64>> {
        // Checked on every attempt, so a writer that began before the table was
        // adopted is refused at its next try (the adopt fence makes it retry).
        self.ensure_ungrouped(ctx)?;
        let now = self.now();
        for f in &a.add {
            if let Some(created) = data_file_created(&f.path)
                && let Ok(age) = now.duration_since(created)
                && age > MAX_COMMIT_AGE
            {
                return Err(Error::new(
                    ErrorKind::StaleCommit,
                    format!(
                        "barn: commit too old to be vacuum-safe: {} written {age:?} ago",
                        f.path
                    ),
                ));
            }
        }
        for p in &a.remove {
            if !s.files.contains_key(p) {
                return Err(Error::new(
                    ErrorKind::Conflict,
                    format!(
                        "barn: commit conflict: {p} already removed by v≤{}",
                        s.version
                    ),
                ));
            }
        }
        let e = LogEntry {
            version: s.version + 1,
            parent: s.version,
            ts: a.ts.unwrap_or_else(|| micros(now)),
            writer: self.writer.clone(),
            add: a.add.clone(),
            remove: a.remove.clone(),
            op: a.op.to_owned(),
        };
        // Apply first: an entry that does not chain must not be published.
        // (Checking before the write means a refused action never reaches the store.)
        let next = match Arc::try_unwrap(s) {
            Ok(mut owned) => {
                owned.apply_here(&e)?;
                owned
            }
            Err(shared) => shared.apply(&e)?,
        };
        let body = self.marshal_log(&e)?;
        match self.write_new(ctx, &self.log_key(e.version), &body) {
            Ok(()) => {}
            Err(err) if err.is(ErrorKind::Exists) => {
                // Set the moment Exists is observed, before the read-back can
                // fail, so an Err below still reports it (see delete_unreferenced).
                *saw_exists = true;
                // Exists is "someone committed this version" only if it was not
                // us: a lost response followed by a retry sees our own entry.
                if !self.exists_is_ours(ctx, &e)? {
                    return Ok(None);
                }
            }
            Err(err) => return Err(err.context(format_args!("barn: commit v{}", e.version))),
        }
        let next = Arc::new(next);
        self.won_version(Arc::clone(&next));
        let k = self.cfg.checkpoint_every;
        if k > 0 && next.version % k == 0 {
            let cp = self.write_checkpoint(ctx, &next).err();
            *self.cp_err.lock().unwrap_or_else(PoisonError::into_inner) = cp;
        }
        Ok(Some(next.version))
    }

    /// `Exists` on `_log/<e.version>`: is the entry there OURS?
    ///
    /// A create whose response was lost and whose client retried sees `Exists`
    /// for its own commit. Reading the entry back and comparing writer (random
    /// per handle), op, parent, removed paths and added files tells a landed
    /// own commit (`true`: success at `e.version`) from a genuine lost race
    /// (`false`: re-read the head).
    ///
    /// The entry is never guessed at: if it cannot be read (store failure,
    /// unreadable, undecodable) the read is retried with
    /// [`Table::backoff`] up to [`Options::max_attempts`](crate::Options::max_attempts)
    /// times, then a `Store` error is returned. That kind is neither a lost
    /// race nor provably-unreferenced, so no caller deletes anything for it.
    fn exists_is_ours(&self, ctx: &Context, e: &LogEntry) -> Result<bool> {
        let mut last = None;
        for attempt in 0..self.cfg.max_attempts.max(1) {
            if attempt > 0 {
                self.backoff(ctx, attempt)?;
            }
            match self.read_log(ctx, e.version) {
                Ok(got) => return Ok(same_commit(&got, e)),
                // Absent: nothing of ours is at the key (the store said Exists
                // for an object it cannot show), so it is not our commit.
                Err(err) if err.is(ErrorKind::NotFound) => return Ok(false),
                Err(err) if err.is(ErrorKind::Canceled) || err.is(ErrorKind::DeadlineExceeded) => {
                    return Err(err);
                }
                Err(err) => last = Some(err),
            }
        }
        let cause = last.map(|e| e.to_string()).unwrap_or_default();
        Err(Error::new(
            ErrorKind::Store,
            format!(
                "barn: v{} exists but cannot be read back to tell whether it is this writer's own commit: {cause}",
                e.version
            ),
        ))
    }

    /// Deletes the data files of `a` that no log entry can reference.
    ///
    /// GUARD, independent of the read-back in [`Table::exists_is_ours`] so it
    /// survives a refactor of it: once any attempt of the commit saw `Exists`
    /// (`saw_exists`) NOTHING is deleted. That attempt may have been this
    /// writer's own landed commit, which references these files; deleting them
    /// would lose committed data. Only a commit that never saw `Exists` and
    /// failed before touching the log is known not to have landed. Orphans
    /// are vacuum's job.
    pub(crate) fn delete_unreferenced(&self, ctx: &Context, a: &Action, saw_exists: bool) {
        if saw_exists {
            return;
        }
        for f in &a.add {
            let _ = self.st.delete(ctx, &format!("{}{}", self.root, f.path));
        }
    }

    fn marshal_log(&self, e: &LogEntry) -> Result<Vec<u8>> {
        #[cfg(test)]
        if self.hooks.fail_marshal_log.load(Ordering::Relaxed) {
            return Err(Error::new(ErrorKind::Encode, "barn: cannot serialise"));
        }
        Ok(e.to_json())
    }

    fn next_jitter(&self) -> u64 {
        // splitmix64 over an atomic counter: lock-free, one per handle.
        let mut z = self
            .jitter
            .fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed)
            .wrapping_add(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Waits a full-jitter exponential backoff for `attempt`, or until `ctx`
    /// ends, whichever is first.
    pub(crate) fn backoff(&self, ctx: &Context, attempt: u32) -> Result<()> {
        check(ctx)?;
        let base = self.cfg.backoff_base.as_nanos();
        let mut d = base << attempt.min(16);
        let max = self.cfg.backoff_max.as_nanos();
        if d > max || d == 0 {
            d = max;
        }
        let d = u64::try_from(d).unwrap_or(u64::MAX).max(1);
        let wait = Duration::from_nanos(self.next_jitter() % d + 1);
        sleep_ctx(ctx, wait)
    }

    /// The most recent failure to write a checkpoint, or `None`. A checkpoint
    /// failure never fails the commit that triggered it (the commit is already
    /// durable); it only makes later cold reads replay more log.
    pub fn last_checkpoint_error(&self) -> Option<Error> {
        self.cp_err
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    // ── data files ──────────────────────────────────────────────────────────

    /// The name for a new data file:
    /// `data/<16 hex µs creation time><32 hex random>.avro`.
    pub(crate) fn new_data_path(&self) -> Result<String> {
        let ts = micros(self.now()) as u64;
        Ok(format!("data/{ts:016x}{}.avro", self.rand_hex(16)?))
    }

    /// Writes rows (in the given order) as one immutable, sealed OCF and
    /// returns its log entry. Nothing references it until a commit does.
    pub(crate) fn write_data_file(&self, ctx: &Context, rs: &[DataRow]) -> Result<FileEntry> {
        self.write_file_of(ctx, rs, marshal_row, |r| (r.key.as_str(), r.del))
    }

    /// [`Table::write_data_file`] for any row representation: `marshal` must
    /// encode exactly what `marshal_row` would for the equivalent [`DataRow`], and
    /// `meta` names a row's key and whether it is a tombstone.
    fn write_file_of<T>(
        &self,
        ctx: &Context,
        rs: &[T],
        marshal: impl FnMut(&mut runi_avro::Encoder, &T),
        meta: impl Fn(&T) -> (&str, bool),
    ) -> Result<FileEntry> {
        let mut buf = Vec::with_capacity(256 + rs.len() * 48);
        #[cfg(test)]
        if self.hooks.fail_encode_rows.load(Ordering::Relaxed) {
            return Err(Error::new(
                ErrorKind::Encode,
                "barn: encode: no entropy for the sync marker",
            ));
        }
        runi_avro::write_ocf(&mut buf, ROW_SCHEMA, CODEC_DEFLATE, rs, marshal)
            .map_err(|e| Error::new(ErrorKind::Encode, format!("barn: encode: {e}")))?;
        let mut fe = FileEntry {
            path: self.new_data_path()?,
            rows: rs.len() as i64,
            bytes: buf.len() as i64,
            ..FileEntry::default()
        };
        if let Some(first) = rs.first() {
            let (mut lo, mut hi) = (meta(first).0, meta(first).0);
            for r in rs {
                let (k, del) = meta(r);
                lo = lo.min(k);
                hi = hi.max(k);
                fe.dels += i64::from(del);
            }
            fe.min_key = lo.to_owned();
            fe.max_key = hi.to_owned();
        }
        let key = format!("{}{}", self.root, fe.path);
        self.write_new(ctx, &key, &buf)
            .map_err(|e| e.context(format_args!("barn: write {}", fe.path)))?;
        Ok(fe)
    }

    /// Reads one file and resolves ver 0 to the file's add version.
    pub(crate) fn read_data_file(&self, ctx: &Context, fe: &FileEntry) -> Result<Vec<DataRow>> {
        let key = format!("{}{}", self.root, fe.path);
        let body = self
            .read_object(ctx, &key)
            .map_err(|e| e.context(format_args!("barn: read {}", fe.path)))?;
        decode_data_file(fe, &body)
    }

    /// Reads `files` with bounded parallelism, preserving order.
    pub(crate) fn read_files(
        &self,
        ctx: &Context,
        files: &[&FileEntry],
    ) -> Result<Vec<Vec<DataRow>>> {
        self.par_read(files, &|f| self.read_data_file(ctx, f))
    }

    /// Runs `read` on every file with bounded parallelism, preserving order;
    /// the first failure (in file order) is returned and later files may be
    /// skipped.
    fn par_read<T: Send>(
        &self,
        files: &[&FileEntry],
        read: &(dyn Fn(&FileEntry) -> Result<T> + Sync),
    ) -> Result<Vec<T>> {
        let workers = files.len().min(READ_PARALLELISM).min(workers_max());
        if workers <= 1 {
            return files.iter().map(|f| read(f)).collect();
        }
        let next = AtomicUsize::new(0);
        let failed = std::sync::atomic::AtomicBool::new(false);
        let mut slots: Vec<Option<Result<T>>> = Vec::with_capacity(files.len());
        slots.resize_with(files.len(), || None);
        let parts: Vec<Vec<(usize, Result<T>)>> = std::thread::scope(|sc| {
            let handles: Vec<_> = (0..workers)
                .map(|_| {
                    sc.spawn(|| {
                        let mut got = Vec::new();
                        loop {
                            if failed.load(Ordering::Relaxed) {
                                break;
                            }
                            let i = next.fetch_add(1, Ordering::Relaxed);
                            let Some(f) = files.get(i) else { break };
                            let r = read(f);
                            if r.is_err() {
                                failed.store(true, Ordering::Relaxed);
                            }
                            got.push((i, r));
                        }
                        got
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap_or_default())
                .collect()
        });
        for (i, r) in parts.into_iter().flatten() {
            slots[i] = Some(r);
        }
        let mut out = Vec::with_capacity(files.len());
        let mut first_err = None;
        for s in slots {
            match s {
                Some(Ok(rows)) => out.push(rows),
                Some(Err(e)) => {
                    first_err.get_or_insert(e);
                }
                None => {} // skipped after a failure
            }
        }
        match first_err {
            Some(e) => Err(e),
            None if out.len() == files.len() => Ok(out),
            // A worker panicked: its files were never read.
            None => Err(Error::new(
                ErrorKind::Store,
                "barn: a data file reader panicked",
            )),
        }
    }

    /// One data file, decoded: the store is asked for the object every time
    /// (so its failures, and any change to the object, surface exactly as in
    /// [`Table::read_data_file`]); only the open, inflate and decode of an
    /// object whose sealed bytes are identical to the kept copy are skipped,
    /// and identical bytes under the same sealer decode identically.
    fn fetch_data_file(&self, ctx: &Context, fe: &FileEntry) -> Result<Arc<DataFile>> {
        let key = format!("{}{}", self.root, fe.path);
        let sealed = self
            .st
            .get(ctx, &key)
            .map_err(|e| e.context(format_args!("barn: read {}", fe.path)))?;
        if let Some(df) = self.dcache.get(&fe.path, fe.version)
            && df.sealed == sealed
        {
            return Ok(df);
        }
        let body = self
            .open_sealed(&key, &sealed)
            .map_err(|e| e.context(format_args!("barn: read {}", fe.path)))?;
        let rows = decode_data_file(fe, &body)?;
        let df = Arc::new(DataFile::new(rows, fe.version, sealed));
        self.dcache.put(&fe.path, &df);
        Ok(df)
    }

    /// The decoded data files for `files`, in the same order. Reads are
    /// sequential while they are fast (an in-memory store or a warm page
    /// cache) and fan out to the bounded worker pool once they are not.
    pub(crate) fn cached_files(
        &self,
        ctx: &Context,
        files: &[&FileEntry],
    ) -> Result<Vec<Arc<DataFile>>> {
        const SEQUENTIAL_BUDGET: Duration = Duration::from_micros(60);
        let mut out = Vec::with_capacity(files.len());
        let t0 = std::time::Instant::now();
        let mut i = 0;
        while i < files.len() {
            if files.len() - i >= 2 && i > 0 && t0.elapsed() > SEQUENTIAL_BUDGET {
                out.extend(self.par_read(&files[i..], &|f| self.fetch_data_file(ctx, f))?);
                return Ok(out);
            }
            out.push(self.fetch_data_file(ctx, files[i])?);
            i += 1;
        }
        Ok(out)
    }

    /// Reads `files` and returns, per matching key, the row with the greatest
    /// (version, ordinal) — one row per key, tombstones kept so callers can
    /// tell "deleted" from "never written". Winners come back in the order
    /// their keys were first read, so a table written in key order merges back
    /// already sorted.
    pub(crate) fn merge(
        &self,
        ctx: &Context,
        files: &[&FileEntry],
        matches: impl Fn(&str) -> bool,
    ) -> Result<Vec<DataRow>> {
        let mut all = self.read_files(ctx, files)?;
        let n: usize = all.iter().map(Vec::len).sum();
        // Pass one, borrowing: the winning (file, row) slot per key, in first
        // appearance order. No key is copied.
        let mut order: Vec<(usize, usize)> = Vec::with_capacity(n);
        {
            let mut at: HashMap<&str, usize> = HashMap::with_capacity(n);
            for (fi, rows) in all.iter().enumerate() {
                for (ri, r) in rows.iter().enumerate() {
                    if !matches(&r.key) {
                        continue;
                    }
                    match at.get(r.key.as_str()) {
                        Some(&slot) => {
                            let (wf, wr) = order[slot];
                            if r.newer(&all[wf][wr]) {
                                order[slot] = (fi, ri);
                            }
                        }
                        None => {
                            at.insert(r.key.as_str(), order.len());
                            order.push((fi, ri));
                        }
                    }
                }
            }
        }
        // Pass two: move the winners out.
        Ok(order
            .into_iter()
            .map(|(fi, ri)| std::mem::take(&mut all[fi][ri]))
            .collect())
    }

    // ── public surface ──────────────────────────────────────────────────────

    /// Upserts rows in one commit and returns its version. Within one call a
    /// repeated key resolves to its last occurrence.
    ///
    /// An error does not always mean nothing was committed: if the log write
    /// itself fails ambiguously (a network error after the server applied it)
    /// the commit may have landed. Put never retries such an error, so it
    /// never commits twice.
    pub fn put(&self, ctx: &Context, rows: &[Row]) -> Result<i64> {
        if rows.is_empty() {
            return Err(Error::new(ErrorKind::Invalid, "barn: put with no rows"));
        }
        let now = micros(self.now());
        // Borrowed rows: the payloads are encoded straight from the caller's
        // slice, with no per-row copy.
        let mut rs: Vec<PutRow<'_>> = Vec::with_capacity(rows.len());
        for (i, r) in rows.iter().enumerate() {
            if r.key.is_empty() {
                return Err(Error::new(ErrorKind::Invalid, "barn: empty key"));
            }
            rs.push(PutRow {
                key: &r.key,
                payload: &r.payload,
                ts: now,
                ord: i as i64,
            });
        }
        self.append_with(ctx, None, |t| {
            t.write_file_of(ctx, &rs, marshal_put_row, |r| (r.key, false))
        })
    }

    /// Writes tombstones for keys in one commit and returns its version.
    /// Deleting an absent key is not an error.
    pub fn delete<K: AsRef<str>>(&self, ctx: &Context, keys: &[K]) -> Result<i64> {
        if keys.is_empty() {
            return Err(Error::new(ErrorKind::Invalid, "barn: delete with no keys"));
        }
        let now = micros(self.now());
        let rs = keys_to_tombstones(keys, now)?;
        self.append(ctx, &rs, None)
    }

    pub(crate) fn append(&self, ctx: &Context, rs: &[DataRow], ts: Option<i64>) -> Result<i64> {
        self.append_with(ctx, ts, |t| t.write_data_file(ctx, rs))
    }

    /// Writes one data file with `write`, then commits it as an append.
    fn append_with(
        &self,
        ctx: &Context,
        ts: Option<i64>,
        write: impl FnOnce(&Self) -> Result<FileEntry>,
    ) -> Result<i64> {
        self.ensure_ungrouped(ctx)?;
        let fe = write(self)?;
        let a = Action {
            op: OP_APPEND,
            add: vec![fe],
            remove: Vec::new(),
            ts,
        };
        let (r, saw_exists) = self.commit_tracked(ctx, &a);
        if let Err(e) = &r
            && (e.is(ErrorKind::RetriesExhausted)
                || e.is(ErrorKind::StaleCommit)
                || e.is(ErrorKind::Corrupt))
        {
            // Only a commit that never saw Exists is known not to have landed
            // (see delete_unreferenced); anything else leaves an orphan for
            // vacuum.
            self.delete_unreferenced(ctx, &a, saw_exists);
        }
        r
    }

    /// The live value of `key` at the head; `found` is false for a key never
    /// written or deleted.
    pub fn get(&self, ctx: &Context, key: &str) -> Result<(Record, bool)> {
        self.latest(ctx)?.get(ctx, key)
    }

    /// Every live row whose key starts with `prefix`, sorted by key.
    pub fn scan(&self, ctx: &Context, prefix: &str) -> Result<Vec<Record>> {
        self.latest(ctx)?.scan(ctx, prefix)
    }

    /// The head version (0 for an empty table).
    pub fn version(&self, ctx: &Context) -> Result<i64> {
        if let Some(s) = self.group_view(ctx)? {
            return Ok(s.version);
        }
        Ok(self.load_state(ctx, None)?.version)
    }

    /// A snapshot of the head.
    pub fn latest(&self, ctx: &Context) -> Result<Snapshot<'_>> {
        let s = match self.group_view(ctx)? {
            Some(s) => s,
            None => self.load_state(ctx, None)?,
        };
        Ok(Snapshot { t: self, s })
    }

    /// The table as of `version` (time travel). Version 0 is the empty table.
    /// Versions whose files vacuum has deleted fail on read.
    pub fn snapshot(&self, ctx: &Context, version: i64) -> Result<Snapshot<'_>> {
        let gview = self.group_view(ctx)?;
        if version < 0 {
            return Err(Error::new(
                ErrorKind::NoVersion,
                format!("barn: no such version: {version}"),
            ));
        }
        let s = match gview {
            Some(g) if g.version == version => g,
            _ => self.load_state(ctx, Some(version))?,
        };
        Ok(Snapshot { t: self, s })
    }
}

pub(crate) fn rows_to_data(rows: &[Row], ts: i64) -> Result<Vec<DataRow>> {
    rows.iter()
        .enumerate()
        .map(|(i, r)| {
            if r.key.is_empty() {
                return Err(Error::new(ErrorKind::Invalid, "barn: empty key"));
            }
            Ok(DataRow {
                key: r.key.clone(),
                del: false,
                ts,
                payload: r.payload.clone(),
                ver: 0,
                ord: i as i64,
            })
        })
        .collect()
}

pub(crate) fn keys_to_tombstones<K: AsRef<str>>(keys: &[K], ts: i64) -> Result<Vec<DataRow>> {
    keys.iter()
        .enumerate()
        .map(|(i, k)| {
            let k = k.as_ref();
            if k.is_empty() {
                return Err(Error::new(ErrorKind::Invalid, "barn: empty key"));
            }
            Ok(DataRow {
                key: k.to_owned(),
                del: true,
                ts,
                payload: Vec::new(),
                ver: 0,
                ord: i as i64,
            })
        })
        .collect()
}

/// An immutable view of the table at one version. Cheap to hold and `Send +
/// Sync`; it shares the table's cached state.
#[derive(Debug, Clone)]
pub struct Snapshot<'a> {
    pub(crate) t: &'a Table,
    pub(crate) s: Arc<State>,
}

impl Snapshot<'_> {
    /// The commit this snapshot reflects.
    pub fn version(&self) -> i64 {
        self.s.version
    }

    /// `key`'s live value in this snapshot.
    pub fn get(&self, ctx: &Context, key: &str) -> Result<(Record, bool)> {
        let files: Vec<&FileEntry> = self
            .s
            .sorted_files()
            .iter()
            .filter(|f| f.min_key.as_str() <= key && key <= f.max_key.as_str())
            .collect();
        let dfs = self.t.cached_files(ctx, &files)?;
        // The newest row of the key; the first of equals wins, as in `merge`.
        let mut best: Option<&DataRow> = None;
        for df in &dfs {
            for &i in df.eq_range(key) {
                let r = &df.rows[i as usize];
                if best.is_none_or(|b| r.newer(b)) {
                    best = Some(r);
                }
            }
        }
        match best {
            Some(r) if !r.del => Ok((r.to_record(), true)),
            _ => Ok((
                Record {
                    key: String::new(),
                    payload: Vec::new(),
                    version: 0,
                    ts: SystemTime::UNIX_EPOCH,
                },
                false,
            )),
        }
    }

    /// Live rows with the prefix, sorted by key.
    pub fn scan(&self, ctx: &Context, prefix: &str) -> Result<Vec<Record>> {
        let end = prefix_end(prefix);
        let files: Vec<&FileEntry> = self
            .s
            .sorted_files()
            .iter()
            .filter(|f| may_hold(f, prefix, end.as_deref()))
            .collect();
        let dfs = self.t.cached_files(ctx, &files)?;
        let runs: Vec<Run<'_>> = dfs
            .iter()
            .map(|d| Run {
                file: d,
                idx: d.prefix_range(prefix),
            })
            .collect();
        let winners = merge_runs(&runs);
        // Sized up front: a filtered iterator would grow the vector by doubling.
        let mut out = Vec::with_capacity(winners.len());
        out.extend(
            winners
                .into_iter()
                .filter(|r| !r.del)
                .map(DataRow::to_record),
        );
        Ok(out)
    }

    /// The rows with the prefix committed after version `after` that this
    /// snapshot can still see, in commit order: by version, then ord. The
    /// incremental read for a consumer that keeps derived state and has
    /// applied everything up to `after`.
    ///
    /// It reads only live files that a commit after `after` added. Rows are
    /// NOT merged by key: in a table whose keys are each written once that is
    /// exactly every row committed in (after, version]. When a key is written
    /// more than once, a compaction that merged its rows keeps only the
    /// winner, so an overwritten intermediate row can be missing; the newest
    /// row of every key is always present. A whole-table compaction drops
    /// tombstones, so a delete can be missing too.
    pub fn changes_since(&self, ctx: &Context, prefix: &str, after: i64) -> Result<Vec<Change>> {
        if after >= self.s.version {
            return Ok(Vec::new());
        }
        let end = prefix_end(prefix);
        let files: Vec<&FileEntry> = self
            .s
            .sorted_files()
            .iter()
            .filter(|f| f.version > after && may_hold(f, prefix, end.as_deref()))
            .collect();
        let all = self.t.read_files(ctx, &files)?;
        let mut out: Vec<Change> = all
            .into_iter()
            .flatten()
            .filter(|r| r.ver > after && r.key.starts_with(prefix))
            .map(|r| {
                let (ord, deleted) = (r.ord, r.del);
                Change {
                    record: r.into_record(),
                    ord,
                    deleted,
                }
            })
            .collect();
        out.sort_by(change_cmp);
        Ok(out)
    }
}

/// Orders a feed: by the commit that wrote the change, then by the row's
/// position within that commit, then by key — a TOTAL order, so a consumer
/// replaying one version twice applies it the same way both times.
pub(crate) fn change_cmp(a: &Change, b: &Change) -> std::cmp::Ordering {
    a.version
        .cmp(&b.version)
        .then(a.ord.cmp(&b.ord))
        .then_with(|| a.key.cmp(&b.key))
}

#[cfg(test)]
pub(crate) fn change_less(a: &Change, b: &Change) -> bool {
    change_cmp(a, b).is_lt()
}

/// Whether two log entries at one version are the same commit: same writer,
/// op, parent, removals and added files (the timestamp is not compared).
pub(crate) fn same_commit(got: &LogEntry, want: &LogEntry) -> bool {
    got.version == want.version
        && got.parent == want.parent
        && got.writer == want.writer
        && got.op == want.op
        && got.remove == want.remove
        && got.add.len() == want.add.len()
        && got.add.iter().zip(&want.add).all(|(g, w)| {
            g.path == w.path && g.rows == w.rows && g.bytes == w.bytes && g.dels == w.dels
        })
}

/// Decodes an opened data file and resolves ver 0 to the file's add version.
fn decode_data_file(fe: &FileEntry, body: &[u8]) -> Result<Vec<DataRow>> {
    let (_, mut rows) = runi_avro::read_ocf_bytes(body, unmarshal_row)
        .map_err(|e| corrupt(format!("decode {}: {e}", fe.path)))?;
    for r in &mut rows {
        if r.ver == 0 {
            r.ver = fe.version;
        }
    }
    Ok(rows)
}
