// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Embedded Delta Lake tables, sealed at rest.
//!
//! A table is a directory in the open Delta Lake format: Parquet data files
//! plus a `_delta_log/` of newline-delimited JSON commits
//! (`00000000000000000000.json`, ...) with `protocol` (reader 1, writer 2),
//! `metaData` (Delta JSON schema, partition columns), `add`/`remove` (path,
//! size, partitionValues, modificationTime, dataChange, stats) and
//! `commitInfo` actions, and optional classic single-file Parquet
//! checkpoints with `_last_checkpoint`.
//!
//! ```
//! use runi_delta::{Batch, Column, DataType, Field, Schema, Table};
//! use runi_seal::{Kek, KeyRing};
//!
//! let dir = std::env::temp_dir().join(format!("runi-delta-doc-{}", std::process::id()));
//! let ring = KeyRing::new(Kek::from_bytes([7; 32], "kek-1")?);
//! let schema = Schema::new(vec![
//!     Field::new("ts", DataType::Timestamp, false),
//!     Field::new("disk_free", DataType::Long, true),
//! ])?;
//! let table = Table::create(&dir, ring, schema, vec![], Some("health"))?;
//! let batch = Batch::new(vec![
//!     Column::Timestamp(vec![Some(1_000_000), Some(2_000_000)]),
//!     Column::Long(vec![Some(500), None]),
//! ])?;
//! let v = table.append(&batch)?;
//! let snap = table.snapshot()?;
//! assert_eq!(snap.version(), v);
//! assert_eq!(table.scan(&snap)?.num_rows(), 2);
//! # std::fs::remove_dir_all(&dir).ok();
//! # Ok::<(), runi_delta::Error>(())
//! ```
//!
//! # Encrypted at the storage layer, standard once decrypted
//!
//! Every file the table writes (Parquet data, JSON commits, checkpoints,
//! `_last_checkpoint`) is sealed with a [`runi_seal::Sealer`] (AES-256-GCM
//! envelope) whose AAD is the file's table-relative path, so files cannot be
//! swapped between names. Opening a sealed file yields a byte-for-byte
//! standard Delta/Parquet file. There is no plaintext mode: a file that is
//! not sealed, sealed under another key, renamed or tampered with is an
//! error. [`Table::export_decrypted`] writes a decrypted copy of a version to
//! a caller-given directory for interoperability with other Delta readers;
//! it is an export, not a storage mode. File and directory NAMES are not
//! encrypted (partition values appear in directory names), so do not
//! partition on secret values.
//!
//! # Concurrency
//!
//! Commits are optimistic: a writer creates the next version file with an
//! atomic create-if-absent (a hard link of a fully written temporary file).
//! A writer that loses the race re-reads the new commits and retries: blind
//! appends always retry; a compaction whose input files were removed in the
//! meantime fails with [`Error::Conflict`], and so does any commit when the
//! table's metadata changed underneath it.
//!
//! # Parquet
//!
//! Data files are written by an in-crate Parquet implementation: one row
//! group, PLAIN encoding, UNCOMPRESSED data pages (v1), RLE/bit-packed
//! definition levels, column statistics with type-defined order, logical
//! types STRING and TIMESTAMP(MICROS, UTC). The reader accepts any number of
//! row groups and pages in that encoding and refuses compressed,
//! dictionary-encoded or v2 pages.
#![forbid(unsafe_code)]

mod checkpoint;
mod datafile;
mod log;
mod parquet;
mod schema;
mod table;
mod thrift;
mod time;

use std::fmt;

pub use log::{Action, AddFile, Metadata, Protocol, RemoveFile};
pub use schema::{Batch, Column, DataType, Field, Schema, Value};
pub use table::{
    CompactOptions, CompactReport, ExpireReport, ExportReport, Snapshot, Table, VacuumOptions,
    VacuumReport,
};

/// Why a table operation failed.
#[derive(Debug)]
pub enum Error {
    /// A file system operation failed.
    Io(std::io::Error),
    /// A file could not be sealed or opened (not sealed, wrong key,
    /// tampered, wrong path).
    Seal(runi_seal::Error),
    /// A file is not valid Delta/Parquet.
    Format(String),
    /// Data does not fit the schema, or the schema is invalid.
    Schema(String),
    /// A valid feature this crate does not implement.
    Unsupported(String),
    /// A concurrent commit made this one invalid.
    Conflict(String),
    /// The requested version is not (or no longer) in the log.
    VersionNotFound(u64),
    /// There is no table at the path.
    NotATable,
    /// A table (or export target) already exists at the path.
    AlreadyExists,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "delta: io: {e}"),
            Error::Seal(e) => write!(f, "delta: {e}"),
            Error::Format(m) => write!(f, "delta: format: {m}"),
            Error::Schema(m) => write!(f, "delta: schema: {m}"),
            Error::Unsupported(m) => write!(f, "delta: unsupported: {m}"),
            Error::Conflict(m) => write!(f, "delta: conflict: {m}"),
            Error::VersionNotFound(v) => write!(f, "delta: version {v} is not in the log"),
            Error::NotATable => f.write_str("delta: not a table"),
            Error::AlreadyExists => f.write_str("delta: already exists"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
            Error::Seal(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

impl From<runi_seal::Error> for Error {
    fn from(e: runi_seal::Error) -> Self {
        Error::Seal(e)
    }
}

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
