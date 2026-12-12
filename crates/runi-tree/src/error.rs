// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The one error this crate returns: an argument the tree cannot accept in
//! its current state.

use core::fmt;

/// |v| in [`Tree::set`](crate::Tree::set) is bounded by 2^960. Sums of up to
/// 2^60 values this large, and the intermediate terms compensated summation
/// forms from them, stay below `f64::MAX`, so no sum can overflow to +/-inf
/// and poison its ancestors.
pub const MAX_VALUE: f64 = 7.458340731200207e288; // 0x1p960

/// What was wrong with the argument. Every variant is an invalid argument;
/// match on the variant rather than on the message, which is not API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ErrorKind {
    /// A node named as the subject or the new parent is not in the tree.
    Unknown,
    /// `add` or `add_root` with a key already in the tree.
    Exists,
    /// `move_to` would place a node under itself or one of its descendants.
    Cycle,
    /// `remove` of a node that is not a leaf.
    HasChildren,
    /// A value that is not finite, or whose magnitude exceeds [`MAX_VALUE`].
    Value,
}

impl ErrorKind {
    const fn text(self) -> &'static str {
        match self {
            ErrorKind::Unknown => "unknown node",
            ErrorKind::Exists => "node exists",
            ErrorKind::Cycle => "node would become its own ancestor",
            ErrorKind::HasChildren => "node has children",
            ErrorKind::Value => "value must be finite with |v| <= 2^960",
        }
    }
}

/// An argument the tree cannot accept. Carries the [`ErrorKind`] and a short
/// detail naming what was rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    kind: ErrorKind,
    detail: String,
}

impl Error {
    pub(crate) fn new(kind: ErrorKind, detail: impl Into<String>) -> Self {
        Error {
            kind,
            detail: detail.into(),
        }
    }
    /// What was wrong.
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "tree: invalid argument: {}", self.kind.text())?;
        if !self.detail.is_empty() {
            write!(f, ": {}", self.detail)?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {}

/// The result of a fallible tree operation.
pub type Result<T> = core::result::Result<T, Error>;
