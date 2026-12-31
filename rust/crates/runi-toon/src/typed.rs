// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Typed encode and decode: what Go's reflect walk (reflect.go) does, as two
//! traits. [`ToToon`] turns a value into a [`Value`]; [`FromToon`] merges a
//! parsed [`Value`] into an existing value with encoding/json's rules -- a
//! missing key leaves a field as it was, null leaves a non-nullable field as it
//! was, a value of the wrong type is skipped and the first such mismatch is
//! the error, maps and slices are filled the way json fills them.
//!
//! Structs get both through [`toon_struct!`](crate::toon_struct), whose field
//! tags follow encoding/json's: `json "name,omitempty"`, `json "-"`, and a
//! `toon` tag consulted only when there is no `json` tag at all.
//!
//! A [`Cx`] made for [`crate::decode_toongo`] switches every impl to toon-go's
//! assignment rules instead (codec/unmarshal.go): exact names, null refused
//! where Go has no nil, the first misfit ends the decode.

use std::collections::{BTreeMap, HashMap};
use std::hash::{BuildHasher, Hash};
use std::sync::Arc;

use crate::num::{is_json_number, json_text, parse_float, parse_float32_decimal};
use crate::value::{Bytes, Number, base64_decode, base64_encode};
use crate::{Error, Key, Map, TypeError, Value};

/// Converts a value to the generic tree the writer works on.
pub trait ToToon {
    /// The value as a tree, or why it cannot be one (a NaN or infinity in a
    /// typed float, which encoding/json refuses and so does this).
    fn to_toon(&self) -> Result<Value, Error>;

    /// encoding/json's "empty", for `omitempty`.
    fn is_empty_toon(&self) -> bool {
        false
    }

    /// The tree itself, when the value already is one, so encoding a [`Value`]
    /// does not copy it.
    #[doc(hidden)]
    fn as_toon_value(&self) -> Option<&Value> {
        None
    }
}

/// Fills a value from a parsed tree, with encoding/json's merge rules.
pub trait FromToon {
    /// True only for [`Value`]: decoding into it, or into a list or a
    /// string-keyed map of it, is the generic case Go fills straight from the
    /// parse.
    #[doc(hidden)]
    const IS_VALUE: bool = false;
    /// Whether the destination is generic (see `IS_VALUE`).
    #[doc(hidden)]
    const GENERIC: bool = Self::IS_VALUE;

    /// Merges v into self. A mismatch is recorded in cx (the first one wins)
    /// and the value is left as it was; decoding carries on with the rest, as
    /// json.Unmarshal does.
    fn merge_toon(&mut self, v: Value, cx: &mut Cx);
}

/// The state of one decode: the first error, and whether the destination is
/// generic.
#[derive(Debug, Default)]
pub struct Cx {
    err: Option<Error>,
    pub(crate) generic: bool,
    /// toon-go's Unmarshal rules instead of encoding/json's (see
    /// [`crate::decode_toongo`]).
    toongo: bool,
}

impl Cx {
    pub(crate) fn new(generic: bool) -> Cx {
        Cx {
            err: None,
            generic,
            toongo: false,
        }
    }

    pub(crate) fn new_toongo() -> Cx {
        Cx {
            err: None,
            generic: false,
            toongo: true,
        }
    }

    /// Whether this decode follows toon-go's assignment rules: names matched
    /// exactly, null refused where Go has no nil, the first mismatch stops the
    /// decode. Implementations of [`FromToon`] outside this crate branch on it.
    pub fn is_toongo(&self) -> bool {
        self.toongo
    }

    /// Records toon-go's text for a value that does not fit (`msg` starts with
    /// "toon: "); the path is prefixed as the decode unwinds.
    pub fn refuse(&mut self, msg: String) {
        if self.err.is_none() {
            self.err = Some(Error::Assign(msg));
        }
    }

    pub(crate) fn finish(self) -> Result<(), Error> {
        self.err.map_or(Ok(()), Err)
    }

    /// Records that `got` cannot be stored in a value of type `ty`.
    pub fn mismatch(&mut self, got: &Value, ty: &'static str) {
        if self.err.is_none() {
            self.err = Some(Error::Type(TypeError {
                got: got.kind(),
                path: String::new(),
                ty,
            }));
        }
    }

    /// Records an error of a type's own, such as a custom type refusing text.
    pub fn fail(&mut self, e: Error) {
        if self.err.is_none() {
            self.err = Some(e);
        }
    }

    /// Whether an error has been recorded.
    pub fn failed(&self) -> bool {
        self.err.is_some()
    }

    /// Runs f for the member named seg, so that an error it records says where.
    pub fn at(&mut self, seg: &str, f: impl FnOnce(&mut Cx)) {
        let had = self.err.is_some();
        f(self);
        if had {
            return;
        }
        match &mut self.err {
            Some(Error::Type(t)) => {
                t.path = if t.path.is_empty() {
                    seg.to_string()
                } else {
                    format!("{seg}.{}", t.path)
                };
            }
            // toon-go wraps each level: "sub: title: toon: ...".
            Some(Error::Assign(m)) => *m = format!("{seg}: {m}"),
            _ => {}
        }
    }

    /// Runs f for element i of a list; the index is only formatted when f
    /// records the first error.
    pub fn at_index(&mut self, i: usize, f: impl FnOnce(&mut Cx)) {
        let had = self.err.is_some();
        f(self);
        if had {
            return;
        }
        match &mut self.err {
            Some(Error::Type(t)) => {
                t.path = if t.path.is_empty() {
                    i.to_string()
                } else {
                    format!("{i}.{}", t.path)
                };
            }
            Some(Error::Assign(m)) => *m = format!("index {i}: {m}"),
            _ => {}
        }
    }

    fn non_finite(&mut self, f: f64) {
        self.fail(Error::Unsupported(crate::num::non_finite_text(f).into()));
    }
}

// ---- toon-go's assignment (codec/unmarshal.go assignValue) ---------------

/// The Go type toon-go's Decode gives a value, as `%T` prints it.
fn go_type(v: &Value) -> &'static str {
    match v {
        Value::Null => "<nil>",
        Value::Bool(_) => "bool",
        Value::Int(_) | Value::Uint(_) | Value::Float(_) | Value::Float32(_) | Value::Number(_) => {
            "float64"
        }
        Value::String(_) => "string",
        Value::Array(_) => "[]interface {}",
        Value::Object(_) => "map[string]interface {}",
    }
}

/// The float64 toon-go's Decode holds for a number (every number is one).
fn go_float(v: &Value) -> Option<f64> {
    match v {
        Value::Int(n) => Some(*n as f64),
        Value::Uint(n) => Some(*n as f64),
        Value::Float(f) => Some(*f),
        Value::Float32(f) => Some(f64::from(*f)),
        Value::Number(s) => parse_float(s),
        _ => None,
    }
}

/// Go's `%v` of a float64: the shortest digits, in exponent form when the
/// exponent is below -4 or at least 21.
pub(crate) fn go_v_float(f: f64) -> String {
    if f.is_nan() {
        return "NaN".into();
    }
    if f.is_infinite() {
        return if f > 0.0 {
            "+Inf".into()
        } else {
            "-Inf".into()
        };
    }
    if f == 0.0 {
        return if f.is_sign_negative() {
            "-0".into()
        } else {
            "0".into()
        };
    }
    let e = format!("{f:e}");
    let (mant, exp) = e.split_once('e').unwrap_or((e.as_str(), "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let neg = mant.starts_with('-');
    let digits: String = mant.chars().filter(char::is_ascii_digit).collect();
    let sign = if neg { "-" } else { "" };
    if !(-4..21).contains(&exp) {
        let (first, rest) = digits.split_at(1);
        let frac = if rest.is_empty() {
            String::new()
        } else {
            format!(".{rest}")
        };
        let esign = if exp < 0 { '-' } else { '+' };
        return format!("{sign}{first}{frac}e{esign}{:02}", exp.unsigned_abs());
    }
    if exp < 0 {
        let zeros = "0".repeat((-exp - 1) as usize);
        return format!("{sign}0.{zeros}{digits}");
    }
    let point = exp as usize + 1;
    if digits.len() <= point {
        let zeros = "0".repeat(point - digits.len());
        format!("{sign}{digits}{zeros}")
    } else {
        format!("{sign}{}.{}", &digits[..point], &digits[point..])
    }
}

/// toon-go's integer rule: a whole float64 that fits the destination, else
/// its error.
fn go_int(v: &Value, cx: &mut Cx, ty: &'static str, min: f64, max: f64) -> Option<f64> {
    let Some(num) = go_float(v) else {
        cx.refuse(format!("toon: cannot assign {} to int", go_type(v)));
        return None;
    };
    if num.trunc() != num {
        cx.refuse(format!(
            "toon: cannot assign non-integer {} to {ty}",
            go_v_float(num)
        ));
        return None;
    }
    if num < min || num > max {
        cx.refuse(format!("toon: integer {} overflows {ty}", go_v_float(num)));
        return None;
    }
    Some(num)
}

fn go_uint(v: &Value, cx: &mut Cx, ty: &'static str, max: f64) -> Option<f64> {
    let Some(num) = go_float(v) else {
        cx.refuse(format!("toon: cannot assign {} to uint", go_type(v)));
        return None;
    };
    if num.trunc() != num {
        cx.refuse(format!(
            "toon: cannot assign non-integer {} to {ty}",
            go_v_float(num)
        ));
        return None;
    }
    if num < 0.0 {
        cx.refuse(format!(
            "toon: cannot assign negative {} to {ty}",
            go_v_float(num)
        ));
        return None;
    }
    if num > max {
        cx.refuse(format!("toon: integer {} overflows {ty}", go_v_float(num)));
        return None;
    }
    Some(num)
}

// ---- scalars -------------------------------------------------------------

impl ToToon for bool {
    fn to_toon(&self) -> Result<Value, Error> {
        Ok(Value::Bool(*self))
    }
    fn is_empty_toon(&self) -> bool {
        !*self
    }
}

impl FromToon for bool {
    fn merge_toon(&mut self, v: Value, cx: &mut Cx) {
        if cx.toongo {
            return match v {
                Value::Bool(b) => *self = b,
                other => cx.refuse(format!("toon: cannot assign {} to bool", go_type(&other))),
            };
        }
        match v {
            Value::Bool(b) => *self = b,
            Value::Null => {}
            other => cx.mismatch(&other, "bool"),
        }
    }
}

impl ToToon for str {
    fn to_toon(&self) -> Result<Value, Error> {
        Ok(Value::String(self.to_string()))
    }
    fn is_empty_toon(&self) -> bool {
        self.is_empty()
    }
}

impl ToToon for String {
    fn to_toon(&self) -> Result<Value, Error> {
        Ok(Value::String(self.clone()))
    }
    fn is_empty_toon(&self) -> bool {
        self.is_empty()
    }
}

impl FromToon for String {
    fn merge_toon(&mut self, v: Value, cx: &mut Cx) {
        if cx.toongo {
            return match v {
                Value::String(s) => *self = s,
                other => cx.refuse(format!("toon: cannot assign {} to string", go_type(&other))),
            };
        }
        match v {
            Value::String(s) => *self = s,
            Value::Null => {}
            other => cx.mismatch(&other, "string"),
        }
    }
}

/// The digits a number would have in JSON, which is what json.Unmarshal
/// parses into an integer destination.
fn number_text(v: &Value) -> Option<String> {
    match v {
        Value::Int(n) => Some(n.to_string()),
        Value::Uint(n) => Some(n.to_string()),
        Value::Float(f) => Some(json_text(*f)),
        Value::Float32(f) => Some(json_text(f64::from(*f))),
        Value::Number(s) => Some(s.clone()),
        _ => None,
    }
}

/// The Go type name of a Rust integer, as toon-go's errors print the
/// destination (`isize`/`usize` are Go's `int`/`uint`).
macro_rules! go_name {
    (i8) => {
        "int8"
    };
    (i16) => {
        "int16"
    };
    (i32) => {
        "int32"
    };
    (i64) => {
        "int64"
    };
    (isize) => {
        "int"
    };
    (u8) => {
        "uint8"
    };
    (u16) => {
        "uint16"
    };
    (u32) => {
        "uint32"
    };
    (u64) => {
        "uint64"
    };
    (usize) => {
        "uint"
    };
}

macro_rules! signed {
    ($($t:ident),*) => {$(
        impl ToToon for $t {
            fn to_toon(&self) -> Result<Value, Error> {
                Ok(Value::Int(i64::from(*self)))
            }
            fn is_empty_toon(&self) -> bool {
                *self == 0
            }
        }
        impl FromToon for $t {
            fn merge_toon(&mut self, v: Value, cx: &mut Cx) {
                if cx.toongo {
                    if let Some(num) = go_int(&v, cx, go_name!($t), <$t>::MIN as f64, <$t>::MAX as f64) {
                        *self = num as $t;
                    }
                    return;
                }
                if let Value::Int(n) = v {
                    match <$t>::try_from(n) {
                        Ok(x) => *self = x,
                        Err(_) => cx.mismatch(&v, stringify!($t)),
                    }
                    return;
                }
                if let Value::Float(f) = v
                    && !f.is_finite()
                {
                    return cx.non_finite(f);
                }
                match number_text(&v) {
                    // A fraction or an exponent: json refuses it.
                    Some(t) => match t.parse::<i64>().ok().and_then(|n| <$t>::try_from(n).ok()) {
                        Some(x) => *self = x,
                        None => cx.mismatch(&v, stringify!($t)),
                    },
                    None if v == Value::Null => {}
                    None => cx.mismatch(&v, stringify!($t)),
                }
            }
        }
    )*};
}
signed!(i8, i16, i32, i64);

macro_rules! unsigned {
    ($($t:ident),*) => {$(
        impl ToToon for $t {
            fn to_toon(&self) -> Result<Value, Error> {
                Ok(Value::Uint(u64::from(*self)))
            }
            fn is_empty_toon(&self) -> bool {
                *self == 0
            }
        }
        impl FromToon for $t {
            fn merge_toon(&mut self, v: Value, cx: &mut Cx) {
                if cx.toongo {
                    if let Some(num) = go_uint(&v, cx, go_name!($t), <$t>::MAX as f64) {
                        *self = num as $t;
                    }
                    return;
                }
                if let Value::Float(f) = v
                    && !f.is_finite()
                {
                    return cx.non_finite(f);
                }
                match number_text(&v) {
                    Some(t) => match t.parse::<u64>().ok().and_then(|n| <$t>::try_from(n).ok()) {
                        // "+1" is not a JSON number; neither route sees one, as
                        // the parser and the formatter never write a sign.
                        Some(x) if !t.starts_with('+') => *self = x,
                        _ => cx.mismatch(&v, stringify!($t)),
                    },
                    None if v == Value::Null => {}
                    None => cx.mismatch(&v, stringify!($t)),
                }
            }
        }
    )*};
}
unsigned!(u8, u16, u32, u64);

impl ToToon for isize {
    fn to_toon(&self) -> Result<Value, Error> {
        Ok(Value::Int(*self as i64))
    }
    fn is_empty_toon(&self) -> bool {
        *self == 0
    }
}

impl FromToon for isize {
    fn merge_toon(&mut self, v: Value, cx: &mut Cx) {
        if cx.toongo {
            if let Some(num) = go_int(&v, cx, "int", isize::MIN as f64, isize::MAX as f64) {
                *self = num as isize;
            }
            return;
        }
        let mut n = *self as i64;
        let before = cx.failed();
        n.merge_toon(v, cx);
        if cx.failed() == before {
            *self = n as isize;
        }
    }
}

impl ToToon for usize {
    fn to_toon(&self) -> Result<Value, Error> {
        Ok(Value::Uint(*self as u64))
    }
    fn is_empty_toon(&self) -> bool {
        *self == 0
    }
}

impl FromToon for usize {
    fn merge_toon(&mut self, v: Value, cx: &mut Cx) {
        if cx.toongo {
            if let Some(num) = go_uint(&v, cx, "uint", usize::MAX as f64) {
                *self = num as usize;
            }
            return;
        }
        let mut n = *self as u64;
        let before = cx.failed();
        n.merge_toon(v, cx);
        if cx.failed() == before {
            match usize::try_from(n) {
                Ok(x) => *self = x,
                Err(_) => cx.mismatch(&Value::Uint(n), "usize"),
            }
        }
    }
}

/// Every int64 within this converts to float64 with no rounding at all.
const EXACT_IN_FLOAT64: i64 = 1 << 53;

impl ToToon for f64 {
    fn to_toon(&self) -> Result<Value, Error> {
        if !self.is_finite() {
            // json refuses these, and so does a typed encode.
            return Err(Error::Unsupported(
                crate::num::non_finite_text(*self).into(),
            ));
        }
        Ok(Value::Float(*self))
    }
    fn is_empty_toon(&self) -> bool {
        *self == 0.0
    }
}

impl FromToon for f64 {
    fn merge_toon(&mut self, v: Value, cx: &mut Cx) {
        if cx.toongo {
            return match go_float(&v) {
                Some(f) => *self = f,
                None => cx.refuse(format!("toon: cannot assign {} to float", go_type(&v))),
            };
        }
        match v {
            Value::Int(n) if (-EXACT_IN_FLOAT64..=EXACT_IN_FLOAT64).contains(&n) => {
                *self = n as f64
            }
            // Beyond 2^53 the conversion could round twice, so the digits are
            // parsed instead, as json does.
            Value::Int(n) => *self = parse_float(&n.to_string()).unwrap_or(n as f64),
            Value::Uint(n) => *self = parse_float(&n.to_string()).unwrap_or(n as f64),
            Value::Float(f) if f.is_finite() => *self = f,
            Value::Float(f) => cx.non_finite(f),
            Value::Float32(f) => *self = f64::from(f),
            Value::Number(ref s) => match parse_float(s) {
                Some(f) => *self = f,
                None => cx.mismatch(&v, "float64"),
            },
            Value::Null => {}
            other => cx.mismatch(&other, "float64"),
        }
    }
}

impl ToToon for f32 {
    fn to_toon(&self) -> Result<Value, Error> {
        if !self.is_finite() {
            return Err(Error::Unsupported(
                crate::num::non_finite_text(f64::from(*self)).into(),
            ));
        }
        Ok(Value::Float32(*self))
    }
    fn is_empty_toon(&self) -> bool {
        *self == 0.0
    }
}

impl FromToon for f32 {
    fn merge_toon(&mut self, v: Value, cx: &mut Cx) {
        if cx.toongo {
            // reflect's SetFloat on a float32 rounds the float64.
            return match go_float(&v) {
                Some(f) => *self = f as f32,
                None => cx.refuse(format!("toon: cannot assign {} to float", go_type(&v))),
            };
        }
        match v {
            // Exact in float64, so converting rounds once, as parsing the
            // digits would.
            Value::Int(n) if (-EXACT_IN_FLOAT64..=EXACT_IN_FLOAT64).contains(&n) => {
                *self = n as f64 as f32;
            }
            Value::Int(n) => match parse_float32_decimal(&n.to_string()) {
                Some(f) => *self = f,
                None => cx.mismatch(&v, "float32"),
            },
            Value::Float(f) if !f.is_finite() => cx.non_finite(f),
            // Rounding the float64 to float32 can differ from parsing the
            // decimal text straight to float32, and json parses the text. A
            // value beyond float32's range fails to parse: json's overflow.
            Value::Float(_) | Value::Uint(_) | Value::Number(_) | Value::Float32(_) => {
                match number_text(&v).and_then(|t| parse_float32_decimal(&t)) {
                    Some(f) => *self = f,
                    None => cx.mismatch(&v, "float32"),
                }
            }
            Value::Null => {}
            other => cx.mismatch(&other, "float32"),
        }
    }
}

impl ToToon for Number {
    fn to_toon(&self) -> Result<Value, Error> {
        Ok(Value::Number(self.0.clone()))
    }
    fn is_empty_toon(&self) -> bool {
        self.0.is_empty()
    }
}

impl FromToon for Number {
    fn merge_toon(&mut self, v: Value, cx: &mut Cx) {
        if cx.toongo {
            // json.Number is a string kind to reflect: only text fits.
            return match v {
                Value::String(s) => self.0 = s,
                other => cx.refuse(format!("toon: cannot assign {} to string", go_type(&other))),
            };
        }
        match v {
            Value::Float(f) if !f.is_finite() => cx.non_finite(f),
            Value::String(s) if is_json_number(&s) => self.0 = s,
            Value::Null => {}
            ref other => match number_text(other) {
                Some(t) => self.0 = t,
                None => cx.mismatch(other, "Number"),
            },
        }
    }
}

impl ToToon for Bytes {
    fn to_toon(&self) -> Result<Value, Error> {
        Ok(Value::String(base64_encode(&self.0)))
    }
    fn is_empty_toon(&self) -> bool {
        self.0.is_empty()
    }
}

impl FromToon for Bytes {
    fn merge_toon(&mut self, v: Value, cx: &mut Cx) {
        if cx.toongo {
            // toon-go's []byte: the string's own bytes (no base64), nil empties
            // it, anything else goes through the slice rule.
            return match v {
                Value::String(s) => self.0 = s.into_bytes(),
                Value::Null => self.0.clear(),
                other => self.0.merge_toon(other, cx),
            };
        }
        match v {
            Value::String(s) => match base64_decode(&s) {
                Some(b) => self.0 = b,
                None => cx.fail(Error::Encode("illegal base64 data".into())),
            },
            Value::Null => self.0.clear(),
            // json decodes an array of numbers into a []byte as well.
            Value::Array(_) => self.0.merge_toon(v, cx),
            other => cx.mismatch(&other, "[]byte"),
        }
    }
}

// ---- the tree itself -----------------------------------------------------

impl ToToon for Value {
    fn to_toon(&self) -> Result<Value, Error> {
        Ok(self.clone())
    }
    fn is_empty_toon(&self) -> bool {
        // An `any` is empty only when it holds nothing.
        *self == Value::Null
    }
    fn as_toon_value(&self) -> Option<&Value> {
        Some(self)
    }
}

impl FromToon for Value {
    const IS_VALUE: bool = true;

    /// encoding/json's `any`: the value replaces whatever was there, with
    /// every number as a float64. A NaN or infinity cannot travel through
    /// json, so a typed destination refuses it; a generic one keeps it.
    fn merge_toon(&mut self, mut v: Value, cx: &mut Cx) {
        if cx.toongo {
            // An `any` takes the decoded value as it is: numbers are float64.
            v.make_json_generic();
            *self = v;
            return;
        }
        if !cx.generic {
            if v.has_non_finite() {
                return cx.fail(Error::Unsupported("NaN or infinity".into()));
            }
            v.make_json_generic();
        }
        *self = v;
    }
}

// ---- containers ----------------------------------------------------------

impl<T: ToToon + ?Sized> ToToon for &T {
    fn to_toon(&self) -> Result<Value, Error> {
        (**self).to_toon()
    }
    fn is_empty_toon(&self) -> bool {
        (**self).is_empty_toon()
    }
    fn as_toon_value(&self) -> Option<&Value> {
        (**self).as_toon_value()
    }
}

impl<T: ToToon + ?Sized> ToToon for Box<T> {
    fn to_toon(&self) -> Result<Value, Error> {
        (**self).to_toon()
    }
    fn is_empty_toon(&self) -> bool {
        (**self).is_empty_toon()
    }
    fn as_toon_value(&self) -> Option<&Value> {
        (**self).as_toon_value()
    }
}

impl<T: FromToon> FromToon for Box<T> {
    fn merge_toon(&mut self, v: Value, cx: &mut Cx) {
        (**self).merge_toon(v, cx);
    }
}

/// None is null, as a nil pointer is.
impl<T: ToToon> ToToon for Option<T> {
    fn to_toon(&self) -> Result<Value, Error> {
        match self {
            Some(t) => t.to_toon(),
            None => Ok(Value::Null),
        }
    }
    fn is_empty_toon(&self) -> bool {
        self.is_none()
    }
}

/// null sets None; anything else fills the value held, or a new default one.
impl<T: FromToon + Default> FromToon for Option<T> {
    fn merge_toon(&mut self, v: Value, cx: &mut Cx) {
        if v == Value::Null {
            *self = None;
            return;
        }
        self.get_or_insert_with(T::default).merge_toon(v, cx);
    }
}

fn list_to_toon<T: ToToon>(items: &[T]) -> Result<Value, Error> {
    items
        .iter()
        .map(ToToon::to_toon)
        .collect::<Result<Vec<_>, _>>()
        .map(Value::Array)
}

impl<T: ToToon> ToToon for [T] {
    fn to_toon(&self) -> Result<Value, Error> {
        list_to_toon(self)
    }
    fn is_empty_toon(&self) -> bool {
        self.is_empty()
    }
}

impl<T: ToToon> ToToon for Vec<T> {
    fn to_toon(&self) -> Result<Value, Error> {
        list_to_toon(self)
    }
    fn is_empty_toon(&self) -> bool {
        self.is_empty()
    }
}

/// json's slice rules: decode into the elements already there, then fresh
/// defaults, then cut to the length of the array. null empties it.
impl<T: FromToon + Default> FromToon for Vec<T> {
    const GENERIC: bool = T::IS_VALUE;

    fn merge_toon(&mut self, v: Value, cx: &mut Cx) {
        if cx.toongo {
            // A fresh slice of zero values, set only when every element fits.
            let Value::Array(a) = v else {
                return cx.refuse(format!(
                    "toon: expected array for slice, got {}",
                    go_type(&v)
                ));
            };
            let mut out: Vec<T> = Vec::with_capacity(a.len());
            for (i, x) in a.into_iter().enumerate() {
                let mut el = T::default();
                cx.at_index(i, |cx| el.merge_toon(x, cx));
                if cx.failed() {
                    return;
                }
                out.push(el);
            }
            *self = out;
            return;
        }
        match v {
            Value::Array(a) => {
                let n = a.len();
                self.truncate(n);
                let held = self.len();
                for (i, x) in a.into_iter().enumerate() {
                    if i >= held {
                        self.push(T::default());
                    }
                    let el = &mut self[i];
                    cx.at_index(i, |cx| el.merge_toon(x, cx));
                }
            }
            Value::Null => self.clear(),
            other => cx.mismatch(&other, "slice"),
        }
    }
}

impl<T: ToToon, const N: usize> ToToon for [T; N] {
    fn to_toon(&self) -> Result<Value, Error> {
        list_to_toon(self)
    }
    fn is_empty_toon(&self) -> bool {
        N == 0
    }
}

/// json's array rules: the first N values, and default for any element the
/// array does not reach. null leaves it as it was.
impl<T: FromToon + Default, const N: usize> FromToon for [T; N] {
    fn merge_toon(&mut self, v: Value, cx: &mut Cx) {
        if cx.toongo {
            // Exactly N values, each set in place until one does not fit.
            let Value::Array(a) = v else {
                return cx.refuse(format!(
                    "toon: expected array for fixed array, got {}",
                    go_type(&v)
                ));
            };
            if a.len() != N {
                return cx.refuse(format!(
                    "toon: array length mismatch: expected {N}, got {}",
                    a.len()
                ));
            }
            for (i, x) in a.into_iter().enumerate() {
                let el = &mut self[i];
                cx.at_index(i, |cx| el.merge_toon(x, cx));
                if cx.failed() {
                    return;
                }
            }
            return;
        }
        match v {
            Value::Array(a) => {
                let n = a.len();
                for (i, x) in a.into_iter().enumerate().take(N) {
                    let el = &mut self[i];
                    cx.at_index(i, |cx| el.merge_toon(x, cx));
                }
                for el in self.iter_mut().skip(n) {
                    *el = T::default();
                }
            }
            Value::Null => {}
            other => cx.mismatch(&other, "array"),
        }
    }
}

/// A map key: text as it is, integers as their decimal digits.
pub trait MapKey: Sized {
    /// Whether the key is text, which makes a map of [`Value`] generic.
    #[doc(hidden)]
    const TEXT: bool = false;
    /// The key a value of this type is written as.
    fn to_key(&self) -> Key;
    /// The value a key stands for, or `None` if the key does not read as this type.
    fn from_key(k: &str) -> Option<Self>;
}

impl MapKey for String {
    const TEXT: bool = true;
    fn to_key(&self) -> Key {
        Key::from(self.as_str())
    }
    fn from_key(k: &str) -> Option<Self> {
        Some(k.to_string())
    }
}

impl MapKey for Arc<str> {
    const TEXT: bool = true;
    fn to_key(&self) -> Key {
        self.clone()
    }
    fn from_key(k: &str) -> Option<Self> {
        Some(Arc::from(k))
    }
}

macro_rules! int_keys {
    ($($t:ty),*) => {$(
        impl MapKey for $t {
            fn to_key(&self) -> Key {
                Key::from(self.to_string())
            }
            fn from_key(k: &str) -> Option<Self> {
                // json parses an integer key with ParseInt / ParseUint.
                if k.starts_with('+') { return None; }
                k.parse().ok()
            }
        }
    )*};
}
int_keys!(i8, i16, i32, i64, isize, u8, u16, u32, u64, usize);

fn map_to_toon<'a, K: MapKey + 'a, V: ToToon + 'a>(
    it: impl Iterator<Item = (&'a K, &'a V)>,
) -> Result<Value, Error> {
    let mut m = Map::new();
    for (k, v) in it {
        m.insert(k.to_key(), v.to_toon()?);
    }
    Ok(Value::Object(m))
}

/// json's map rules: each value decoded into a fresh default and stored even
/// when it did not fit (as json stores the zero value), merged into what the
/// map already holds. null empties it.
fn map_merge<V: FromToon + Default, K: MapKey>(
    v: Value,
    cx: &mut Cx,
    clear: impl FnOnce(),
    mut insert: impl FnMut(K, V),
) {
    if cx.toongo {
        // toon-go: string keys only; each value into a fresh zero, stored when
        // it fits, merged into what the map holds; the first misfit stops it.
        if !K::TEXT {
            return cx.refuse("toon: map key type must be string".into());
        }
        let Value::Object(m) = v else {
            return cx.refuse(format!(
                "toon: expected object for map, got {}",
                go_type(&v)
            ));
        };
        for (k, x) in m {
            let Some(key) = K::from_key(&k) else {
                continue;
            };
            let mut el = V::default();
            cx.at(&k, |cx| el.merge_toon(x, cx));
            if cx.failed() {
                return;
            }
            insert(key, el);
        }
        return;
    }
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                let Some(key) = K::from_key(&k) else {
                    cx.mismatch(&Value::Number(k.to_string()), "map key");
                    continue;
                };
                let mut el = V::default();
                cx.at(&k, |cx| el.merge_toon(x, cx));
                insert(key, el);
            }
        }
        Value::Null => clear(),
        other => cx.mismatch(&other, "map"),
    }
}

impl<K: MapKey + Ord, V: ToToon> ToToon for BTreeMap<K, V> {
    fn to_toon(&self) -> Result<Value, Error> {
        map_to_toon(self.iter())
    }
    fn is_empty_toon(&self) -> bool {
        self.is_empty()
    }
}

impl<K: MapKey + Ord, V: FromToon + Default> FromToon for BTreeMap<K, V> {
    const GENERIC: bool = K::TEXT && V::IS_VALUE;

    fn merge_toon(&mut self, v: Value, cx: &mut Cx) {
        // The generic case is filled straight from the parse, replacing what
        // was there, as Go's *map[string]any destination is.
        if cx.generic && Self::GENERIC && matches!(v, Value::Object(_)) {
            self.clear();
        }
        let mut pending = Vec::new();
        let mut cleared = false;
        map_merge(v, cx, || cleared = true, |k, x| pending.push((k, x)));
        if cleared {
            self.clear();
        }
        self.extend(pending);
    }
}

impl<K: MapKey + Eq + Hash, V: ToToon, S: BuildHasher> ToToon for HashMap<K, V, S> {
    fn to_toon(&self) -> Result<Value, Error> {
        map_to_toon(self.iter())
    }
    fn is_empty_toon(&self) -> bool {
        self.is_empty()
    }
}

impl<K: MapKey + Eq + Hash, V: FromToon + Default, S: BuildHasher> FromToon for HashMap<K, V, S> {
    const GENERIC: bool = K::TEXT && V::IS_VALUE;

    fn merge_toon(&mut self, v: Value, cx: &mut Cx) {
        if cx.generic && Self::GENERIC && matches!(v, Value::Object(_)) {
            self.clear();
        }
        let mut pending = Vec::new();
        let mut cleared = false;
        map_merge(v, cx, || cleared = true, |k, x| pending.push((k, x)));
        if cleared {
            self.clear();
        }
        self.extend(pending);
    }
}

// ---- structs -------------------------------------------------------------

/// One struct field's tags as written: `json "..."` and `toon "..."`, each
/// absent or present. Built by [`toon_struct!`](crate::toon_struct).
#[doc(hidden)]
#[derive(Clone, Copy, Debug)]
pub struct FieldTag {
    pub ident: &'static str,
    pub json: Option<&'static str>,
    pub toon: Option<&'static str>,
}

/// A struct's fields in encoding/json's terms, resolved once per type.
#[doc(hidden)]
#[derive(Debug)]
pub struct Fields {
    /// Per declared field: its name, or None when it is skipped (`-`, or a
    /// name two fields claim).
    names: Vec<Option<Key>>,
    folded: Vec<String>,
    omit_empty: Vec<bool>,
    /// A tag option this port leaves out: ",string" or ",omitzero".
    unsupported: Option<String>,
    /// Per declared field, the name toon-go's Unmarshal looks up (exactly):
    /// the `toon` tag's, else the `json` tag's, else the field's own; None
    /// for `toon "-"`.
    toongo: Vec<Option<Key>>,
}

/// toon-go's name for a field (structmeta.go): its `toon` tag's name, or the
/// field's own when the tag has none. A Rust field has no Go name, so the
/// `json` tag's name stands in for it, then the identifier.
fn toongo_name(t: &FieldTag) -> Option<Key> {
    let name_of = |tag: &'static str| tag.split(',').next().unwrap_or("");
    if let Some(tag) = t.toon {
        let n = name_of(tag);
        if n == "-" {
            return None;
        }
        if !n.is_empty() {
            return Some(Key::from(n));
        }
    }
    if let Some(tag) = t.json {
        let n = name_of(tag);
        if !n.is_empty() && n != "-" {
            return Some(Key::from(n));
        }
    }
    Some(Key::from(t.ident))
}

impl Fields {
    pub fn new(tags: &[FieldTag]) -> Fields {
        let toongo = tags.iter().map(toongo_name).collect();
        let mut names: Vec<Option<Key>> = Vec::with_capacity(tags.len());
        let mut tagged = Vec::with_capacity(tags.len());
        let mut omit_empty = Vec::with_capacity(tags.len());
        let mut unsupported = None;
        for t in tags {
            // `json` is the mapping; a `toon` tag is consulted ONLY when there
            // is no json tag at all. An empty json tag is deliberate and does
            // not fall through.
            let tag = t.json.or(t.toon).unwrap_or("");
            if tag == "-" {
                names.push(None);
                tagged.push(false);
                omit_empty.push(false);
                continue;
            }
            let (name, opts) = tag.split_once(',').unwrap_or((tag, ""));
            let valid = valid_tag(name);
            let name = if valid { name } else { t.ident };
            let mut omit = false;
            for o in opts.split(',') {
                match o {
                    "omitempty" => omit = true,
                    "string" | "omitzero" => {
                        unsupported.get_or_insert_with(|| {
                            format!("the \",{o}\" tag option on field {}", t.ident)
                        });
                    }
                    _ => {}
                }
            }
            names.push(Some(Key::from(name)));
            tagged.push(valid);
            omit_empty.push(omit);
        }
        // Two fields one name: encoding/json keeps the one that is tagged when
        // exactly one is, and otherwise drops them all, silently.
        let mut by_name: HashMap<Key, Vec<usize>> = HashMap::new();
        for (i, n) in names.iter().enumerate() {
            if let Some(n) = n {
                by_name.entry(n.clone()).or_default().push(i);
            }
        }
        for idx in by_name.values() {
            if idx.len() < 2 {
                continue;
            }
            let tagged_ones: Vec<usize> = idx.iter().copied().filter(|&i| tagged[i]).collect();
            for &i in idx {
                if !(tagged_ones.len() == 1 && tagged_ones[0] == i) {
                    names[i] = None;
                }
            }
        }
        let folded = names
            .iter()
            .map(|n| n.as_deref().map(fold_name).unwrap_or_default())
            .collect();
        Fields {
            names,
            folded,
            omit_empty,
            unsupported,
            toongo,
        }
    }

    /// The field a key belongs to: an exact match first, then the first field
    /// whose name matches case-insensitively, as encoding/json matches.
    pub fn find(&self, key: &str) -> Option<usize> {
        if let Some(i) = self.names.iter().position(|n| n.as_deref() == Some(key)) {
            return Some(i);
        }
        let f = fold_name(key);
        self.names
            .iter()
            .zip(&self.folded)
            .position(|(n, folded)| n.is_some() && *folded == f)
    }

    /// The name field i is written under.
    pub fn name(&self, i: usize) -> &str {
        self.names[i].as_deref().unwrap_or("")
    }

    /// The name toon-go's Unmarshal looks field i up by, exactly; None when
    /// the field is skipped.
    pub fn toongo_name(&self, i: usize) -> Option<&str> {
        self.toongo[i].as_deref()
    }

    pub fn check(&self) -> Result<(), Error> {
        match &self.unsupported {
            Some(what) => Err(Error::Unsupported(what.clone())),
            None => Ok(()),
        }
    }

    /// Writes field i of a struct into m, unless it is skipped or empty under
    /// omitempty.
    pub fn encode_field<T: ToToon + ?Sized>(
        &self,
        i: usize,
        v: &T,
        m: &mut Map,
    ) -> Result<(), Error> {
        let Some(name) = &self.names[i] else {
            return Ok(());
        };
        if self.omit_empty[i] && v.is_empty_toon() {
            return Ok(());
        }
        m.insert(name.clone(), v.to_toon()?);
        Ok(())
    }

    /// The object a struct is filled from; null leaves the struct alone and
    /// anything else is a mismatch.
    pub fn object(&self, v: Value, cx: &mut Cx, ty: &'static str) -> Option<Map> {
        if cx.toongo {
            // toon-go: anything but an object is refused, null included.
            return match v {
                Value::Object(m) => Some(m),
                other => {
                    cx.refuse(format!(
                        "toon: expected object for struct, got {}",
                        go_type(&other)
                    ));
                    None
                }
            };
        }
        if let Err(e) = self.check() {
            cx.fail(e);
            return None;
        }
        match v {
            Value::Object(m) => Some(m),
            Value::Null => None,
            other => {
                cx.mismatch(&other, ty);
                None
            }
        }
    }
}

/// encoding/json's rule for whether a tag's name is used or the field's own
/// name is kept instead.
pub(crate) fn valid_tag(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| "!#$%&()*+-./:;<=>?@[]^_{|}~ ".contains(c) || is_letter(c) || is_digit(c))
}

fn in_ranges(table: &[(u32, u32)], c: u32) -> bool {
    table
        .binary_search_by(|&(lo, hi)| {
            if hi < c {
                std::cmp::Ordering::Less
            } else if lo > c {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// Go's unicode.IsLetter.
fn is_letter(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_alphabetic();
    }
    in_ranges(crate::unicode_tables::LETTER, c as u32)
}

/// Go's unicode.IsDigit.
fn is_digit(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_digit();
    }
    in_ranges(crate::unicode_tables::DIGIT, c as u32)
}

/// encoding/json's foldName: ASCII letters upper-cased, every other rune the
/// smallest of its case-folding orbit, so two names fold equal exactly when
/// bytes.EqualFold says they match.
pub(crate) fn fold_name(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii() {
                return c.to_ascii_uppercase();
            }
            let t = crate::unicode_tables::FOLD;
            match t.binary_search_by_key(&(c as u32), |&(r, _)| r) {
                Ok(i) => char::from_u32(t[i].1).unwrap_or(c),
                Err(_) => c,
            }
        })
        .collect()
}

/// Declares a struct and implements [`ToToon`] and [`FromToon`] for it, with
/// encoding/json's field rules. Each field may carry tags after `=>`:
///
/// ```
/// runi_toon::toon_struct! {
///     #[derive(Debug, Default, PartialEq)]
///     pub struct Finding {
///         pub id: i64 => json "id",
///         pub label: String => json "label,omitempty",
///         pub thought: String => toon "current_thought",
///         pub secret: String => json "-",
///         pub plain: bool,
///     }
/// }
/// let text = runi_toon::encode(&Finding { id: 7, ..Default::default() }).unwrap();
/// assert_eq!(text, "current_thought: \"\"\nid: 7\nplain: false\n");
/// ```
///
/// `json` wins over `toon`; an absent or invalid name keeps the field's own
/// identifier; `-` skips the field; `omitempty` leaves an empty value out.
#[macro_export]
macro_rules! toon_struct {
    (
        $(#[$meta:meta])*
        $vis:vis struct $name:ident {
            $(
                $(#[$fmeta:meta])*
                $fvis:vis $field:ident : $ty:ty $(=> $($tk:ident $tv:literal)+)?
            ),* $(,)?
        }
    ) => {
        $(#[$meta])*
        $vis struct $name {
            $( $(#[$fmeta])* $fvis $field : $ty, )*
        }

        impl $name {
            #[doc(hidden)]
            fn __toon_fields() -> &'static $crate::Fields {
                static FIELDS: ::std::sync::OnceLock<$crate::Fields> = ::std::sync::OnceLock::new();
                FIELDS.get_or_init(|| {
                    $crate::Fields::new(&[
                        $( $crate::FieldTag {
                            ident: stringify!($field),
                            json: $crate::__toon_tag!(json; $($($tk $tv)+)?),
                            toon: $crate::__toon_tag!(toon; $($($tk $tv)+)?),
                        }, )*
                    ])
                })
            }
        }

        impl $crate::ToToon for $name {
            #[allow(unused_mut)]
            fn to_toon(&self) -> ::std::result::Result<$crate::Value, $crate::Error> {
                let fields = Self::__toon_fields();
                fields.check()?;
                let mut m = $crate::Map::new();
                let mut i = 0usize;
                $(
                    fields.encode_field(i, &self.$field, &mut m)?;
                    i += 1;
                )*
                let _ = i;
                ::std::result::Result::Ok($crate::Value::Object(m))
            }
        }

        impl $crate::FromToon for $name {
            #[allow(unused_mut, unused_variables)]
            fn merge_toon(&mut self, v: $crate::Value, cx: &mut $crate::Cx) {
                let fields = Self::__toon_fields();
                let ::std::option::Option::Some(m) = fields.object(v, cx, stringify!($name)) else {
                    return;
                };
                if cx.is_toongo() {
                    // toon-go: the declared fields in order, each looked up by
                    // its exact name; the first misfit stops the decode.
                    let mut i = 0usize;
                    $(
                        if let ::std::option::Option::Some(name) = fields.toongo_name(i)
                            && let ::std::option::Option::Some(x) = m.get(name).cloned()
                        {
                            let f = &mut self.$field;
                            cx.at(name, |cx| $crate::FromToon::merge_toon(f, x, cx));
                            if cx.failed() {
                                return;
                            }
                        }
                        i += 1;
                    )*
                    let _ = i;
                    return;
                }
                for (k, x) in m {
                    // A key the struct does not have: json ignores it too.
                    let ::std::option::Option::Some(idx) = fields.find(&k) else {
                        continue;
                    };
                    let mut j = 0usize;
                    $(
                        if j == idx {
                            let f = &mut self.$field;
                            cx.at(fields.name(idx), |cx| $crate::FromToon::merge_toon(f, x, cx));
                            continue;
                        }
                        j += 1;
                    )*
                    let _ = (j, x);
                }
            }
        }
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __toon_tag {
    ($want:ident;) => { ::std::option::Option::None };
    (json; json $v:literal $($rest:tt)*) => { ::std::option::Option::Some($v) };
    (toon; toon $v:literal $($rest:tt)*) => { ::std::option::Option::Some($v) };
    (json; toon $v:literal $($rest:tt)*) => { $crate::__toon_tag!(json; $($rest)*) };
    (toon; json $v:literal $($rest:tt)*) => { $crate::__toon_tag!(toon; $($rest)*) };
}
