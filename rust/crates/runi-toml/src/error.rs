// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Every problem with a document, with the line and column it is at.

use core::fmt;

/// A problem with the document, carrying where it is.
///
/// Lines and columns are 1-based. The column counts characters, so it is what
/// an editor shows for a line holding non-ASCII text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    message: String,
    line: usize,
    column: usize,
}

impl Error {
    pub(crate) fn new(message: impl Into<String>, line: usize, column: usize) -> Self {
        Error {
            message: message.into(),
            line,
            column,
        }
    }
    /// What was wrong, without the position.
    pub fn message(&self) -> &str {
        &self.message
    }
    /// The 1-based line.
    pub fn line(&self) -> usize {
        self.line
    }
    /// The 1-based column, in characters.
    pub fn column(&self) -> usize {
        self.column
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "toml: {} (line {}:{})",
            self.message, self.line, self.column
        )
    }
}

impl std::error::Error for Error {}

/// The result of reading a document.
pub type Result<T> = core::result::Result<T, Error>;

/// The 1-based line and column of a byte offset. The column counts
/// characters, not bytes, so a line holding non-ASCII text reports the
/// column an editor shows.
pub(crate) fn position(data: &[u8], off: usize) -> (usize, usize) {
    let off = off.min(data.len());
    let before = &data[..off];
    let line = 1 + before.iter().filter(|&&c| c == b'\n').count();
    let start = match before.iter().rposition(|&c| c == b'\n') {
        Some(i) => i + 1,
        None => 0,
    };
    let col = 1 + String::from_utf8_lossy(&before[start..]).chars().count();
    (line, col)
}
