// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The fast path. One shape of reply dominates: prose around a single JSON
//! object, read into a struct of ordinary fields. For that shape the general
//! path walks the text to find the object, validates it, and parses it again
//! to fill the destination. This does it in one pass.
//!
//! It is a shortcut, never a second opinion. Every doubt ends the same way:
//! return false, and the caller runs exactly the code that ran before. It
//! reports success ONLY when it has decoded the value completely and the
//! general path would have decoded it to the same thing; that is why it
//! refuses escapes in strings, numbers it cannot parse, values it cannot
//! assign, keys whose case does not match, nested values for a field, `null`
//! for a field it does not fill itself, and types with decoding of their own.
//! The tests run the same inputs through both paths and compare.

use crate::json::{
    Decode, ObjectDyn, Slot, eq_fold, is_digit, scan_number, scan_string, skip_space,
};
use crate::scan::index_from;

/// Caps the fields a struct may have and still take the fast path.
pub(crate) const MAX_FAST_FIELDS: usize = 32;
/// Caps nesting the fast path will skip past in a member nobody asked for.
pub(crate) const MAX_FAST_DEPTH: usize = 32;
/// Caps how many members of one object are held before being written.
pub(crate) const MAX_FAST_ASSIGN: usize = 24;

/// Whether a name is ordinary enough to compare as bytes.
pub(crate) const fn plain_name(s: &str) -> bool {
    let b = s.as_bytes();
    if b.is_empty() {
        return false;
    }
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if !(c.is_ascii_alphanumeric() || c == b'_' || c == b'-' || c == b'.') {
            return false;
        }
        i += 1;
    }
    true
}

const fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// Whether a field table may take the fast path: at most 32 fields, every
/// name plain, and no name listed twice (which field wins is the general
/// path's rule to apply).
pub(crate) const fn layout_ok(fields: &[&str]) -> bool {
    if fields.len() > MAX_FAST_FIELDS {
        return false;
    }
    let mut i = 0;
    while i < fields.len() {
        if !plain_name(fields[i]) {
            return false;
        }
        let mut j = i + 1;
        while j < fields.len() {
            if same(fields[i], fields[j]) {
                return false;
            }
            j += 1;
        }
        i += 1;
    }
    true
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Str,
    Bool,
    Int(u32),
    Uint(u32),
    F32,
    F64,
    Other,
}

fn kind_of(obj: &mut dyn ObjectDyn, i: usize) -> Kind {
    match obj.slot(i) {
        Slot::Str(_) => Kind::Str,
        Slot::Bool(_) => Kind::Bool,
        Slot::I8(_) => Kind::Int(8),
        Slot::I16(_) => Kind::Int(16),
        Slot::I32(_) => Kind::Int(32),
        Slot::I64(_) => Kind::Int(64),
        Slot::U8(_) => Kind::Uint(8),
        Slot::U16(_) => Kind::Uint(16),
        Slot::U32(_) => Kind::Uint(32),
        Slot::U64(_) => Kind::Uint(64),
        Slot::F32(_) => Kind::F32,
        Slot::F64(_) => Kind::F64,
        Slot::Other(_) => Kind::Other,
    }
}

/// One member the parse has read and the destination has not been given
/// yet: which field, and the value as a span of the text (a string) or raw
/// bits (everything else).
#[derive(Clone, Copy, Default)]
struct Assign {
    num: u64,
    lo: usize,
    hi: usize,
    index: u16,
}

/// A whole object, collected before any of it reaches the destination, so
/// the fast path can be abandoned half way. It stays in the caller's frame.
struct Acc {
    n: usize,
    buf: [Assign; MAX_FAST_ASSIGN],
}

impl Acc {
    fn new() -> Acc {
        Acc {
            n: 0,
            buf: [Assign::default(); MAX_FAST_ASSIGN],
        }
    }
    fn add(&mut self, a: Assign) -> bool {
        if self.n == self.buf.len() {
            return false;
        }
        self.buf[self.n] = a;
        self.n += 1;
        true
    }
}

/// The field a key names: `Ok(Some(i))`, `Ok(None)` for a key no field
/// answers to (to skip), and `Err` when only a case-insensitive match exists
/// — the general path's rule to apply.
fn find(fields: &[&str], key: &[u8]) -> Result<Option<usize>, ()> {
    for (i, n) in fields.iter().enumerate() {
        let n = n.as_bytes();
        if n.len() == key.len() && n[0] == key[0] && n == key {
            return Ok(Some(i));
        }
    }
    // The key's bytes are a slice of a &str at quote boundaries.
    let key = std::str::from_utf8(key).map_err(|_| ())?;
    if fields.iter().any(|n| eq_fold(n, key)) {
        return Err(());
    }
    Ok(None)
}

/// Decode's whole job for the shape it is asked for most. The first
/// candidate begins at the first opening bracket in the text; when that is a
/// '{' and the object there is valid, the whole-text attempt could only have
/// decoded that same object, so it is the value decode would arrive at.
pub(crate) fn fast_path<T: Decode + ?Sized>(text: &str, dst: &mut T) -> bool {
    let Some(obj) = dst.as_object() else {
        return false;
    };
    if !obj.fast_ok() {
        return false;
    }
    let s = text.as_bytes();
    let at = index_from(text, b'{', 0);
    if at == s.len() || index_from(text, b'[', 0) < at {
        return false; // no object, or an array is candidate one
    }
    let mut acc = Acc::new();
    if parse(obj, s, at, &mut acc).is_none() {
        return false;
    }
    apply(obj, text, &acc);
    true
}

/// The fast path for a value whose extent is already known: the object must
/// be the whole of `s`.
pub(crate) fn fast_exact<T: Decode + ?Sized>(s: &str, dst: &mut T) -> bool {
    if !s.starts_with('{') {
        return false;
    }
    let Some(obj) = dst.as_object() else {
        return false;
    };
    if !obj.fast_ok() {
        return false;
    }
    let mut acc = Acc::new();
    match parse(obj, s.as_bytes(), 0, &mut acc) {
        Some(end) if end == s.len() => {
            apply(obj, s, &acc);
            true
        }
        _ => false,
    }
}

/// Writes a whole decoded object into the destination, replacing it.
fn apply(obj: &mut dyn ObjectDyn, s: &str, acc: &Acc) {
    obj.reset();
    for a in &acc.buf[..acc.n] {
        match obj.slot(usize::from(a.index)) {
            Slot::Str(v) => s[a.lo..a.hi].clone_into(v),
            Slot::Bool(v) => *v = a.num != 0,
            Slot::I8(v) => *v = a.num as i64 as i8,
            Slot::I16(v) => *v = a.num as i64 as i16,
            Slot::I32(v) => *v = a.num as i64 as i32,
            Slot::I64(v) => *v = a.num as i64,
            Slot::U8(v) => *v = a.num as u8,
            Slot::U16(v) => *v = a.num as u16,
            Slot::U32(v) => *v = a.num as u32,
            Slot::U64(v) => *v = a.num,
            Slot::F32(v) => *v = f32::from_bits(a.num as u32),
            Slot::F64(v) => *v = f64::from_bits(a.num),
            Slot::Other(_) => {}
        }
    }
}

/// Reads the object literal at `s[at]` into `acc`; the offset just past its
/// closing brace.
fn parse(obj: &mut dyn ObjectDyn, s: &[u8], at: usize, acc: &mut Acc) -> Option<usize> {
    let fields = obj.fields();
    let mut i = skip_space(s, at + 1);
    if s.get(i) == Some(&b'}') {
        return Some(i + 1);
    }
    loop {
        if s.get(i) != Some(&b'"') {
            return None;
        }
        let (lo, hi, e, plain) = scan_string(s, i)?;
        if !plain {
            // An escaped key has to be unescaped before it can be compared.
            return None;
        }
        // Every name is non-empty (layout_ok), so an empty key names nothing.
        let idx = if lo == hi {
            None
        } else {
            find(fields, &s[lo..hi]).ok()?
        };
        i = skip_space(s, e);
        if s.get(i) != Some(&b':') {
            return None;
        }
        i = value(obj, s, skip_space(s, i + 1), idx, acc)?;
        i = skip_space(s, i);
        match s.get(i)? {
            b',' => i = skip_space(s, i + 1),
            b'}' => return Some(i + 1),
            _ => return None,
        }
    }
}

/// Reads one member value at `s[i]` and, when `idx` names a field, records
/// it. A value no field asked for is still validated before it is skipped.
fn value(
    obj: &mut dyn ObjectDyn,
    s: &[u8],
    i: usize,
    idx: Option<usize>,
    acc: &mut Acc,
) -> Option<usize> {
    let c = *s.get(i)?;
    let field = idx.map(|f| (f, kind_of(obj, f)));
    match c {
        b'"' => {
            let (lo, hi, e, plain) = scan_string(s, i)?;
            let Some((f, kind)) = field else {
                return Some(e);
            };
            // An escape has to be expanded; that is the general path's.
            if kind != Kind::Str || !plain {
                return None;
            }
            acc.add(Assign {
                num: 0,
                lo,
                hi,
                index: f as u16,
            })
            .then_some(e)
        }
        b't' | b'f' => {
            let (want, b): (&[u8], u64) = if c == b't' {
                (b"true", 1)
            } else {
                (b"false", 0)
            };
            if !s[i..].starts_with(want) {
                return None;
            }
            if let Some((f, kind)) = field
                && (kind != Kind::Bool
                    || !acc.add(Assign {
                        num: b,
                        index: f as u16,
                        ..Assign::default()
                    }))
            {
                return None;
            }
            Some(i + want.len())
        }
        b'n' => {
            if !s[i..].starts_with(b"null") {
                return None;
            }
            // null leaves a scalar alone, and every field the object does not
            // mention is fresh already. A field the fast path does not fill
            // (a list, a map, a custom decoder) may give null a meaning of its
            // own, so that is the general path's.
            if matches!(field, Some((_, Kind::Other))) {
                return None;
            }
            Some(i + 4)
        }
        b'{' | b'[' => {
            if field.is_some() {
                return None; // a value with structure needs the real decoder
            }
            skip_value(s, i, 0)
        }
        _ => {
            let e = scan_number(s, i)?;
            let Some((f, kind)) = field else {
                return Some(e);
            };
            // The literal is ASCII by the grammar.
            let lit = std::str::from_utf8(&s[i..e]).ok()?;
            let num = store_number(lit, kind)?;
            acc.add(Assign {
                num,
                index: f as u16,
                ..Assign::default()
            })
            .then_some(e)
        }
    }
}

/// A JSON number literal as the bits of a numeric field, or `None` for a
/// literal the field cannot hold (which the general path refuses too).
fn store_number(lit: &str, kind: Kind) -> Option<u64> {
    match kind {
        Kind::Int(bits) => parse_int(lit, bits).map(|n| n as u64),
        Kind::Uint(bits) => parse_uint(lit, bits),
        Kind::F64 => lit
            .parse::<f64>()
            .ok()
            .filter(|f| f.is_finite())
            .map(f64::to_bits),
        Kind::F32 => lit
            .parse::<f32>()
            .ok()
            .filter(|f| f.is_finite())
            .map(|f| u64::from(f.to_bits())),
        _ => None,
    }
}

/// The integers a JSON number literal can hold in `bits`; anything not
/// certain (an exponent, a fraction, out of range) is `None`.
pub(crate) fn parse_int(lit: &str, bits: u32) -> Option<i64> {
    let (neg, digits) = match lit.strip_prefix('-') {
        Some(d) => (true, d),
        None => (false, lit),
    };
    let u = parse_uint(digits, 64)?;
    if neg {
        if u > 1 << 63 {
            return None;
        }
        let n = (u as i64).wrapping_neg();
        if bits < 64 && n < -(1i64 << (bits - 1)) {
            return None;
        }
        return Some(n);
    }
    if u >= 1 << 63 {
        return None;
    }
    let n = u as i64;
    if bits < 64 && n > (1i64 << (bits - 1)) - 1 {
        return None;
    }
    Some(n)
}

pub(crate) fn parse_uint(lit: &str, bits: u32) -> Option<u64> {
    if lit.is_empty() || lit.len() > 19 {
        // 19 digits is where u64 stops being certain; std can say.
        let u: u64 = lit.parse().ok()?;
        return (bits == 64 || u < 1 << bits).then_some(u);
    }
    let mut u: u64 = 0;
    for &c in lit.as_bytes() {
        if !is_digit(c) {
            return None; // a fraction or an exponent: not an integer
        }
        u = u * 10 + u64::from(c - b'0');
    }
    if bits < 64 && u > (1 << bits) - 1 {
        return None;
    }
    Some(u)
}

/// Validates the JSON value at `s[i]` and returns the offset just past it,
/// nesting at most [`MAX_FAST_DEPTH`] deep.
pub(crate) fn skip_value(s: &[u8], i: usize, depth: usize) -> Option<usize> {
    if depth > MAX_FAST_DEPTH {
        return None;
    }
    match *s.get(i)? {
        b'"' => Some(scan_string(s, i)?.2),
        b'{' => skip_object(s, i, depth),
        b'[' => skip_array(s, i, depth),
        b't' => s[i..].starts_with(b"true").then_some(i + 4),
        b'f' => s[i..].starts_with(b"false").then_some(i + 5),
        b'n' => s[i..].starts_with(b"null").then_some(i + 4),
        _ => scan_number(s, i),
    }
}

fn skip_object(s: &[u8], i: usize, depth: usize) -> Option<usize> {
    let mut i = skip_space(s, i + 1);
    if s.get(i) == Some(&b'}') {
        return Some(i + 1);
    }
    loop {
        if s.get(i) != Some(&b'"') {
            return None;
        }
        let e = scan_string(s, i)?.2;
        i = skip_space(s, e);
        if s.get(i) != Some(&b':') {
            return None;
        }
        let e = skip_value(s, skip_space(s, i + 1), depth + 1)?;
        i = skip_space(s, e);
        match s.get(i)? {
            b',' => i = skip_space(s, i + 1),
            b'}' => return Some(i + 1),
            _ => return None,
        }
    }
}

fn skip_array(s: &[u8], i: usize, depth: usize) -> Option<usize> {
    let mut i = skip_space(s, i + 1);
    if s.get(i) == Some(&b']') {
        return Some(i + 1);
    }
    loop {
        let e = skip_value(s, i, depth + 1)?;
        i = skip_space(s, e);
        match s.get(i)? {
            b',' => i = skip_space(s, i + 1),
            b']' => return Some(i + 1),
            _ => return None,
        }
    }
}
