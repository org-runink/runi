// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The general path: a JSON validator, a pull parser over validated text,
//! and the [`Decode`] trait that fills a typed destination from it with the
//! rules of Go's `encoding/json`.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::hash::BuildHasher;

/// Why one candidate did not decode into the destination. Decoding moves on
/// to the next candidate; only [`crate::Error`] reaches the caller of
/// [`crate::decode`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// The text is not one valid JSON value.
    Syntax,
    /// A value of the wrong kind or out of range for its destination.
    Type,
    /// An object member the destination has no field for, in strict mode.
    UnknownField,
    /// A custom decoder's own refusal.
    Custom(String),
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DecodeError::Syntax => f.write_str("salvage: invalid JSON"),
            DecodeError::Type => f.write_str("salvage: a value does not fit its destination"),
            DecodeError::UnknownField => f.write_str("salvage: unknown field"),
            DecodeError::Custom(m) => write!(f, "salvage: {m}"),
        }
    }
}

impl std::error::Error for DecodeError {}

/// encoding/json's limit on nesting.
const MAX_DEPTH: usize = 10_000;

/// Steps over the four bytes JSON calls whitespace.
pub(crate) fn skip_space(s: &[u8], mut i: usize) -> usize {
    while i < s.len() && matches!(s[i], b' ' | b'\t' | b'\n' | b'\r') {
        i += 1;
    }
    i
}

pub(crate) fn is_digit(c: u8) -> bool {
    c.is_ascii_digit()
}

pub(crate) fn hex4(s: &[u8]) -> bool {
    s.len() >= 4 && s[..4].iter().all(u8::is_ascii_hexdigit)
}

/// The bytes a string literal cannot simply be stepped over: the closing
/// quote, the escape, and the control characters JSON forbids raw.
static STR_SPECIAL: [bool; 256] = {
    let mut t = [false; 256];
    let mut c = 0;
    while c < 0x20 {
        t[c] = true;
        c += 1;
    }
    t[b'"' as usize] = true;
    t[b'\\' as usize] = true;
    t
};

/// Validates the string literal at `s[i]` and returns the span of its raw
/// contents, the offset just past the closing quote, and whether the
/// contents hold no escape.
pub(crate) fn scan_string(s: &[u8], i: usize) -> Option<(usize, usize, usize, bool)> {
    let mut plain = true;
    let mut j = i + 1;
    loop {
        while j < s.len() && !STR_SPECIAL[usize::from(s[j])] {
            j += 1;
        }
        if j >= s.len() {
            return None;
        }
        match s[j] {
            b'"' => return Some((i + 1, j, j + 1, plain)),
            b'\\' => {
                plain = false;
                j += 1;
                match s.get(j)? {
                    b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => j += 1,
                    b'u' => {
                        if j + 5 > s.len() || !hex4(&s[j + 1..]) {
                            return None;
                        }
                        j += 5;
                    }
                    _ => return None,
                }
            }
            // A raw control character is not allowed in a JSON string.
            _ => return None,
        }
    }
}

/// Validates the JSON number at `s[i]` and returns the offset just past it.
/// The grammar is JSON's: "+1", ".5", "1." and "Inf" are refused.
pub(crate) fn scan_number(s: &[u8], mut i: usize) -> Option<usize> {
    if s.get(i) == Some(&b'-') {
        i += 1;
    }
    match s.get(i) {
        Some(b'0') => i += 1,
        Some(b'1'..=b'9') => {
            while i < s.len() && is_digit(s[i]) {
                i += 1;
            }
        }
        _ => return None,
    }
    if s.get(i) == Some(&b'.') {
        i += 1;
        if !s.get(i).is_some_and(|&c| is_digit(c)) {
            return None;
        }
        while i < s.len() && is_digit(s[i]) {
            i += 1;
        }
    }
    if matches!(s.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(s.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        if !s.get(i).is_some_and(|&c| is_digit(c)) {
            return None;
        }
        while i < s.len() && is_digit(s[i]) {
            i += 1;
        }
    }
    Some(i)
}

fn literal(s: &[u8], i: usize, want: &[u8]) -> Option<usize> {
    s[i..].starts_with(want).then_some(i + want.len())
}

/// Validates the one JSON value starting at `s[i]` (after whitespace) and
/// returns the offset just past it. Iterative, so nesting as deep as
/// encoding/json allows (10 000) costs no stack.
pub(crate) fn value_end(s: &[u8], i: usize) -> Option<usize> {
    let mut stack: Vec<u8> = Vec::new();
    let mut i = i;
    'value: loop {
        i = skip_space(s, i);
        match *s.get(i)? {
            b'{' => {
                i = skip_space(s, i + 1);
                if s.get(i) == Some(&b'}') {
                    i += 1;
                } else {
                    stack.push(b'{');
                    if stack.len() > MAX_DEPTH {
                        return None;
                    }
                    i = member_key(s, i)?;
                    continue 'value;
                }
            }
            b'[' => {
                i = skip_space(s, i + 1);
                if s.get(i) == Some(&b']') {
                    i += 1;
                } else {
                    stack.push(b'[');
                    if stack.len() > MAX_DEPTH {
                        return None;
                    }
                    continue 'value;
                }
            }
            b'"' => i = scan_string(s, i)?.2,
            b't' => i = literal(s, i, b"true")?,
            b'f' => i = literal(s, i, b"false")?,
            b'n' => i = literal(s, i, b"null")?,
            _ => i = scan_number(s, i)?,
        }
        // A value ended; close what it ends, or go on to the next member.
        loop {
            let Some(&top) = stack.last() else {
                return Some(i);
            };
            i = skip_space(s, i);
            match (*s.get(i)?, top) {
                (b',', b'{') => {
                    i = member_key(s, skip_space(s, i + 1))?;
                    continue 'value;
                }
                (b',', _) => {
                    i += 1;
                    continue 'value;
                }
                (b'}', b'{') | (b']', b'[') => {
                    stack.pop();
                    i += 1;
                }
                _ => return None,
            }
        }
    }
}

/// A `"key" :` at `s[i]`; the offset after the colon.
fn member_key(s: &[u8], i: usize) -> Option<usize> {
    if s.get(i) != Some(&b'"') {
        return None;
    }
    let e = skip_space(s, scan_string(s, i)?.2);
    (s.get(e) == Some(&b':')).then_some(e + 1)
}

/// Whether `s` is exactly one JSON value, whitespace around it allowed:
/// Go's `json.Valid`.
pub fn valid(s: &str) -> bool {
    let b = s.as_bytes();
    value_end(b, 0).is_some_and(|e| skip_space(b, e) == b.len())
}

/// The four hex digits at `s[i..]` as a code unit.
fn u4(s: &[u8], i: usize) -> Option<u32> {
    if i + 4 > s.len() || !hex4(&s[i..]) {
        return None;
    }
    std::str::from_utf8(&s[i..i + 4])
        .ok()
        .and_then(|h| u32::from_str_radix(h, 16).ok())
}

/// The contents of a validated string literal, unescaped as encoding/json
/// does: a surrogate pair is one character, and a lone or mismatched
/// surrogate is U+FFFD, after which the next escape is read on its own.
pub(crate) fn unescape(raw: &str) -> Cow<'_, str> {
    let b = raw.as_bytes();
    let Some(first) = b.iter().position(|&c| c == b'\\') else {
        return Cow::Borrowed(raw);
    };
    let mut out = String::with_capacity(raw.len());
    out.push_str(&raw[..first]);
    let mut i = first;
    while i < b.len() {
        if b[i] != b'\\' {
            let next = b[i..]
                .iter()
                .position(|&c| c == b'\\')
                .map_or(b.len(), |k| i + k);
            out.push_str(&raw[i..next]);
            i = next;
            continue;
        }
        let c = b[i + 1];
        i += 2;
        let ch = match c {
            b'"' => '"',
            b'\\' => '\\',
            b'/' => '/',
            b'b' => '\u{8}',
            b'f' => '\u{c}',
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            _ => {
                // 'u', which validation guarantees has four hex digits.
                let r = u4(b, i).unwrap_or(0xFFFD);
                i += 4;
                if (0xD800..0xE000).contains(&r) {
                    let pair = (b.get(i) == Some(&b'\\') && b.get(i + 1) == Some(&b'u'))
                        .then(|| u4(b, i + 2))
                        .flatten();
                    match pair {
                        Some(lo) if r < 0xDC00 && (0xDC00..0xE000).contains(&lo) => {
                            i += 6;
                            char::from_u32(0x10000 + ((r - 0xD800) << 10) + (lo - 0xDC00))
                                .unwrap_or('\u{FFFD}')
                        }
                        _ => '\u{FFFD}',
                    }
                } else {
                    char::from_u32(r).unwrap_or('\u{FFFD}')
                }
            }
        };
        out.push(ch);
    }
    Cow::Owned(out)
}

/// The kind of the next value in a [`Parser`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `null`
    Null,
    /// `true` or `false`
    Bool,
    /// A number.
    Number,
    /// A string.
    String,
    /// An array.
    Array,
    /// An object.
    Object,
}

/// A pull parser over one JSON value that has already been validated, handed
/// to [`Decode::decode`]. Each method reads the next value if it is of the
/// kind asked for and returns [`DecodeError::Type`] otherwise.
#[derive(Debug)]
pub struct Parser<'a> {
    s: &'a str,
    i: usize,
    strict: bool,
}

impl<'a> Parser<'a> {
    pub(crate) fn new(s: &'a str, strict: bool) -> Parser<'a> {
        Parser { s, i: 0, strict }
    }

    fn bytes(&self) -> &'a [u8] {
        self.s.as_bytes()
    }

    fn peek(&mut self) -> Result<u8, DecodeError> {
        self.i = skip_space(self.bytes(), self.i);
        self.bytes().get(self.i).copied().ok_or(DecodeError::Syntax)
    }

    /// Whether unknown object members are refused rather than skipped.
    pub fn strict(&self) -> bool {
        self.strict
    }

    /// The kind of the next value.
    pub fn kind(&mut self) -> Result<Kind, DecodeError> {
        Ok(match self.peek()? {
            b'n' => Kind::Null,
            b't' | b'f' => Kind::Bool,
            b'"' => Kind::String,
            b'[' => Kind::Array,
            b'{' => Kind::Object,
            _ => Kind::Number,
        })
    }

    /// Reads a `null` if that is what is next, and reports whether it was.
    pub fn null(&mut self) -> Result<bool, DecodeError> {
        if self.peek()? == b'n' {
            self.i += 4;
            return Ok(true);
        }
        Ok(false)
    }

    /// Reads a boolean.
    pub fn bool(&mut self) -> Result<bool, DecodeError> {
        match self.peek()? {
            b't' => {
                self.i += 4;
                Ok(true)
            }
            b'f' => {
                self.i += 5;
                Ok(false)
            }
            _ => Err(DecodeError::Type),
        }
    }

    /// Reads a number and returns its literal.
    pub fn number(&mut self) -> Result<&'a str, DecodeError> {
        let c = self.peek()?;
        if c != b'-' && !is_digit(c) {
            return Err(DecodeError::Type);
        }
        let start = self.i;
        self.i = scan_number(self.bytes(), start).ok_or(DecodeError::Syntax)?;
        Ok(&self.s[start..self.i])
    }

    /// Reads a string, unescaped.
    pub fn string(&mut self) -> Result<Cow<'a, str>, DecodeError> {
        if self.peek()? != b'"' {
            return Err(DecodeError::Type);
        }
        let (lo, hi, end, _) = scan_string(self.bytes(), self.i).ok_or(DecodeError::Syntax)?;
        self.i = end;
        let s: &'a str = self.s;
        Ok(unescape(&s[lo..hi]))
    }

    /// Reads an object, calling `member` with each key; `member` must read
    /// (or [`skip`](Parser::skip)) the member's value.
    pub fn object(
        &mut self,
        mut member: impl FnMut(&mut Parser<'a>, &str) -> Result<(), DecodeError>,
    ) -> Result<(), DecodeError> {
        if self.peek()? != b'{' {
            return Err(DecodeError::Type);
        }
        self.i += 1;
        if self.peek()? == b'}' {
            self.i += 1;
            return Ok(());
        }
        loop {
            let key = self.string()?;
            if self.peek()? != b':' {
                return Err(DecodeError::Syntax);
            }
            self.i += 1;
            member(self, &key)?;
            match self.peek()? {
                b',' => self.i += 1,
                b'}' => {
                    self.i += 1;
                    return Ok(());
                }
                _ => return Err(DecodeError::Syntax),
            }
        }
    }

    /// Reads an array, calling `element` with the index of each element;
    /// `element` must read (or skip) it.
    pub fn array(
        &mut self,
        mut element: impl FnMut(&mut Parser<'a>, usize) -> Result<(), DecodeError>,
    ) -> Result<(), DecodeError> {
        if self.peek()? != b'[' {
            return Err(DecodeError::Type);
        }
        self.i += 1;
        if self.peek()? == b']' {
            self.i += 1;
            return Ok(());
        }
        let mut n = 0;
        loop {
            element(self, n)?;
            n += 1;
            match self.peek()? {
                b',' => self.i += 1,
                b']' => {
                    self.i += 1;
                    return Ok(());
                }
                _ => return Err(DecodeError::Syntax),
            }
        }
    }

    /// Steps over the next value, whatever it is.
    pub fn skip(&mut self) -> Result<(), DecodeError> {
        self.peek()?;
        self.i = value_end(self.bytes(), self.i).ok_or(DecodeError::Syntax)?;
        Ok(())
    }

    /// Steps over the next value and returns its exact text.
    pub fn raw(&mut self) -> Result<&'a str, DecodeError> {
        self.peek()?;
        let start = self.i;
        self.skip()?;
        Ok(&self.s[start..self.i])
    }
}

/// A destination [`crate::decode`] can fill: the rules of Go's
/// `encoding/json` for one type.
///
/// Implemented for `String`, `bool`, the integer and float types, `Option`,
/// `Vec`, string-keyed `HashMap` and `BTreeMap`, [`Json`], and every
/// [`Object`]. A type with decoding rules of its own (Go's `UnmarshalJSON`)
/// implements it by hand, reading from the [`Parser`]; such a type is never
/// filled by the fast path. `null` is handed to `decode` like any other
/// value: the scalar impls leave the destination alone on it, the container
/// impls empty it, as encoding/json does.
pub trait Decode {
    /// Reads one value from `p` into `self`.
    fn decode(&mut self, p: &mut Parser<'_>) -> Result<(), DecodeError>;

    /// The schema of an [`Object`], for the fast path. Not for overriding.
    #[doc(hidden)]
    fn as_object(&mut self) -> Option<&mut dyn ObjectDyn> {
        None
    }
}

/// A mutable view of one field of an [`Object`]: the kinds the fast path
/// fills itself, and `Other` for every other [`Decode`] type, which only the
/// general path fills.
pub enum Slot<'a> {
    /// A string field.
    Str(&'a mut String),
    /// A boolean field.
    Bool(&'a mut bool),
    /// An `i8` field.
    I8(&'a mut i8),
    /// An `i16` field.
    I16(&'a mut i16),
    /// An `i32` field.
    I32(&'a mut i32),
    /// An `i64` field (Go's `int`).
    I64(&'a mut i64),
    /// A `u8` field.
    U8(&'a mut u8),
    /// A `u16` field.
    U16(&'a mut u16),
    /// A `u32` field.
    U32(&'a mut u32),
    /// A `u64` field (Go's `uint`).
    U64(&'a mut u64),
    /// An `f32` field.
    F32(&'a mut f32),
    /// An `f64` field.
    F64(&'a mut f64),
    /// Any other field: a list, a map, a nested object, a custom decoder.
    Other(&'a mut dyn Decode),
}

/// A struct destination, described by a field table instead of reflection
/// or a derive: the JSON name of each field in order, and a way to reach
/// field `i`. This is what Go's struct tags say.
///
/// ```
/// use runi_salvage::{Object, Slot};
/// #[derive(Debug, Default, PartialEq)]
/// struct Card { title: String, impact: f64 }
/// impl Object for Card {
///     const FIELDS: &'static [&'static str] = &["title", "impact"];
///     fn field(&mut self, i: usize) -> Slot<'_> {
///         match i {
///             0 => Slot::Str(&mut self.title),
///             _ => Slot::F64(&mut self.impact),
///         }
///     }
/// }
/// let mut c = Card::default();
/// runi_salvage::decode(r#"Sure! {"title":"Reroute","impact":12}"#, &mut c)?;
/// assert_eq!(c, Card { title: "Reroute".into(), impact: 12.0 });
/// # Ok::<(), runi_salvage::Error>(())
/// ```
///
/// Keys match a field's name exactly or, when no name matches exactly,
/// case-insensitively, as in encoding/json. A name listed twice answers to
/// no key at all (encoding/json drops both fields). A field that should
/// answer to no key (Go's `json:"-"`) is simply not listed. The fresh value a
/// decode starts from is `Default::default()`.
pub trait Object: Default {
    /// The JSON name of each field; `field(i)` reaches the field named
    /// `FIELDS[i]`.
    const FIELDS: &'static [&'static str];

    /// Field `i`, for `i < FIELDS.len()`.
    fn field(&mut self, i: usize) -> Slot<'_>;

    /// Whether the fast path may take this type: at most 32 fields, every
    /// name made of ASCII letters, digits, `_`, `-` and `.`, and no name
    /// listed twice. Computed at compile time; not for overriding.
    #[doc(hidden)]
    const FAST: bool = crate::fast::layout_ok(Self::FIELDS);
}

/// The object-safe face of an [`Object`], for the fast path.
#[doc(hidden)]
pub trait ObjectDyn {
    fn fields(&self) -> &'static [&'static str];
    fn fast_ok(&self) -> bool;
    fn slot(&mut self, i: usize) -> Slot<'_>;
    fn reset(&mut self);
}

impl<T: Object> ObjectDyn for T {
    fn fields(&self) -> &'static [&'static str] {
        T::FIELDS
    }
    fn fast_ok(&self) -> bool {
        T::FAST
    }
    fn slot(&mut self, i: usize) -> Slot<'_> {
        self.field(i)
    }
    fn reset(&mut self) {
        *self = T::default();
    }
}

/// bytes.EqualFold for the names a key is compared with: ASCII without
/// regard to case, other characters by their simple lowercase and uppercase
/// mappings.
pub(crate) fn eq_fold(a: &str, b: &str) -> bool {
    if a.is_ascii() && b.is_ascii() {
        return a.eq_ignore_ascii_case(b);
    }
    let mut x = a.chars();
    let mut y = b.chars();
    loop {
        match (x.next(), y.next()) {
            (None, None) => return true,
            (Some(c), Some(d)) => {
                let fold = |c: char| {
                    let mut l = c.to_lowercase();
                    match (l.next(), l.next()) {
                        (Some(l), None) => l,
                        _ => c,
                    }
                };
                if c != d && fold(c) != fold(d) {
                    return false;
                }
            }
            _ => return false,
        }
    }
}

/// The field a key names under encoding/json's rules: an exact match, else
/// the first case-insensitive one, among the names listed once.
pub(crate) fn find_field(fields: &[&str], key: &str) -> Option<usize> {
    let once = |i: usize| fields.iter().filter(|&&n| n == fields[i]).count() == 1;
    (0..fields.len())
        .find(|&i| fields[i] == key && once(i))
        .or_else(|| (0..fields.len()).find(|&i| eq_fold(fields[i], key) && once(i)))
}

fn decode_slot(slot: Slot<'_>, p: &mut Parser<'_>) -> Result<(), DecodeError> {
    match slot {
        Slot::Str(v) => v.decode(p),
        Slot::Bool(v) => v.decode(p),
        Slot::I8(v) => v.decode(p),
        Slot::I16(v) => v.decode(p),
        Slot::I32(v) => v.decode(p),
        Slot::I64(v) => v.decode(p),
        Slot::U8(v) => v.decode(p),
        Slot::U16(v) => v.decode(p),
        Slot::U32(v) => v.decode(p),
        Slot::U64(v) => v.decode(p),
        Slot::F32(v) => v.decode(p),
        Slot::F64(v) => v.decode(p),
        Slot::Other(v) => v.decode(p),
    }
}

impl<T: Object> Decode for T {
    fn decode(&mut self, p: &mut Parser<'_>) -> Result<(), DecodeError> {
        // null into a struct changes nothing.
        if p.null()? {
            return Ok(());
        }
        p.object(|p, key| match find_field(T::FIELDS, key) {
            Some(i) => decode_slot(self.field(i), p),
            None if p.strict() => Err(DecodeError::UnknownField),
            None => p.skip(),
        })
    }

    fn as_object(&mut self) -> Option<&mut dyn ObjectDyn> {
        Some(self)
    }
}

impl Decode for String {
    fn decode(&mut self, p: &mut Parser<'_>) -> Result<(), DecodeError> {
        if p.null()? {
            return Ok(());
        }
        *self = p.string()?.into_owned();
        Ok(())
    }
}

impl Decode for bool {
    fn decode(&mut self, p: &mut Parser<'_>) -> Result<(), DecodeError> {
        if p.null()? {
            return Ok(());
        }
        *self = p.bool()?;
        Ok(())
    }
}

macro_rules! decode_int {
    ($($t:ty, $wide:ty);*) => {$(
        impl Decode for $t {
            fn decode(&mut self, p: &mut Parser<'_>) -> Result<(), DecodeError> {
                if p.null()? {
                    return Ok(());
                }
                // strconv.Parse{Int,Uint}(lit, 10, 64), then the width check.
                let n: $wide = p.number()?.parse().map_err(|_| DecodeError::Type)?;
                *self = <$t>::try_from(n).map_err(|_| DecodeError::Type)?;
                Ok(())
            }
        }
    )*};
}

decode_int!(i8, i64; i16, i64; i32, i64; i64, i64; isize, i64; u8, u64; u16, u64; u32, u64; u64, u64; usize, u64);

macro_rules! decode_float {
    ($($t:ty);*) => {$(
        impl Decode for $t {
            fn decode(&mut self, p: &mut Parser<'_>) -> Result<(), DecodeError> {
                if p.null()? {
                    return Ok(());
                }
                // strconv.ParseFloat(lit, bits): correctly rounded to the
                // width, and out of range is an error.
                let f: $t = p.number()?.parse().map_err(|_| DecodeError::Type)?;
                if f.is_infinite() {
                    return Err(DecodeError::Type);
                }
                *self = f;
                Ok(())
            }
        }
    )*};
}

decode_float!(f32; f64);

/// Go's pointer: `null` is `None`; anything else fills the value, made from
/// `Default` when there was none.
impl<T: Decode + Default> Decode for Option<T> {
    fn decode(&mut self, p: &mut Parser<'_>) -> Result<(), DecodeError> {
        if p.null()? {
            *self = None;
            return Ok(());
        }
        self.get_or_insert_with(T::default).decode(p)
    }
}

/// Go's slice: `null` empties it; an array fills it element by element,
/// decoding into the elements already there and appending the rest.
impl<T: Decode + Default> Decode for Vec<T> {
    fn decode(&mut self, p: &mut Parser<'_>) -> Result<(), DecodeError> {
        if p.null()? {
            self.clear();
            return Ok(());
        }
        let mut n = 0;
        p.array(|p, i| {
            if i == self.len() {
                self.push(T::default());
            }
            n = i + 1;
            self[i].decode(p)
        })?;
        self.truncate(n);
        Ok(())
    }
}

fn decode_members<T: Decode + Default>(
    p: &mut Parser<'_>,
    mut insert: impl FnMut(String, T),
) -> Result<(), DecodeError> {
    p.object(|p, key| {
        let mut v = T::default();
        v.decode(p)?;
        insert(key.to_owned(), v);
        Ok(())
    })
}

/// Go's map: `null` empties it; an object adds its members, each value
/// decoded into a fresh element.
impl<T: Decode + Default> Decode for BTreeMap<String, T> {
    fn decode(&mut self, p: &mut Parser<'_>) -> Result<(), DecodeError> {
        if p.null()? {
            self.clear();
            return Ok(());
        }
        decode_members(p, |k, v| {
            self.insert(k, v);
        })
    }
}

/// As the `BTreeMap` impl.
impl<T: Decode + Default, S: BuildHasher> Decode for HashMap<String, T, S> {
    fn decode(&mut self, p: &mut Parser<'_>) -> Result<(), DecodeError> {
        if p.null()? {
            self.clear();
            return Ok(());
        }
        decode_members(p, |k, v| {
            self.insert(k, v);
        })
    }
}

/// Any JSON value, as Go decodes into `any`: numbers are `f64`, objects keep
/// one value per key (the last) in key order.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Json {
    /// `null`, and the default.
    #[default]
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// A number.
    Number(f64),
    /// A string.
    String(String),
    /// An array.
    Array(Vec<Json>),
    /// An object.
    Object(BTreeMap<String, Json>),
}

enum Frame {
    Arr(Vec<Json>),
    Obj(BTreeMap<String, Json>, String),
}

impl Decode for Json {
    /// Built iteratively, so any nesting encoding/json accepts costs no
    /// stack.
    fn decode(&mut self, p: &mut Parser<'_>) -> Result<(), DecodeError> {
        let mut stack: Vec<Frame> = Vec::new();
        'value: loop {
            let mut v = match p.kind()? {
                Kind::Null => {
                    p.null()?;
                    Json::Null
                }
                Kind::Bool => Json::Bool(p.bool()?),
                Kind::Number => {
                    let f: f64 = p.number()?.parse().map_err(|_| DecodeError::Type)?;
                    if f.is_infinite() {
                        return Err(DecodeError::Type);
                    }
                    Json::Number(f)
                }
                Kind::String => Json::String(p.string()?.into_owned()),
                Kind::Array => {
                    p.i += 1;
                    if p.peek()? == b']' {
                        p.i += 1;
                        Json::Array(Vec::new())
                    } else {
                        stack.push(Frame::Arr(Vec::new()));
                        continue 'value;
                    }
                }
                Kind::Object => {
                    p.i += 1;
                    if p.peek()? == b'}' {
                        p.i += 1;
                        Json::Object(BTreeMap::new())
                    } else {
                        let k = p.json_key()?;
                        stack.push(Frame::Obj(BTreeMap::new(), k));
                        continue 'value;
                    }
                }
            };
            loop {
                match stack.last_mut() {
                    None => {
                        *self = v;
                        return Ok(());
                    }
                    Some(Frame::Arr(a)) => {
                        a.push(v);
                        match p.peek()? {
                            b',' => {
                                p.i += 1;
                                continue 'value;
                            }
                            b']' => p.i += 1,
                            _ => return Err(DecodeError::Syntax),
                        }
                    }
                    Some(Frame::Obj(m, k)) => {
                        m.insert(std::mem::take(k), v);
                        match p.peek()? {
                            b',' => {
                                p.i += 1;
                                *k = p.json_key()?;
                                continue 'value;
                            }
                            b'}' => p.i += 1,
                            _ => return Err(DecodeError::Syntax),
                        }
                    }
                }
                v = match stack.pop() {
                    Some(Frame::Arr(a)) => Json::Array(a),
                    Some(Frame::Obj(m, _)) => Json::Object(m),
                    None => return Err(DecodeError::Syntax),
                };
            }
        }
    }
}

impl Parser<'_> {
    /// A member key and its colon.
    fn json_key(&mut self) -> Result<String, DecodeError> {
        let k = self.string()?.into_owned();
        if self.peek()? != b':' {
            return Err(DecodeError::Syntax);
        }
        self.i += 1;
        Ok(k)
    }
}

impl Json {
    /// The value as JSON text: object keys in order, numbers in Rust's
    /// shortest round-trip form.
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        self.write(&mut out);
        out
    }

    fn write(&self, out: &mut String) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Json::Number(f) => {
                use std::fmt::Write;
                let _ = write!(out, "{f}");
            }
            Json::String(s) => write_string(out, s),
            Json::Array(a) => {
                out.push('[');
                for (i, v) in a.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    v.write(out);
                }
                out.push(']');
            }
            Json::Object(m) => {
                out.push('{');
                for (i, (k, v)) in m.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_string(out, k);
                    out.push(':');
                    v.write(out);
                }
                out.push('}');
            }
        }
    }
}

fn write_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// The span of the only element of the array `s`, when `s` is a valid array
/// of exactly one element.
pub(crate) fn single_element(s: &str) -> Option<&str> {
    if !s.starts_with('[') || !valid(s) {
        return None;
    }
    let mut p = Parser::new(s, false);
    let mut first: Option<&str> = None;
    let mut n = 0;
    p.array(|p, _| {
        n += 1;
        let r = p.raw()?;
        first.get_or_insert(r);
        Ok(())
    })
    .ok()?;
    if n == 1 { first } else { None }
}
