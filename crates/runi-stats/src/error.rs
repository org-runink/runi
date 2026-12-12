// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use std::fmt;

/// Every error this crate returns. Match on the variant; the message text is
/// not part of the API.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// A computation had no data to work with.
    Empty,
    /// Two samples that must be the same length were not.
    LengthMismatch,
    /// A scaler has not been fitted to any data: the default value, or one
    /// rebuilt from storage without going through its `new` constructor.
    NotFitted,
    /// A constructor parameter was NaN, infinite, or outside the range its
    /// documentation names.
    Invalid(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Empty => f.write_str("stats: no data"),
            Error::LengthMismatch => f.write_str("stats: samples have different lengths"),
            Error::NotFitted => f.write_str("stats: scaler has not been fitted"),
            Error::Invalid(why) => write!(f, "stats: invalid argument: {why}"),
        }
    }
}

impl std::error::Error for Error {}
