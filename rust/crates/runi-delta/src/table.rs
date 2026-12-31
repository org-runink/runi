// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Tables: sealed storage, optimistic commits, log replay, time travel,
//! scans and the janitor operations (compaction, vacuum, log expiry).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, UNIX_EPOCH};

use runi_seal::Sealer;
use serde_json::{Value as Json, json};

use crate::log::{self, Action, AddFile, Metadata, Protocol, RemoveFile};
use crate::schema::{Batch, Column, DataType, Field, Schema, Value};
use crate::{Error, checkpoint, datafile, time};

/// How many times a commit retries after losing a version race.
const MAX_COMMIT_ATTEMPTS: usize = 64;
const TMP_PREFIX: &str = ".tmp-";
const ENGINE: &str = "runi-delta";

/// The table state at one version.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub(crate) version: u64,
    pub(crate) protocol: Protocol,
    pub(crate) metadata: Metadata,
    pub(crate) files: Vec<AddFile>,
    pub(crate) index: HashMap<String, usize>,
    pub(crate) tombstones: HashMap<String, RemoveFile>,
}

impl Snapshot {
    /// The version this snapshot reflects.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// The table schema.
    pub fn schema(&self) -> &Schema {
        &self.metadata.schema
    }

    /// The table metadata.
    pub fn metadata(&self) -> &Metadata {
        &self.metadata
    }

    /// The protocol.
    pub fn protocol(&self) -> Protocol {
        self.protocol
    }

    /// The live data files, in commit order.
    pub fn files(&self) -> &[AddFile] {
        &self.files
    }

    /// Remove tombstones known to this snapshot.
    pub fn tombstones(&self) -> impl Iterator<Item = &RemoveFile> {
        self.tombstones.values()
    }

    /// Total rows according to the file stats (files without stats count 0).
    pub fn num_records(&self) -> u64 {
        self.files.iter().filter_map(AddFile::num_records).sum()
    }

    pub(crate) fn from_actions(version: u64, actions: Vec<Action>) -> Result<Self, Error> {
        let mut s = Snapshot {
            version,
            protocol: Protocol {
                min_reader_version: 0,
                min_writer_version: 0,
            },
            metadata: Metadata {
                id: String::new(),
                name: None,
                schema: Schema::new(vec![Field::new("_", DataType::Long, true)])?,
                partition_columns: Vec::new(),
                configuration: BTreeMap::new(),
                created_time: None,
            },
            files: Vec::new(),
            index: HashMap::new(),
            tombstones: HashMap::new(),
        };
        let mut saw = (false, false);
        s.apply(actions, &mut saw)?;
        if !saw.0 || !saw.1 {
            return Err(Error::Format("log start lacks protocol or metaData".into()));
        }
        s.version = version;
        Ok(s)
    }

    /// Applies one commit's actions. `saw` tracks (protocol, metaData) seen.
    pub(crate) fn apply(
        &mut self,
        actions: Vec<Action>,
        saw: &mut (bool, bool),
    ) -> Result<(), Error> {
        let mut removed: HashSet<String> = HashSet::new();
        let mut adds = Vec::new();
        for a in actions {
            match a {
                Action::Protocol(p) => {
                    if p.min_reader_version > log::MIN_READER_VERSION {
                        return Err(Error::Unsupported(format!(
                            "reader version {}",
                            p.min_reader_version
                        )));
                    }
                    self.protocol = p;
                    saw.0 = true;
                }
                Action::Metadata(m) => {
                    for c in &m.partition_columns {
                        if m.schema.index_of(c).is_none() {
                            return Err(Error::Format(format!(
                                "partition column {c:?} not in schema"
                            )));
                        }
                    }
                    self.metadata = m;
                    saw.1 = true;
                }
                Action::Add(a) => adds.push(a),
                Action::Remove(r) => {
                    removed.insert(r.path.clone());
                    self.tombstones.insert(r.path.clone(), r);
                }
                Action::CommitInfo(_) => {}
            }
        }
        if !removed.is_empty() {
            self.files.retain(|f| !removed.contains(&f.path));
            self.reindex();
        }
        for a in adds {
            self.tombstones.remove(&a.path);
            match self.index.get(&a.path) {
                Some(&i) => self.files[i] = a,
                None => {
                    self.index.insert(a.path.clone(), self.files.len());
                    self.files.push(a);
                }
            }
        }
        Ok(())
    }

    fn reindex(&mut self) {
        self.index.clear();
        for (i, f) in self.files.iter().enumerate() {
            self.index.insert(f.path.clone(), i);
        }
    }
}

/// Options for [`Table::compact`].
#[derive(Debug, Clone, Copy)]
pub struct CompactOptions {
    /// Files smaller than this (decrypted bytes) are candidates.
    pub small_file_bytes: i64,
    /// A partition is compacted only when it has at least this many
    /// candidates.
    pub min_files: usize,
}

impl Default for CompactOptions {
    fn default() -> Self {
        CompactOptions {
            small_file_bytes: 8 << 20,
            min_files: 2,
        }
    }
}

/// What [`Table::compact`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactReport {
    /// The committed version.
    pub version: u64,
    /// Files removed (logically; vacuum deletes them later).
    pub removed: usize,
    /// Files added.
    pub added: usize,
    /// Rows rewritten.
    pub rows: usize,
}

/// Options for [`Table::vacuum`].
#[derive(Debug, Clone, Copy)]
pub struct VacuumOptions {
    /// Unreferenced files younger than this are kept (default 7 days, as
    /// in Delta).
    pub retention: Duration,
    /// Files referenced by any of the newest `keep_versions` versions are
    /// kept, so time travel over those versions keeps working (minimum 1).
    pub keep_versions: u64,
}

impl Default for VacuumOptions {
    fn default() -> Self {
        VacuumOptions {
            retention: Duration::from_secs(7 * 24 * 3600),
            keep_versions: 1,
        }
    }
}

/// What [`Table::vacuum`] did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VacuumReport {
    /// Table-relative paths deleted.
    pub deleted: Vec<String>,
    /// Unreferenced files kept because they are inside the retention.
    pub retained: usize,
}

/// What [`Table::expire_log`] did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExpireReport {
    /// The checkpoint the log now starts from, if any expiry happened.
    pub checkpoint: Option<u64>,
    /// Log files deleted (commits and older checkpoints).
    pub deleted: Vec<String>,
}

/// What [`Table::export_decrypted`] wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportReport {
    /// The exported version.
    pub version: u64,
    /// Table-relative paths written, decrypted.
    pub files: Vec<String>,
}

/// A Delta table whose every file is sealed at rest.
///
/// `Table` is `Send + Sync`; share it with `Arc` across threads. Several
/// `Table` values (or processes) may write the same directory: commits are
/// serialised by the atomic creation of each version file.
pub struct Table<S: Sealer> {
    root: PathBuf,
    sealer: S,
    cache: Mutex<Option<Arc<Snapshot>>>,
    retries: AtomicU64,
}

impl<S: Sealer> std::fmt::Debug for Table<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Table").field("root", &self.root).finish()
    }
}

fn uuid4() -> Result<String, Error> {
    let mut b = [0u8; 16];
    runi_seal::random(&mut b)?;
    b[6] = (b[6] & 0x0F) | 0x40;
    b[8] = (b[8] & 0x3F) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    ))
}

fn not_found(e: &Error) -> bool {
    matches!(e, Error::Io(io) if io.kind() == ErrorKind::NotFound)
}

fn render_partition(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::Long(x) => Some(x.to_string()),
        Value::Double(x) => Some(x.to_string()),
        Value::Boolean(x) => Some(x.to_string()),
        Value::String(s) if s.is_empty() => None,
        Value::String(s) => Some(s.clone()),
        Value::Timestamp(us) => Some(time::partition_timestamp(*us)),
    }
}

fn parse_partition(ty: DataType, s: Option<&str>) -> Result<Value, Error> {
    let Some(s) = s.filter(|s| !s.is_empty()) else {
        return Ok(Value::Null);
    };
    let bad = || {
        Error::Format(format!(
            "partition value {s:?} is not a {}",
            ty.delta_name()
        ))
    };
    Ok(match ty {
        DataType::Long => Value::Long(s.parse().map_err(|_| bad())?),
        DataType::Double => Value::Double(s.parse().map_err(|_| bad())?),
        DataType::Boolean => Value::Boolean(s.parse().map_err(|_| bad())?),
        DataType::String => Value::String(s.to_owned()),
        DataType::Timestamp => {
            Value::Timestamp(time::parse_partition_timestamp(s).ok_or_else(bad)?)
        }
    })
}

impl<S: Sealer> Table<S> {
    /// Creates a new table at `root` (which must not already hold a table)
    /// and commits version 0.
    pub fn create(
        root: impl AsRef<Path>,
        sealer: S,
        schema: Schema,
        partition_columns: Vec<String>,
        name: Option<&str>,
    ) -> Result<Self, Error> {
        for c in &partition_columns {
            if schema.index_of(c).is_none() {
                return Err(Error::Schema(format!(
                    "partition column {c:?} not in schema"
                )));
            }
        }
        if partition_columns.len() >= schema.fields().len() {
            return Err(Error::Schema(
                "a table needs at least one data column".into(),
            ));
        }
        let root = root.as_ref().to_path_buf();
        fs::create_dir_all(root.join("_delta_log"))?;
        let t = Table {
            root,
            sealer,
            cache: Mutex::new(None),
            retries: AtomicU64::new(0),
        };
        let now = time::now_millis();
        let actions = vec![
            Action::CommitInfo(json!({
                "timestamp": now,
                "operation": "CREATE TABLE",
                "operationParameters": {
                    "partitionBy": Json::from(partition_columns.clone()).to_string()
                },
                "isBlindAppend": true,
                "engineInfo": ENGINE
            })),
            Action::Protocol(Protocol {
                min_reader_version: log::MIN_READER_VERSION,
                min_writer_version: log::MIN_WRITER_VERSION,
            }),
            Action::Metadata(Metadata {
                id: uuid4()?,
                name: name.map(str::to_owned),
                schema,
                partition_columns,
                configuration: BTreeMap::new(),
                created_time: Some(now),
            }),
        ];
        match t.write_new(&log::commit_name(0), &log::encode_commit(&actions)) {
            Ok(()) => {}
            Err(Error::Conflict(_)) => return Err(Error::AlreadyExists),
            Err(e) => return Err(e),
        }
        let snap = Snapshot::from_actions(0, actions)?;
        *t.lock() = Some(Arc::new(snap));
        Ok(t)
    }

    /// Opens an existing table.
    pub fn open(root: impl AsRef<Path>, sealer: S) -> Result<Self, Error> {
        let root = root.as_ref().to_path_buf();
        if !root.join("_delta_log").is_dir() {
            return Err(Error::NotATable);
        }
        let t = Table {
            root,
            sealer,
            cache: Mutex::new(None),
            retries: AtomicU64::new(0),
        };
        t.snapshot()?;
        Ok(t)
    }

    /// The table directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Arc<Snapshot>>> {
        self.cache.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // ---- sealed storage ----

    /// Reads and opens a sealed file; `rel` is its table-relative path and
    /// the AAD.
    pub(crate) fn read_sealed(&self, rel: &str) -> Result<Vec<u8>, Error> {
        let bytes = fs::read(self.root.join(rel))?;
        Ok(self.sealer.open(rel.as_bytes(), &bytes)?)
    }

    /// Seals `plain` and creates `rel` atomically; an existing file is a
    /// [`Error::Conflict`].
    pub(crate) fn write_new(&self, rel: &str, plain: &[u8]) -> Result<(), Error> {
        let sealed = self.sealer.seal(rel.as_bytes(), plain)?;
        let target = self.root.join(rel);
        let dir = target
            .parent()
            .ok_or_else(|| Error::Format("path without a directory".into()))?;
        fs::create_dir_all(dir)?;
        let mut r = [0u8; 8];
        runi_seal::random(&mut r)?;
        let tmp = dir.join(format!(
            "{TMP_PREFIX}{}",
            r.iter().map(|b| format!("{b:02x}")).collect::<String>()
        ));
        let res = (|| {
            let mut f = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp)?;
            f.write_all(&sealed)?;
            f.sync_all()?;
            drop(f);
            match fs::hard_link(&tmp, &target) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                    Err(Error::Conflict(format!("{rel} already exists")))
                }
                Err(e) => Err(Error::Io(e)),
            }
        })();
        let _ = fs::remove_file(&tmp);
        res?;
        if let Ok(d) = fs::File::open(dir) {
            let _ = d.sync_all();
        }
        Ok(())
    }

    /// Seals and replaces `rel` (used only for `_last_checkpoint`, a hint).
    fn write_replace(&self, rel: &str, plain: &[u8]) -> Result<(), Error> {
        let sealed = self.sealer.seal(rel.as_bytes(), plain)?;
        let target = self.root.join(rel);
        let mut r = [0u8; 8];
        runi_seal::random(&mut r)?;
        let tmp = self.root.join(format!(
            "_delta_log/{TMP_PREFIX}{}",
            r.iter().map(|b| format!("{b:02x}")).collect::<String>()
        ));
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(&sealed)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, &target).inspect_err(|_| {
            let _ = fs::remove_file(&tmp);
        })?;
        Ok(())
    }

    fn read_commit(&self, version: u64) -> Result<Vec<Action>, Error> {
        log::decode_commit(&self.read_sealed(&log::commit_name(version))?)
    }

    /// (commit versions, checkpoint versions) present in the log, sorted.
    fn list_log(&self) -> Result<(Vec<u64>, Vec<u64>), Error> {
        let mut commits = Vec::new();
        let mut cps = Vec::new();
        for e in fs::read_dir(self.root.join("_delta_log"))? {
            let e = e?;
            if let Some((v, cp)) = e.file_name().to_str().and_then(log::parse_log_name) {
                if cp { cps.push(v) } else { commits.push(v) }
            }
        }
        commits.sort_unstable();
        cps.sort_unstable();
        Ok((commits, cps))
    }

    // ---- snapshots ----

    /// Replays forward from `base` (or from the newest checkpoint / version
    /// 0) to the newest version.
    fn catch_up(&self, base: Option<Arc<Snapshot>>) -> Result<Arc<Snapshot>, Error> {
        let mut snap = match base {
            Some(s) => s,
            None => Arc::new(self.load_start(None)?),
        };
        let mut saw = (true, true);
        loop {
            let next = snap.version + 1;
            match self.read_commit(next) {
                Ok(actions) => {
                    let s = Arc::make_mut(&mut snap);
                    s.apply(actions, &mut saw)?;
                    s.version = next;
                }
                Err(e) if not_found(&e) => break,
                Err(e) => return Err(e),
            }
        }
        Ok(snap)
    }

    /// The starting snapshot for a replay up to `upto` (None = newest): the
    /// newest checkpoint at or below it, else version 0.
    fn load_start(&self, upto: Option<u64>) -> Result<Snapshot, Error> {
        let hinted = if upto.is_none() {
            self.read_sealed(log::LAST_CHECKPOINT)
                .ok()
                .and_then(|b| serde_json::from_slice::<Json>(&b).ok())
                .and_then(|j| j.get("version").and_then(Json::as_u64))
        } else {
            None
        };
        let cp = match hinted {
            Some(v) => Some(v),
            None => {
                let (_, cps) = self.list_log()?;
                cps.into_iter().rev().find(|&c| upto.is_none_or(|u| c <= u))
            }
        };
        if let Some(c) = cp {
            match self.read_sealed(&log::checkpoint_name(c)) {
                Ok(bytes) => return checkpoint::read(&bytes, c),
                Err(e) if not_found(&e) && upto.is_none() => {}
                Err(e) => return Err(e),
            }
        }
        match self.read_commit(0) {
            Ok(a) => Snapshot::from_actions(0, a),
            Err(e) if not_found(&e) => {
                if self.root.join("_delta_log").is_dir() {
                    Err(Error::VersionNotFound(0))
                } else {
                    Err(Error::NotATable)
                }
            }
            Err(e) => Err(e),
        }
    }

    /// The cached snapshot, loading the newest one if there is none yet.
    /// It may be behind commits made by other writers.
    fn cached(&self) -> Result<Arc<Snapshot>, Error> {
        if let Some(s) = self.lock().clone() {
            return Ok(s);
        }
        self.snapshot()
    }

    /// How many commit attempts were retried after losing a version race
    /// (since this `Table` was opened).
    pub fn commit_retries(&self) -> u64 {
        self.retries.load(Ordering::Relaxed)
    }

    /// The newest snapshot (reads only the commits since the last call).
    pub fn snapshot(&self) -> Result<Arc<Snapshot>, Error> {
        let base = self.lock().clone();
        let snap = self.catch_up(base)?;
        let mut g = self.lock();
        if g.as_ref().is_none_or(|c| c.version < snap.version) {
            *g = Some(snap.clone());
        }
        Ok(snap)
    }

    /// Time travel: the snapshot at exactly `version`.
    pub fn snapshot_at(&self, version: u64) -> Result<Snapshot, Error> {
        let mut snap = self.load_start(Some(version))?;
        if snap.version > version {
            return Err(Error::VersionNotFound(version));
        }
        let mut saw = (true, true);
        for v in snap.version + 1..=version {
            let actions = self.read_commit(v).map_err(|e| {
                if not_found(&e) {
                    Error::VersionNotFound(v)
                } else {
                    e
                }
            })?;
            snap.apply(actions, &mut saw)?;
            snap.version = v;
        }
        Ok(snap)
    }

    // ---- commits ----

    /// Commits `actions` at the next free version. `validate` is called
    /// with the snapshot each attempt builds on; it rejects attempts whose
    /// preconditions a concurrent commit broke.
    fn commit(
        &self,
        actions: Vec<Action>,
        validate: impl Fn(&Snapshot) -> Result<(), Error>,
    ) -> Result<u64, Error> {
        let bytes = log::encode_commit(&actions);
        // The first attempt builds on the cached snapshot (no log probe);
        // after a lost race it catches up with the commits that won.
        let mut snap = self.cached()?;
        for attempt in 0..MAX_COMMIT_ATTEMPTS {
            if attempt > 0 {
                self.retries.fetch_add(1, Ordering::Relaxed);
                snap = self.snapshot()?;
            }
            validate(&snap)?;
            let version = snap.version + 1;
            match self.write_new(&log::commit_name(version), &bytes) {
                Ok(()) => {
                    let mut next = (*snap).clone();
                    next.apply(actions, &mut (true, true))?;
                    next.version = version;
                    let mut g = self.lock();
                    if g.as_ref().is_none_or(|c| c.version < version) {
                        *g = Some(Arc::new(next));
                    }
                    return Ok(version);
                }
                Err(Error::Conflict(_)) => continue,
                Err(e) => return Err(e),
            }
        }
        Err(Error::Conflict("too many concurrent commits".into()))
    }

    fn same_table(expect: &Metadata) -> impl Fn(&Snapshot) -> Result<(), Error> + '_ {
        move |s: &Snapshot| {
            if s.metadata.id != expect.id
                || s.metadata.schema != expect.schema
                || s.metadata.partition_columns != expect.partition_columns
            {
                return Err(Error::Conflict("table metadata changed".into()));
            }
            Ok(())
        }
    }

    /// Writes `batch` as new data files and commits them in one version
    /// (a blind append). Returns the committed version.
    pub fn append(&self, batch: &Batch) -> Result<u64, Error> {
        let snap = self.cached()?;
        let meta = snap.metadata.clone();
        batch.check(&meta.schema)?;
        if batch.num_rows() == 0 {
            return Err(Error::Schema("empty batch".into()));
        }
        let adds = self.write_data(&meta, batch, true)?;
        let mut actions = Vec::with_capacity(adds.len() + 1);
        actions.push(Action::CommitInfo(json!({
            "timestamp": time::now_millis(),
            "operation": "WRITE",
            "operationParameters": {
                "mode": "Append",
                "partitionBy": Json::from(meta.partition_columns.clone()).to_string()
            },
            "readVersion": snap.version,
            "isBlindAppend": true,
            "engineInfo": ENGINE
        })));
        let paths: Vec<String> = adds.iter().map(|a| a.path.clone()).collect();
        actions.extend(adds.into_iter().map(Action::Add));
        self.commit(actions, Self::same_table(&meta))
            .inspect_err(|_| self.discard(&paths))
    }

    fn discard(&self, encoded_paths: &[String]) {
        for p in encoded_paths {
            if let Ok(rel) = log::uri_decode(p) {
                let _ = fs::remove_file(self.root.join(rel));
            }
        }
    }

    /// Splits `batch` by partition, writes one sealed Parquet file per
    /// partition and returns the `add` actions.
    fn write_data(
        &self,
        meta: &Metadata,
        batch: &Batch,
        data_change: bool,
    ) -> Result<Vec<AddFile>, Error> {
        let fields = meta.schema.fields();
        let pidx: Vec<usize> = meta
            .partition_columns
            .iter()
            .filter_map(|c| meta.schema.index_of(c))
            .collect();
        let didx: Vec<usize> = (0..fields.len()).filter(|i| !pidx.contains(i)).collect();
        let dfields: Vec<&Field> = didx.iter().map(|&i| &fields[i]).collect();
        let cols = batch.columns();
        let mut groups: Vec<(Vec<Option<String>>, Vec<usize>)> = Vec::new();
        if pidx.is_empty() {
            groups.push((Vec::new(), Vec::new()));
        } else {
            let mut at: HashMap<Vec<Option<String>>, usize> = HashMap::new();
            for row in 0..batch.num_rows() {
                let key: Vec<Option<String>> = pidx
                    .iter()
                    .map(|&i| cols[i].get(row).as_ref().and_then(render_partition))
                    .collect();
                let g = *at.entry(key.clone()).or_insert_with(|| {
                    groups.push((key, Vec::new()));
                    groups.len() - 1
                });
                groups[g].1.push(row);
            }
        }
        let mut adds = Vec::with_capacity(groups.len());
        let mut written = Vec::new();
        let res = (|| {
            for (key, rows) in &groups {
                let taken: Vec<Column>;
                let dcols: Vec<&Column> = if pidx.is_empty() {
                    didx.iter().map(|&i| &cols[i]).collect()
                } else {
                    taken = didx.iter().map(|&i| cols[i].take(rows)).collect();
                    taken.iter().collect()
                };
                let (bytes, stats) = datafile::encode(&dfields, &dcols)?;
                let mut dir = String::new();
                let mut pv = BTreeMap::new();
                for (k, &i) in key.iter().zip(&pidx) {
                    let name = &fields[i].name;
                    dir.push_str(&log::hive_escape(name));
                    dir.push('=');
                    dir.push_str(
                        &k.as_deref()
                            .map_or_else(|| log::HIVE_NULL.to_owned(), log::hive_escape),
                    );
                    dir.push('/');
                    pv.insert(name.clone(), k.clone());
                }
                let rel = format!("{dir}part-00000-{}-c000.parquet", uuid4()?);
                self.write_new(&rel, &bytes)?;
                let path = log::uri_encode(&rel);
                written.push(path.clone());
                adds.push(AddFile {
                    path,
                    partition_values: pv,
                    size: bytes.len() as i64,
                    modification_time: time::now_millis(),
                    data_change,
                    stats: Some(stats),
                });
            }
            Ok(())
        })();
        if let Err(e) = res {
            self.discard(&written);
            return Err(e);
        }
        Ok(adds)
    }

    // ---- scans ----

    /// Reads one data file of `snap` into a batch in schema order
    /// (partition columns restored from the partition values).
    pub fn read_file(&self, snap: &Snapshot, add: &AddFile) -> Result<Batch, Error> {
        let rel = log::uri_decode(&add.path)?;
        let bytes = self.read_sealed(&rel)?;
        let fields = snap.metadata.schema.fields();
        let parts = &snap.metadata.partition_columns;
        let dfields: Vec<&Field> = fields.iter().filter(|f| !parts.contains(&f.name)).collect();
        let (rows, mut dcols) = datafile::decode(&bytes, &dfields)?;
        let mut cols = Vec::with_capacity(fields.len());
        let mut d = dcols.drain(..);
        for f in fields {
            if parts.contains(&f.name) {
                let raw = add.partition_values.get(&f.name).and_then(Option::as_deref);
                let v = parse_partition(f.data_type, raw)?;
                if v == Value::Null && !f.nullable {
                    return Err(Error::Format(format!(
                        "null partition value for {:?}",
                        f.name
                    )));
                }
                cols.push(Column::repeat(f.data_type, &v, rows)?);
            } else {
                cols.push(
                    d.next()
                        .ok_or_else(|| Error::Format("column count".into()))?,
                );
            }
        }
        Batch::new(cols)
    }

    /// Reads every live file of `snap`, on one thread.
    pub fn scan(&self, snap: &Snapshot) -> Result<Batch, Error> {
        self.scan_files(snap, &snap.files, 1)
    }

    /// Reads every live file of `snap`, decoding files on up to `threads`
    /// threads (0 = the CPU count). Row order is file order either way.
    pub fn scan_parallel(&self, snap: &Snapshot, threads: usize) -> Result<Batch, Error> {
        self.scan_files(snap, &snap.files, threads)
    }

    /// Reads the given files (e.g. chosen by their stats or partition
    /// values), decoding on up to `threads` threads (0 = the CPU count).
    pub fn scan_files(
        &self,
        snap: &Snapshot,
        files: &[AddFile],
        threads: usize,
    ) -> Result<Batch, Error> {
        let threads = if threads == 0 {
            std::thread::available_parallelism().map_or(1, usize::from)
        } else {
            threads
        }
        .min(files.len())
        .max(1);
        let parts: Vec<Result<Batch, Error>> = if threads == 1 {
            files.iter().map(|f| self.read_file(snap, f)).collect()
        } else {
            let chunk = files.len().div_ceil(threads);
            std::thread::scope(|s| {
                let handles: Vec<_> = files
                    .chunks(chunk)
                    .map(|c| {
                        s.spawn(move || {
                            c.iter()
                                .map(|f| self.read_file(snap, f))
                                .collect::<Vec<_>>()
                        })
                    })
                    .collect();
                handles
                    .into_iter()
                    .flat_map(|h| {
                        h.join().unwrap_or_else(|_| {
                            vec![Err(Error::Format("scan thread panicked".into()))]
                        })
                    })
                    .collect()
            })
        };
        let mut out = Batch::empty(&snap.metadata.schema);
        for p in parts {
            out.append(p?)?;
        }
        Ok(out)
    }

    // ---- janitor ----

    /// Rewrites small files into one file per partition, in one commit of
    /// `remove` + `add` actions with `dataChange: false`. `None` when no
    /// partition has enough small files.
    pub fn compact(&self, opts: CompactOptions) -> Result<Option<CompactReport>, Error> {
        let snap = self.cached()?;
        let meta = snap.metadata.clone();
        let mut groups: BTreeMap<Vec<(String, Option<String>)>, Vec<&AddFile>> = BTreeMap::new();
        for f in &snap.files {
            if f.size < opts.small_file_bytes {
                let key = f
                    .partition_values
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                groups.entry(key).or_default().push(f);
            }
        }
        groups.retain(|_, v| v.len() >= opts.min_files.max(2));
        if groups.is_empty() {
            return Ok(None);
        }
        let now = time::now_millis();
        let mut actions = vec![Action::CommitInfo(json!({
            "timestamp": now,
            "operation": "OPTIMIZE",
            "operationParameters": {"predicate": "[]", "targetSize": opts.small_file_bytes.to_string()},
            "readVersion": snap.version,
            "isBlindAppend": false,
            "engineInfo": ENGINE
        }))];
        let mut removed = Vec::new();
        let mut added = Vec::new();
        let mut rows = 0usize;
        for files in groups.values() {
            let owned: Vec<AddFile> = files.iter().map(|f| (*f).clone()).collect();
            let batch = self.scan_files(&snap, &owned, 0)?;
            rows += batch.num_rows();
            let adds = match self.write_data(&meta, &batch, false) {
                Ok(a) => a,
                Err(e) => {
                    self.discard(&added);
                    return Err(e);
                }
            };
            for f in files {
                removed.push(f.path.clone());
                actions.push(Action::Remove(RemoveFile {
                    path: f.path.clone(),
                    deletion_timestamp: Some(now),
                    data_change: false,
                    partition_values: f.partition_values.clone(),
                    size: Some(f.size),
                }));
            }
            for a in adds {
                added.push(a.path.clone());
                actions.push(Action::Add(a));
            }
        }
        let same = Self::same_table(&meta);
        let version = self
            .commit(actions, |s| {
                same(s)?;
                for p in &removed {
                    if !s.index.contains_key(p) {
                        return Err(Error::Conflict(format!("{p} was removed concurrently")));
                    }
                }
                Ok(())
            })
            .inspect_err(|_| self.discard(&added))?;
        Ok(Some(CompactReport {
            version,
            removed: removed.len(),
            added: added.len(),
            rows,
        }))
    }

    /// Deletes data files no retained version references, once they are
    /// older than the retention (tombstones by their deletion time, orphans
    /// and stale temporaries by their modification time).
    pub fn vacuum(&self, opts: VacuumOptions) -> Result<VacuumReport, Error> {
        self.vacuum_at(opts, time::now_millis())
    }

    /// [`Table::vacuum`] with an explicit "now" (ms since the epoch).
    pub fn vacuum_at(&self, opts: VacuumOptions, now_ms: i64) -> Result<VacuumReport, Error> {
        let snap = self.snapshot()?;
        let mut keep: HashSet<String> = snap
            .files
            .iter()
            .filter_map(|f| log::uri_decode(&f.path).ok())
            .collect();
        let keep_versions = opts.keep_versions.max(1);
        // Files of versions latest-keep+1 .. latest-1 = files removed by
        // commits latest-keep+2 ..= latest.
        let first = (snap.version + 2).saturating_sub(keep_versions).max(1);
        if keep_versions > 1 {
            for v in first..=snap.version {
                match self.read_commit(v) {
                    Ok(actions) => {
                        for a in actions {
                            if let Action::Remove(r) = a
                                && let Ok(p) = log::uri_decode(&r.path)
                            {
                                keep.insert(p);
                            }
                        }
                    }
                    Err(e) if not_found(&e) => {
                        // History before a checkpoint is gone: keep every
                        // tombstoned file rather than guess.
                        keep.extend(
                            snap.tombstones
                                .keys()
                                .filter_map(|p| log::uri_decode(p).ok()),
                        );
                    }
                    Err(e) => return Err(e),
                }
            }
        }
        let tomb: HashMap<String, i64> = snap
            .tombstones
            .values()
            .filter_map(|r| Some((log::uri_decode(&r.path).ok()?, r.deletion_timestamp?)))
            .collect();
        let cutoff =
            now_ms.saturating_sub(i64::try_from(opts.retention.as_millis()).unwrap_or(i64::MAX));
        let mut report = VacuumReport::default();
        let mut stack = vec![(self.root.clone(), String::new())];
        while let Some((dir, prefix)) = stack.pop() {
            for e in fs::read_dir(&dir)? {
                let e = e?;
                let Some(name) = e.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                let rel = format!("{prefix}{name}");
                let ft = e.file_type()?;
                if ft.is_dir() {
                    if rel != "_delta_log" && !name.starts_with('.') {
                        stack.push((e.path(), format!("{rel}/")));
                    }
                    continue;
                }
                let is_tmp = name.starts_with(TMP_PREFIX);
                if !is_tmp && (name.starts_with('.') || name.starts_with('_')) {
                    continue;
                }
                if !is_tmp && (keep.contains(&rel) || !name.ends_with(".parquet")) {
                    continue;
                }
                let age_ref = match tomb.get(&rel) {
                    Some(&t) if !is_tmp => t,
                    _ => e
                        .metadata()?
                        .modified()
                        .ok()
                        .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
                        .and_then(|d| i64::try_from(d.as_millis()).ok())
                        .unwrap_or(now_ms),
                };
                if age_ref < cutoff {
                    fs::remove_file(e.path())?;
                    report.deleted.push(rel);
                } else {
                    report.retained += 1;
                }
            }
        }
        report.deleted.sort();
        Ok(report)
    }

    /// Writes a classic single-file Parquet checkpoint of the newest version
    /// and points `_last_checkpoint` at it. Returns the version.
    pub fn checkpoint(&self) -> Result<u64, Error> {
        let snap = self.snapshot()?;
        let (bytes, size) = checkpoint::write(&snap)?;
        match self.write_new(&log::checkpoint_name(snap.version), &bytes) {
            Ok(()) | Err(Error::Conflict(_)) => {}
            Err(e) => return Err(e),
        }
        let hint = json!({"version": snap.version, "size": size}).to_string();
        self.write_replace(log::LAST_CHECKPOINT, hint.as_bytes())?;
        Ok(snap.version)
    }

    /// Log retention by version count: keeps time travel to the newest
    /// `keep_versions` versions and deletes older commits and checkpoints.
    /// Deletion needs a checkpoint at or below the oldest kept version
    /// (write them regularly with [`Table::checkpoint`]); without one
    /// nothing is deleted.
    pub fn expire_log(&self, keep_versions: u64) -> Result<ExpireReport, Error> {
        let snap = self.snapshot()?;
        let oldest_kept = (snap.version + 1).saturating_sub(keep_versions.max(1));
        let (commits, cps) = self.list_log()?;
        let Some(&c) = cps.iter().rev().find(|&&c| c <= oldest_kept) else {
            return Ok(ExpireReport::default());
        };
        let mut report = ExpireReport {
            checkpoint: Some(c),
            deleted: Vec::new(),
        };
        for v in commits.into_iter().filter(|&v| v < c) {
            let rel = log::commit_name(v);
            fs::remove_file(self.root.join(&rel))?;
            report.deleted.push(rel);
        }
        for v in cps.into_iter().filter(|&v| v < c) {
            let rel = log::checkpoint_name(v);
            fs::remove_file(self.root.join(&rel))?;
            report.deleted.push(rel);
        }
        Ok(report)
    }

    // ---- export ----

    /// EXPORT, not a storage mode: writes a decrypted, standard Delta table
    /// of `version` (None = newest) into `dest`, which must not exist or be
    /// empty. The copy holds the log needed for that version (from its
    /// newest checkpoint, or from version 0) and the data files it
    /// references; any Delta reader can open it. The caller owns the
    /// plaintext copy and its protection from here on.
    pub fn export_decrypted(
        &self,
        version: Option<u64>,
        dest: impl AsRef<Path>,
    ) -> Result<ExportReport, Error> {
        let dest = dest.as_ref();
        if dest.exists() && fs::read_dir(dest)?.next().is_some() {
            return Err(Error::AlreadyExists);
        }
        let snap = match version {
            Some(v) => Arc::new(self.snapshot_at(v)?),
            None => self.snapshot()?,
        };
        let v = snap.version;
        let (_, cps) = self.list_log()?;
        let cp = cps.into_iter().rev().find(|&c| c <= v);
        let mut files = Vec::new();
        if let Some(c) = cp {
            files.push(log::checkpoint_name(c));
        }
        let start = cp.map_or(0, |c| c + 1);
        files.extend((start..=v).map(log::commit_name));
        for f in &snap.files {
            files.push(log::uri_decode(&f.path)?);
        }
        fs::create_dir_all(dest.join("_delta_log"))?;
        let mut cp_rows = 0;
        for rel in &files {
            let plain = self.read_sealed(rel)?;
            if cp.is_some_and(|c| *rel == log::checkpoint_name(c)) {
                cp_rows = checkpoint::row_count(&plain)?;
            }
            let out = dest.join(rel);
            if let Some(d) = out.parent() {
                fs::create_dir_all(d)?;
            }
            fs::write(out, plain)?;
        }
        if let Some(c) = cp {
            let hint = json!({"version": c, "size": cp_rows}).to_string();
            fs::write(dest.join(log::LAST_CHECKPOINT), hint)?;
            files.push(log::LAST_CHECKPOINT.to_owned());
        }
        Ok(ExportReport { version: v, files })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use runi_seal::{Kek, KeyRing};
    use std::sync::Barrier;

    // The commit primitive: of N threads creating the same version file,
    // exactly one succeeds and the rest see a Conflict.
    #[test]
    fn create_new_has_exactly_one_winner() {
        let dir = std::env::temp_dir().join(format!("runi-delta-cn-{}", uuid4().unwrap()));
        let ring = KeyRing::new(Kek::from_bytes([1; 32], "k").unwrap());
        let schema = Schema::new(vec![Field::new("a", DataType::Long, true)]).unwrap();
        let t = Table::create(&dir, ring, schema, vec![], None).unwrap();
        let n = 8;
        let barrier = Barrier::new(n);
        let results: Vec<Result<(), Error>> = std::thread::scope(|s| {
            let hs: Vec<_> = (0..n)
                .map(|i| {
                    let t = &t;
                    let barrier = &barrier;
                    s.spawn(move || {
                        barrier.wait();
                        t.write_new(
                            &log::commit_name(1),
                            format!("{{\"commitInfo\":{{\"w\":{i}}}}}\n").as_bytes(),
                        )
                    })
                })
                .collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        assert!(
            results
                .iter()
                .filter(|r| r.is_err())
                .all(|r| matches!(r, Err(Error::Conflict(_))))
        );
        // No temporaries are left behind.
        let leftovers = fs::read_dir(dir.join("_delta_log"))
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(TMP_PREFIX)
            })
            .count();
        assert_eq!(leftovers, 0);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn uuid_is_v4_shaped() {
        let u = uuid4().unwrap();
        assert_eq!(u.len(), 36);
        assert_eq!(&u[14..15], "4");
        assert!(matches!(&u[19..20], "8" | "9" | "a" | "b"));
    }
}
