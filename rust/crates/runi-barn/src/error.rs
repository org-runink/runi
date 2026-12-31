// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! One error type for the table and for every [`Store`](crate::Store).
//!
//! An error carries the [`ErrorKind`] it was created with, and wrapping it with more
//! context ([`Error::context`]) keeps that kind and its source, so
//! `err.is(ErrorKind::NotFound)` answers whether a failure is a missing key,
//! however much context has been added. A store's own error type rides along as
//! the source and can be found again with [`Error::find`].

use std::fmt;
use std::sync::Arc;

/// What went wrong, as far as the table's logic is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    /// `put_if_absent` found the key already present. A store MUST report a
    /// lost atomic create with this kind; the table's correctness rests on it.
    Exists,
    /// `get` found no such key. A store MUST report absence with this kind.
    NotFound,
    /// A compaction's removed file was already removed by a concurrent commit,
    /// or another writer took the next version of a commit group.
    Conflict,
    /// Every attempt lost the race for the next log version.
    RetriesExhausted,
    /// The requested version has not been committed (or is not retained).
    NoVersion,
    /// The log, a checkpoint, a data file or a sealed object is inconsistent,
    /// undecodable or fails authentication.
    Corrupt,
    /// The commit's data files are older than [`MAX_COMMIT_AGE`](crate::MAX_COMMIT_AGE).
    StaleCommit,
    /// The caller's context was cancelled.
    Canceled,
    /// The caller's context deadline passed.
    DeadlineExceeded,
    /// A bad argument: a name, an empty key, a retention below the minimum.
    Invalid,
    /// Sealing failed, or the random source did: nothing may be written.
    Seal,
    /// Encoding an object failed.
    Encode,
    /// Any other store or I/O failure.
    Store,
}

/// A table or store error. Cheap to clone; `Send + Sync`.
#[derive(Clone)]
pub struct Error {
    kind: ErrorKind,
    msg: String,
    source: Option<Arc<dyn std::error::Error + Send + Sync + 'static>>,
}

impl Error {
    /// An error of `kind` with a message.
    pub fn new(kind: ErrorKind, msg: impl Into<String>) -> Self {
        Error {
            kind,
            msg: msg.into(),
            source: None,
        }
    }

    /// An error of `kind` caused by `source` (a store's own error type, say).
    /// The message is the source's text; [`Error::find`] recovers the source.
    pub fn with_source<E>(kind: ErrorKind, source: E) -> Self
    where
        E: std::error::Error + Send + Sync + 'static,
    {
        Error {
            kind,
            msg: source.to_string(),
            source: Some(Arc::new(source)),
        }
    }

    /// The error a store reports for a lost atomic create of `key`.
    pub fn exists(key: &str) -> Self {
        Error::new(
            ErrorKind::Exists,
            format!("barn: {key:?}: object already exists"),
        )
    }

    /// The error a store reports for a missing `key`.
    pub fn not_found(key: &str) -> Self {
        Error::new(
            ErrorKind::NotFound,
            format!("barn: {key:?}: object not found"),
        )
    }

    /// The error for a context that has ended.
    pub fn from_context(e: runi_context::Error) -> Self {
        let kind = match e {
            runi_context::Error::Canceled => ErrorKind::Canceled,
            runi_context::Error::DeadlineExceeded => ErrorKind::DeadlineExceeded,
        };
        Error::new(kind, e.to_string())
    }

    /// An I/O failure, classified: `NotFound` and `AlreadyExists` keep their
    /// meaning, everything else is a store failure.
    pub fn io(key: &str, e: std::io::Error) -> Self {
        let kind = match e.kind() {
            std::io::ErrorKind::NotFound => ErrorKind::NotFound,
            std::io::ErrorKind::AlreadyExists => ErrorKind::Exists,
            _ => ErrorKind::Store,
        };
        let msg = format!("barn: {key:?}: {e}");
        Error {
            kind,
            msg,
            source: Some(Arc::new(e)),
        }
    }

    /// The same error with `ctx` prepended to the message ("ctx: message").
    /// Kind and source are kept.
    #[must_use]
    pub fn context(mut self, ctx: impl fmt::Display) -> Self {
        self.msg = format!("{ctx}: {}", self.msg);
        self
    }

    /// The same message and source under another kind (to re-label an error
    /// as corrupt, for example).
    #[must_use]
    pub fn rekind(mut self, kind: ErrorKind) -> Self {
        self.kind = kind;
        self
    }

    /// What kind of failure this is.
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// Whether this error is of `kind`.
    pub fn is(&self, kind: ErrorKind) -> bool {
        self.kind == kind
    }

    /// The source error, if it is an `E`.
    pub fn find<E: std::error::Error + 'static>(&self) -> Option<&E> {
        let mut cur: Option<&(dyn std::error::Error + 'static)> =
            self.source.as_deref().map(|s| s as _);
        while let Some(e) = cur {
            if let Some(hit) = e.downcast_ref::<E>() {
                return Some(hit);
            }
            cur = e.source();
        }
        None
    }

    /// The message, without the kind.
    pub fn message(&self) -> &str {
        &self.msg
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.msg)
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.kind, self.msg)
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source.as_deref().map(|s| s as _)
    }
}

/// Shorthand.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Returns the context's error, if it has ended.
pub(crate) fn check(ctx: &runi_context::Context) -> Result<()> {
    match ctx.err() {
        Some(e) => Err(Error::from_context(e)),
        None => Ok(()),
    }
}
