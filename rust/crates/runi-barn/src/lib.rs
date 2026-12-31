// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! An append-only, versioned key/value table kept entirely on an object store
//! — the Delta/Iceberg pattern scaled down to application metadata. There is
//! no database process: a table is a set of immutable Avro data files plus a
//! transaction log of JSON entries, and the only coordination primitive is the
//! store's atomic create ([`Store::put_if_absent`]).
//!
//! ```
//! use std::sync::Arc;
//! use runi_barn::{MemStore, Options, Row, Table};
//! use runi_context::Context;
//! use runi_seal::Kek;
//!
//! let ctx = Context::background();
//! let kek = Kek::from_bytes([7; 32], "kek-1")?;
//! let tb = Table::open(MemStore::new(), kek, "acme", "events", Options::default())?;
//! let v = tb.put(&ctx, &[Row::new("a", b"hello")])?;
//! let (rec, found) = tb.get(&ctx, "a")?;
//! assert!(found && rec.payload == b"hello" && rec.version == v);
//!
//! let snap = tb.snapshot(&ctx, v)?; // the table as it was at version v
//! assert_eq!(snap.scan(&ctx, "")?.len(), 1);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # Who seals
//!
//! A table seals at rest in one of two ways, chosen when it is opened:
//!
//! - [`Table::open`]: barn seals every object with runi-seal before the store
//!   sees it. Use this for stores that hold plaintext bytes, such as
//!   [`FileStore`] or [`MemStore`].
//! - [`Table::open_on_sealing_store`]: the store seals every object itself (a
//!   [`SealingStore`]). barn hands it the plaintext objects with no extra
//!   layer.
//!
//! # Layout
//!
//! Everything for one table lives under `tables/<scope>/<table>/`, where the
//! scope is a caller-chosen isolation prefix (an application, a project, a
//! customer) and both names match `^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$`:
//!
//! ```text
//! data/<hex>.avro            immutable Avro OCF rows (key, op put|del, ts, payload, ver, ord)
//! _log/%020d.json            commit N: {version, parent, ts, writer, add, remove, op}
//! _checkpoint/%020d.avro     the full live file set as of version N
//! _checkpoint/_last          the newest checkpoint version — a HINT only
//! ```
//!
//! A data file's name is 16 hex digits of its creation time (unix µs) followed
//! by 32 random hex digits. The time prefix lets [`Table::vacuum`] age an
//! orphan without reading it and without trusting server mtimes.
//!
//! # Every object is sealed
//!
//! Opened with [`Table::open`], a table
//! seals EVERY object it writes — data files, log entries, checkpoints and the
//! hint — with the [`runi_seal::Sealer`] it was opened with, and opens every
//! object it reads. The authenticated context is `runi-barn\0` followed by the
//! object's full key (`tables/<scope>/<table>/<path>`), so an object copied
//! into another scope's or table's prefix, or to another path in the same
//! table, fails to open instead of being served. There is no plaintext mode:
//! an object that was not sealed by this table's key ring under its own key is
//! [`ErrorKind::Corrupt`]. A [`Store`] therefore only ever holds ciphertext.
//!
//! # Commit
//!
//! Optimistic concurrency: read the head (the `_last` hint, then a LIST of
//! `_log/`), write the data file, then `put_if_absent(_log/<head+1>)`. Losing
//! that race yields [`ErrorKind::Exists`]; the writer re-reads the head and
//! conflict-checks. Appends never conflict. A compaction conflicts when a file
//! it removes is no longer live; it then re-plans from the new head. Retries
//! use jittered exponential backoff, up to [`Options::max_attempts`] (32 by
//! default). Versions are dense: 1, 2, 3, … with no gaps.
//!
//! # Read
//!
//! State = checkpoint + replay of later log entries. Rows merge by key with
//! last-writer-wins on (version, ordinal); a del row is a tombstone.
//! [`Table::snapshot`] reads the table as of any retained version.
//!
//! # Multi-table commit
//!
//! A [`Group`] commits several tables atomically with one `put_if_absent` on a
//! shared `_tx/` stream; see `MULTITABLE.md` (format delta, deviations) and
//! `ERRORS.md` (BARN-MT codes) in the crate directory.
//!
//! # Threads
//!
//! [`Table`] is `Send + Sync`; any number of threads (and tables in other
//! processes) may read and write one table. Data files are read in parallel.
//!
//! # What it is not
//!
//! No joins, no secondary indexes, no uniqueness
//! beyond the key, no SQL.
#![forbid(unsafe_code)]

mod cache;
mod data;
mod error;
mod filestore;
mod group;
mod log;
mod maintain;
mod mt_record;
pub(crate) mod obs;
mod store;
mod table;

#[cfg(test)]
mod tests;

use std::time::{Duration, SystemTime};

pub use error::{Error, ErrorKind, Result};
pub use filestore::FileStore;
pub use group::{
    Audit, AuditRecord, Committed, Group, GroupMaintainResult, GroupSnapshot, IDEM_WINDOW,
    TableFault, Tx,
};
pub use maintain::{CompactResult, VacuumResult};
pub use store::{MemStore, SealingStore, Store};
pub use table::{Clock, Options, Snapshot, Table};

/// The smallest retention [`Table::vacuum`] accepts. It exceeds
/// [`MAX_COMMIT_AGE`], so an in-flight commit's data files are never vacuumed.
pub const MIN_RETENTION: Duration = Duration::from_secs(10 * 60);

/// How long a commit may take from writing its data files to winning its log
/// version. Past it the commit fails with [`ErrorKind::StaleCommit`].
pub const MAX_COMMIT_AGE: Duration = Duration::from_secs(5 * 60);

/// One key/value put.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Row {
    /// The key; must not be empty.
    pub key: String,
    /// The value.
    pub payload: Vec<u8>,
}

impl Row {
    /// A row from anything string- and bytes-like.
    pub fn new(key: impl Into<String>, payload: impl Into<Vec<u8>>) -> Self {
        Row {
            key: key.into(),
            payload: payload.into(),
        }
    }
}

/// One live row as read back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// The key.
    pub key: String,
    /// The value.
    pub payload: Vec<u8>,
    /// The commit that wrote this value.
    pub version: i64,
    /// When the writer wrote it (microsecond precision).
    pub ts: SystemTime,
}

/// One row committed after a given version, as [`Snapshot::changes_since`]
/// reads it. Dereferences to its [`Record`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// The row.
    pub record: Record,
    /// The row's position within its commit. (version, ord) is the row's total
    /// order in the table.
    pub ord: i64,
    /// A tombstone written by a delete; the payload is then empty.
    pub deleted: bool,
}

impl std::ops::Deref for Change {
    type Target = Record;
    fn deref(&self) -> &Record {
        &self.record
    }
}

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
