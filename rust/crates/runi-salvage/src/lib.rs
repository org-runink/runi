// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Gets JSON out of text that was supposed to be JSON and is not quite: a
//! language model's reply.
//!
//! Ask a model for a JSON object and you will mostly get one, wrapped in
//! something: a markdown code fence, a sentence of preamble ("Sure! Here is
//! the analysis:"), a closing remark, two objects where you asked for one, or
//! an array where you asked for an object. A JSON parser rightly refuses all
//! of it. The usual fix is a regular expression from the first "{" to the
//! last "}", which breaks as soon as the prose contains a brace, a string
//! contains one, or the reply holds two values.
//!
//! This crate scans instead of matching. It walks the text once, honouring
//! JSON string literals and escapes, and yields every top-level balanced
//! object or array in order. [`decode`] tries the whole text first, then each
//! candidate in order, and stops at the first one that decodes into the
//! destination with no trailing data. [`candidates`] returns the raw values
//! if you want to choose yourself.
//!
//! Destinations are typed. Go reads struct tags by reflection; here a
//! struct describes itself with a field table by implementing [`Object`]
//! (no derive, no macro), and every other destination implements
//! [`Decode`]: strings, numbers, booleans, `Option`, `Vec`, string-keyed
//! maps, and [`Json`] for any value at all. The rules are those of Go's
//! `encoding/json`: unknown members ignored (refused by [`decode_strict`]),
//! keys matched exactly and then case-insensitively, `null` leaving a scalar
//! alone, a number out of range for its field refused.
//!
//! # What it does not do
//!
//! It extracts; it never repairs. A trailing comma, single-quoted strings,
//! unquoted keys, comments, NaN, or a reply cut off mid-object are not fixed,
//! and such a value is skipped. A "repaired" document is a guess about what
//! the model meant, and a plausible guess that decodes is worse than an
//! honest failure.
//!
//! A candidate that decodes is only well-formed, not correct: validate what
//! you decoded.
//!
//! # Speed
//!
//! The reply this crate was written for — prose around one flat JSON object,
//! read into a struct of ordinary fields — is decoded in a single pass. That
//! path is a shortcut, never a second opinion: anything it is not certain
//! of, from an escape in a string to a type with decoding of its own, it
//! declines and hands back, so what decodes, and what it decodes to, is the
//! same either way. The tests hold it to that by running generated replies
//! through both.
//!
//! Bound the input yourself. The scan is linear for ordinary replies, but
//! text with many brackets that never close makes it quadratic, and decode
//! parses each candidate it tries until one fits. On success the destination
//! is replaced, not merged into: a failed attempt never leaves it partly
//! filled.
//!
//! Every function is pure and thread-safe: no global state, so callers can
//! decode replies on every core at once.
//!
//! A destination is a `&mut` reference, so the "not a pointer" and "nil
//! pointer" refusals of the Go package are compile errors here:
//!
//! ```compile_fail
//! let v = runi_salvage::Json::Null;
//! runi_salvage::decode(r#"{"title":"x"}"#, v).unwrap(); // a value, not a reference
//! ```

#![forbid(unsafe_code)]

mod fast;
mod json;
mod scan;

#[doc(hidden)]
pub use json::ObjectDyn;
pub use json::{Decode, DecodeError, Json, Kind, Object, Parser, Slot, valid};
pub use scan::Value;

use std::fmt;

/// Why nothing was decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Error {
    /// No value in the text decoded into the destination.
    NoJson,
    /// The text was cut off: a bracket, or a string, was opened and never
    /// closed.
    Truncated,
    /// More than one value in the text decoded into the destination (the
    /// count), so which one was meant is a guess.
    Ambiguous(usize),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NoJson => {
                f.write_str("salvage: no JSON value in the text decoded into the destination")
            }
            Error::Truncated => f.write_str("salvage: the text is truncated"),
            Error::Ambiguous(n) => write!(
                f,
                "salvage: more than one value decodes into the destination: {n} of them"
            ),
        }
    }
}

impl std::error::Error for Error {}

/// Every top-level balanced JSON object or array in `text`, in order of
/// appearance. A value nested inside another is part of its enclosing value,
/// and an opening bracket that is never closed yields nothing — not even the
/// values inside it. See [`scan`] to know that the text was cut off.
///
/// A candidate is balanced, not necessarily valid JSON: decode checks that.
pub fn candidates(text: &str) -> Vec<&str> {
    scan(text).0.into_iter().map(|v| v.json).collect()
}

/// Every top-level balanced value in `text`, and whether the text was
/// truncated: a bracket was opened and never closed, or the prose stops
/// inside a quotation.
///
/// Truncation is reported because it is the one failure that silently
/// produces a WRONG answer rather than no answer: a reply cut off at a token
/// limit leaves its outer object unclosed while the objects nested inside it
/// are complete, and treating those as top-level hands back a fragment that
/// decodes cleanly and means something else. Scan yields nothing for the
/// unclosed region and sets the flag, so a caller can fail closed.
pub fn scan(text: &str) -> (Vec<Value<'_>>, bool) {
    let mut vals = Vec::new();
    let truncated = scan::scan_values(text, |v| {
        vals.push(v);
        true
    });
    (vals, truncated)
}

/// The first candidate that is valid JSON. It does not consider the text as
/// a whole; use [`decode`] for that.
pub fn first(text: &str) -> Option<&str> {
    let mut out = None;
    scan::scan_values(text, |c| {
        if valid(c.json) {
            out = Some(c.json);
            return false;
        }
        true
    });
    out
}

/// Stores in `dst` the first JSON value in `text` that decodes into it: the
/// whole text if it is one JSON value, otherwise each candidate in order.
/// Unknown object members are ignored. [`Error::NoJson`] if nothing decodes;
/// `dst` is then untouched.
pub fn decode<T: Decode + Default>(text: &str, dst: &mut T) -> Result<(), Error> {
    decode_with(text, dst, false, true)
}

/// [`decode`], except a value carrying members the destination does not
/// have is not a match. Use it when the shape itself is the signal.
pub fn decode_strict<T: Decode + Default>(text: &str, dst: &mut T) -> Result<(), Error> {
    decode_with(text, dst, true, true)
}

/// [`decode`] without the fast path: what the crate costs when a reply is
/// one it hands to the general decoder. For benchmarks and equivalence
/// checks; the result is always the same as `decode`'s.
#[doc(hidden)]
pub fn decode_general<T: Decode + Default>(text: &str, dst: &mut T) -> Result<(), Error> {
    decode_with(text, dst, false, false)
}

pub(crate) fn decode_with<T: Decode + Default>(
    text: &str,
    dst: &mut T,
    strict: bool,
    fast: bool,
) -> Result<(), Error> {
    if !strict && fast && fast::fast_path(text, dst) {
        return Ok(());
    }
    let trimmed = text.trim();
    if opens_a_value(trimmed) && decode_whole(trimmed, dst, strict, fast).is_ok() {
        return Ok(());
    }
    let mut found = false;
    scan::scan_values(text, |c| {
        found = decode_exact(c.json, dst, strict, fast).is_ok();
        !found
    });
    if found { Ok(()) } else { Err(Error::NoJson) }
}

/// [`decode`] for callers who need the reply to be unambiguous, and it fails
/// closed: [`Error::Truncated`] if the text was cut off,
/// [`Error::Ambiguous`] if more than one value decodes, [`Error::NoJson`] if
/// none does. `dst` is written only on success.
///
/// This is the one to reach for when the decoded value drives a decision. A
/// model asked for a verdict and cut off at a token limit, or answering
/// twice, is not a verdict. An array holding exactly one value is also read
/// as that value: models asked for an object routinely wrap it in a list.
pub fn decode_one<T: Decode + Default>(text: &str, dst: &mut T) -> Result<(), Error> {
    decode_one_with(text, dst, true)
}

pub(crate) fn decode_one_with<T: Decode + Default>(
    text: &str,
    dst: &mut T,
    fast: bool,
) -> Result<(), Error> {
    let (vals, truncated) = scan(text);
    if truncated {
        return Err(Error::Truncated);
    }
    let trimmed = text.trim();
    if opens_a_value(trimmed) && decode_whole(trimmed, dst, false, fast).is_ok() {
        return Ok(());
    }
    // Counted against a scratch value, never the destination, so a refusal
    // leaves the destination as it was.
    let mut scratch = T::default();
    let mut matches: Vec<&str> = Vec::new();
    for c in &vals {
        let inner = json::single_element(c.json.trim());
        for cand in std::iter::once(c.json).chain(inner) {
            if decode_exact(cand, &mut scratch, false, fast).is_ok() {
                matches.push(cand);
                break;
            }
        }
    }
    match matches.len() {
        0 => Err(Error::NoJson),
        1 => decode_exact(matches[0], dst, false, fast).map_err(|_| Error::NoJson),
        n => Err(Error::Ambiguous(n)),
    }
}

/// Whether `s` could be a JSON value at all: it has to begin like one.
fn opens_a_value(s: &str) -> bool {
    matches!(
        s.as_bytes().first(),
        Some(b'{' | b'[' | b'"' | b't' | b'f' | b'n' | b'-' | b'0'..=b'9')
    )
}

/// Decodes `s` — trimmed, non-empty, opening like a value — into `dst` only
/// if the WHOLE of `s` is that one value.
fn decode_whole<T: Decode + Default>(
    s: &str,
    dst: &mut T,
    strict: bool,
    fast: bool,
) -> Result<(), DecodeError> {
    let b = s.as_bytes();
    if b[0] != b'{' && b[0] != b'[' {
        // A bare scalar: it ends where the grammar says, and everything after
        // it must be blank.
        let end = json::value_end(b, 0).ok_or(DecodeError::Syntax)?;
        if !s[end..].trim().is_empty() {
            return Err(DecodeError::Syntax);
        }
        return decode_exact(&s[..end], dst, strict, fast);
    }
    // A bracketed value ends at the bracket that closes it, which the
    // scanner finds in one pass over the structure.
    let mut span = None;
    scan::scan_values(s, |c| {
        span = Some((c.start, c.end));
        false
    });
    match span {
        Some((0, end)) if s[end..].trim().is_empty() => decode_exact(&s[..end], dst, strict, fast),
        _ => Err(DecodeError::Syntax),
    }
}

/// Decodes `s`, already known to be exactly one value with nothing after it,
/// into a fresh value that replaces `dst` only on success.
fn decode_exact<T: Decode + Default>(
    s: &str,
    dst: &mut T,
    strict: bool,
    fast: bool,
) -> Result<(), DecodeError> {
    if !strict && fast && fast::fast_exact(s, dst) {
        return Ok(());
    }
    if !valid(s) {
        return Err(DecodeError::Syntax);
    }
    let mut fresh = T::default();
    fresh.decode(&mut Parser::new(s, strict))?;
    *dst = fresh;
    Ok(())
}

#[cfg(test)]
mod tests;
