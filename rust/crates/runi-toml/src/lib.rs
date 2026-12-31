// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Reads TOML v1.0.0, the configuration format of model sampling files, tool
//! manifests and frontmatter.
//!
//! ```
//! let doc = runi_toml::parse(r#"
//!     [[models]]
//!     name = "guide"
//!     temperature = 0.7
//!     stop = ["\n\n", "END"]
//! "#).unwrap();
//!
//! let models = doc.get("models").unwrap().as_array().unwrap();
//! let first = models[0].as_table().unwrap();
//! assert_eq!(first.get("name").unwrap().as_str(), Some("guide"));
//! assert_eq!(first.get("temperature").unwrap().as_float(), Some(0.7));
//! ```
//!
//! # Types
//!
//! Integers are `i64` and floats `f64`. An integer is **not** silently a
//! float: `as_float` on `Value::Integer` is `None`, because TOML distinguishes
//! them and a configuration file that says `1` meant an integer.
//!
//! An offset date-time keeps the offset the document wrote. The three local
//! kinds are [`DateTime`], [`Date`] and [`Time`]. These are plain records,
//! not calendar types: this crate has no dependencies and the standard
//! library has no date type, so they carry no zone database and do no
//! arithmetic.
//!
//! # What it refuses
//!
//! Defining a key or a table twice, appending with `[[ ]]` to an array
//! written inline, and adding keys to an inline table after it closes are all
//! rejected, as the specification requires. The error says where the first
//! definition was.
//!
//! Whole seconds run 00 to 59: TOML allows a leap second, and second 60 is an
//! error here rather than a silent roll-over into the next minute. Fractions
//! finer than a nanosecond are truncated, which the specification permits.
//!
//! This is TOML v1.0.0, not the later v1.1 additions: times must have
//! seconds, inline tables stay on one line, and `\e` and `\x` escapes are
//! errors.
//!
//! # What this is not
//!
//! It does not write TOML, and it reads one complete document at a time from
//! memory. It does not expand environment variables or include other files;
//! do that to the values it returns, where the rules are yours.
//!
//! # Differences from the Go package this is ported from
//!
//! The Go package also decodes into structs by reflection. Rust has no
//! equivalent without a derive macro and the dependencies one needs, so this
//! crate stops at the value tree: [`parse`] is the counterpart of Go's
//! `Parse`, and there is no `Unmarshal`. Reach into the result with
//! [`Value::get`] and the `as_*` accessors.

mod datetime;
mod error;
mod parse;
mod value;

pub use datetime::{Date, DateTime, OffsetDateTime, Time};
pub use error::{Error, Result};
pub use value::{Table, Value};

/// Reads a whole TOML document.
///
/// # Errors
///
/// Returns the first problem with the document, carrying its line and column.
pub fn parse(text: &str) -> Result<Table> {
    parse::parse(text.as_bytes())
}

/// Reads a whole TOML document from bytes, which must be UTF-8.
///
/// A leading byte order mark is skipped.
///
/// # Errors
///
/// Returns the first problem with the document, carrying its line and column.
pub fn parse_bytes(data: &[u8]) -> Result<Table> {
    parse::parse(data)
}
