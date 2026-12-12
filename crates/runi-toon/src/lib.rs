// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Reads and writes TOON, a token-oriented object notation that models emit
//! instead of JSON when the point is to spend fewer tokens.
//!
//! TOON is indentation-structured like YAML, with two additions that are the
//! whole reason it exists:
//!
//! ```text
//! name: "a scalar"
//! tags[3]: red,green,blue
//! parts[2]{sku,qty}:
//!   A-1,4
//!   B-2,9
//! steps:
//!   - label: "first"
//!     done: true
//! ```
//!
//! An array declares its length, and a uniform array of objects declares its
//! field names once and then writes rows. A list of ten objects with four
//! fields costs four field names instead of forty.
//!
//! # Reading what a model actually sent
//!
//! [`decode`] is deliberately tolerant of the things models get wrong about
//! their own output, and deliberately intolerant of everything else. It accepts
//! a reply wrapped in a ``` fence, with or without a language tag. It accepts a
//! declared length that disagrees with the number of values, because models
//! miscount, and the values are the data while the count is a restatement of
//! it -- [`decode`] takes the values and [`decode_strict`] refuses the
//! disagreement.
//!
//! It does NOT guess at structure. A row with the wrong number of columns, an
//! indentation step that matches no open block, or a quoted string that never
//! closes is an error with a line number, not a repair.
//!
//! # Delimiters
//!
//! A table's cells and an inline array's values are separated by a comma, a
//! tab or a pipe, declared inside the brackets of each header --
//! `rows[2\t]{id\tnote}:` -- and absent for comma. [`encode_with`] chooses it;
//! the reader takes whatever each header declares. A value is quoted only when
//! it contains the active delimiter, so tab is the cheap choice for prose.
//!
//! # Typed values
//!
//! [`ToToon`] and [`FromToon`] move typed values to and from the dynamic
//! [`Value`] with encoding/json's rules, which is what the Go package's
//! reflection walk applies; [`toon_struct!`] implements both for a struct,
//! with `json` and `toon` field tags.
//!
//! # Code ported from toon-go
//!
//! [`decode`] follows encoding/json, as runi/toon (Go) does. Code that used
//! github.com/toon-format/toon-go instead gets that library's behaviour from
//! [`parse_toongo`] and [`decode_toongo`]: the last of a repeated key wins,
//! keys and values are trimmed, names match exactly, null does not fill a
//! string, number, bool, list, map or struct.
//!
//! # What this crate is not
//!
//! It is not a YAML parser: one indentation unit per document, no tabs, no
//! anchors, no multi-line scalars, no comments. It does not quote keys: a key
//! containing a colon, a delimiter or a newline is written as it is and will
//! not read back.
//!
//! # Concurrency
//!
//! Every function here is pure and allocation-light; [`Value`] is
//! `Send + Sync`, so callers fan encode and decode out across cores freely.
#![forbid(unsafe_code)]

use std::fmt;

mod encode;
mod num;
mod parse;
mod typed;
mod unicode_tables;
mod value;

#[cfg(test)]
mod tests;

pub use typed::{Cx, FieldTag, Fields, FromToon, MapKey, ToToon};
pub use value::{Bytes, Key, Map, Number, Value, object};

/// Says what was wrong and on which line of the input, counting from 1 and
/// counting the fence if there was one, so the number matches what the caller
/// is looking at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyntaxError {
    /// The line of the input the error is on, counting from 1.
    pub line: usize,
    /// What was wrong.
    pub msg: String,
}

impl fmt::Display for SyntaxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "toon: line {}: {}", self.line, self.msg)
    }
}

impl std::error::Error for SyntaxError {}

/// A value that does not fit its destination, as encoding/json's
/// UnmarshalTypeError says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypeError {
    /// What the document held: "string", "number 2.5", "object", ...
    pub got: String,
    /// Where, as dotted field names and indexes; empty at the top.
    pub path: String,
    /// The destination's type.
    pub ty: &'static str,
}

/// Every error this crate returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The text is not TOON.
    Syntax(SyntaxError),
    /// An [`Options`] field outside the values its doc names. Go's ErrInvalid.
    Invalid(String),
    /// A value with no TOON representation: a bare scalar as a document, an
    /// empty list inside a list, or text a type refused.
    Encode(String),
    /// A document value that does not fit its typed destination.
    Type(TypeError),
    /// A NaN or infinity in a typed value or destination, which encoding/json
    /// cannot carry, or a struct tag option this port does not implement.
    Unsupported(String),
    /// A document value that does not fit its destination under toon-go's
    /// rules ([`decode_toongo`]), worded as toon-go words it, path first:
    /// "tags: index 1: toon: cannot assign <nil> to string".
    Assign(String),
}

impl Error {
    /// Whether this is a bad option (Go's `errors.Is(err, ErrInvalid)`).
    pub fn is_invalid(&self) -> bool {
        matches!(self, Error::Invalid(_))
    }

    /// The syntax error, if that is what this is.
    pub fn syntax(&self) -> Option<&SyntaxError> {
        match self {
            Error::Syntax(s) => Some(s),
            _ => None,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Syntax(s) => s.fmt(f),
            Error::Invalid(m) => write!(f, "toon: invalid option: {m}"),
            Error::Encode(m) => write!(f, "toon: {m}"),
            Error::Type(t) if t.path.is_empty() => {
                write!(
                    f,
                    "toon: cannot unmarshal {} into a value of type {}",
                    t.got, t.ty
                )
            }
            Error::Type(t) => write!(
                f,
                "toon: cannot unmarshal {} into field {} of type {}",
                t.got, t.path, t.ty
            ),
            Error::Unsupported(m) => write!(f, "toon: unsupported value: {m}"),
            Error::Assign(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for Error {}

impl From<SyntaxError> for Error {
    fn from(e: SyntaxError) -> Self {
        Error::Syntax(e)
    }
}

/// Controls how a document is written. The default is what [`encode`] uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// Separates the values of an inline array and the cells of a table row:
    /// ',' (the default; '\0' also means comma), '\t' or '|'. It is declared
    /// in every array header -- `items[2|]{a|b}` -- so any TOON reader knows
    /// how to split the rows. Anything else makes [`encode_with`] fail with
    /// [`Error::Invalid`].
    ///
    /// Tab is usually the cheapest: a value is quoted when it contains the
    /// active delimiter, so with commas every cell holding prose pays for two
    /// quote characters, and with tabs it pays for nothing.
    pub delimiter: char,
}

impl Default for Options {
    fn default() -> Self {
        Options { delimiter: ',' }
    }
}

impl Options {
    fn delim(&self) -> Result<u8, Error> {
        match self.delimiter {
            '\0' | ',' => Ok(b','),
            '\t' => Ok(b'\t'),
            '|' => Ok(b'|'),
            d => Err(Error::Invalid(format!(
                "delimiter {d:?} is not one TOON declares; use ',', '\\t' or '|'"
            ))),
        }
    }
}

/// Writes v as TOON. Keys are sorted, so the same value always gives the same
/// bytes. A list of objects that all share the same keys is written as a
/// table; anything else as a dash list.
pub fn encode<T: ToToon + ?Sized>(v: &T) -> Result<String, Error> {
    encode_with(v, Options::default())
}

/// [`encode`] with a choice of delimiter.
pub fn encode_with<T: ToToon + ?Sized>(v: &T, o: Options) -> Result<String, Error> {
    let delim = o.delim()?;
    match v.as_toon_value() {
        Some(doc) => encode::encode_value(doc, delim),
        None => encode::encode_value(&v.to_toon()?, delim),
    }
}

/// Returns the document as a [`Value`], for callers with no type to decode
/// into. Whole numbers are [`Value::Int`], so every digit survives.
pub fn parse(text: &str) -> Result<Value, Error> {
    Ok(parse::parse(text, false, false, false)?)
}

/// Parses text as TOON into a new T. Field mapping follows encoding/json's
/// rules (see [`FromToon`]). A declared array length that disagrees with the
/// number of values is taken as the model miscounting, and the values win.
pub fn decode<T: FromToon + Default>(text: &str) -> Result<T, Error> {
    let mut t = T::default();
    run(text, &mut t, false)?;
    Ok(t)
}

/// [`decode`], except a declared array length that does not match the number
/// of values is an error. Use it when the count is load-bearing.
pub fn decode_strict<T: FromToon + Default>(text: &str) -> Result<T, Error> {
    let mut t = T::default();
    run(text, &mut t, true)?;
    Ok(t)
}

/// Parses text as TOON into an existing value, merging as json.Unmarshal
/// does: keys the document lacks leave fields as they were, and on a type
/// mismatch the fields that did fit are still filled. A document holding a
/// NaN or infinity that does not fit is refused whole, leaving dst untouched,
/// which is what the Go package's hand-over to encoding/json does.
pub fn decode_into<T: FromToon + Clone>(text: &str, dst: &mut T) -> Result<(), Error> {
    run_into(text, dst, false)
}

/// [`decode_into`] with [`decode_strict`]'s count check.
pub fn decode_strict_into<T: FromToon + Clone>(text: &str, dst: &mut T) -> Result<(), Error> {
    run_into(text, dst, true)
}

/// Returns the document as toon-go's `Decode` does (github.com/toon-format/toon-go,
/// v0.0.0-20251202084852-7ca0e27c4e8c, strict as its default): a repeated key
/// keeps its LAST value instead of being refused; keys and values are trimmed
/// of white space (tabs and doubled spaces around a value are not kept); a key
/// with nothing after it and nothing under it is an empty object, not null;
/// every number is a float64 ([`Value::Float`]). A declared array length that
/// disagrees with the values is an error, as toon-go's strict mode makes it.
/// Syntax errors are this crate's, worded its own way.
pub fn parse_toongo(text: &str) -> Result<Value, Error> {
    let mut v = parse::parse(text, true, true, true)?;
    v.make_json_generic();
    Ok(v)
}

/// Parses text as toon-go's `Unmarshal` does, for callers ported from Go code
/// that used toon-go (TIDDE's agent session protocol): the document is read as
/// [`parse_toongo`] reads it, then assigned field by field with toon-go's
/// rules, which are NOT encoding/json's:
///
/// - a struct field is looked up by its exact name (no case folding): the
///   `toon` tag's name, else the `json` tag's, else the field's identifier;
/// - null is refused for a string, number, bool, list, map or struct
///   ("name: toon: cannot assign <nil> to string") and accepted for an
///   `Option` (None) or a [`Value`] (null);
/// - a number must be whole for an integer and fit it; a number is never a
///   string, a string never a number;
/// - the first value that does not fit ends the decode with an
///   [`Error::Assign`]; the fields declared before it are already filled (see
///   [`decode_toongo_into`]); a list is replaced only when all of it fits.
///
/// A map's keys are visited in byte order (Go's are in random order, which
/// only matters for which misfit is reported when several do not fit).
pub fn decode_toongo<T: FromToon + Default>(text: &str) -> Result<T, Error> {
    let mut t = T::default();
    decode_toongo_into(text, &mut t)?;
    Ok(t)
}

/// [`decode_toongo`] into an existing value. On a misfit, what was assigned
/// before it stays, as toon-go leaves it.
pub fn decode_toongo_into<T: FromToon>(text: &str, dst: &mut T) -> Result<(), Error> {
    let doc = parse::parse(text, true, true, true)?;
    let mut cx = Cx::new_toongo();
    dst.merge_toon(doc, &mut cx);
    cx.finish()
}

fn non_finite_refusal() -> Error {
    Error::Unsupported("NaN or infinity cannot fill a typed destination".into())
}

fn run<T: FromToon>(text: &str, dst: &mut T, strict: bool) -> Result<(), Error> {
    let doc = parse::parse(text, strict, T::GENERIC, false)?;
    let refuse_whole = !T::GENERIC && doc.has_non_finite();
    let mut cx = Cx::new(T::GENERIC);
    dst.merge_toon(doc, &mut cx);
    cx.finish().map_err(|e| {
        if refuse_whole {
            non_finite_refusal()
        } else {
            e
        }
    })
}

fn run_into<T: FromToon + Clone>(text: &str, dst: &mut T, strict: bool) -> Result<(), Error> {
    let doc = parse::parse(text, strict, T::GENERIC, false)?;
    if T::GENERIC || !doc.has_non_finite() {
        let mut cx = Cx::new(T::GENERIC);
        dst.merge_toon(doc, &mut cx);
        return cx.finish();
    }
    let mut scratch = dst.clone();
    let mut cx = Cx::new(false);
    scratch.merge_toon(doc, &mut cx);
    cx.finish().map_err(|_| non_finite_refusal())?;
    *dst = scratch;
    Ok(())
}
