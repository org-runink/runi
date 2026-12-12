// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The dynamic value model: what Go's generic tree of map[string]any, []any
//! and scalars is, as one enum.

use std::collections::BTreeMap;
use std::sync::Arc;

/// An object key. Shared, so the field names of a table's rows are one
/// allocation each however many rows there are.
pub type Key = Arc<str>;

/// An object: keys in byte order, which is the order TOON writes them in and
/// the order encoding/json reads a marshalled map back in.
pub type Map = BTreeMap<Key, Value>;

/// One TOON value.
///
/// [`parse`](crate::parse) produces `Int` for whole numbers (every digit kept)
/// and `Float` otherwise. Decoding into a `Value` destination gives `Float` for
/// every number, which is what encoding/json gives an `any`. `Uint`, `Float32`
/// and `Number` exist for writing: an unsigned field, a float32 field (written
/// with float32's shortest digits) and a number already spelled as text
/// (Go's json.Number), written as it is except that "-0" is written as "0".
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Value {
    #[default]
    /// The absence of a value, written `null`.
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// A whole number that fits in an `i64`.
    Int(i64),
    /// An unsigned whole number (a field written from an unsigned type).
    Uint(u64),
    /// A floating-point number.
    Float(f64),
    /// A float32, written with float32's shortest digits.
    Float32(f32),
    /// A number already spelled as text, written as it is (except `-0`, written `0`).
    Number(String),
    /// A text value.
    String(String),
    /// A list of values.
    Array(Vec<Value>),
    /// An ordered map from keys to values.
    Object(Map),
}

impl Value {
    /// The object's entries, if this is one.
    pub fn as_object(&self) -> Option<&Map> {
        match self {
            Value::Object(m) => Some(m),
            _ => None,
        }
    }

    /// The array's items, if this is one.
    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Array(a) => Some(a),
            _ => None,
        }
    }

    /// The string, if this is one.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    /// A member of an object, by key.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.as_object().and_then(|m| m.get(key))
    }

    /// Whether this is an object or an array.
    pub fn is_container(&self) -> bool {
        matches!(self, Value::Object(_) | Value::Array(_))
    }

    /// Whether any number in the tree is NaN or infinite.
    pub(crate) fn has_non_finite(&self) -> bool {
        match self {
            Value::Float(f) => !f.is_finite(),
            Value::Float32(f) => !f.is_finite(),
            Value::Array(a) => a.iter().any(Value::has_non_finite),
            Value::Object(m) => m.values().any(Value::has_non_finite),
            _ => false,
        }
    }

    /// Every number as the float64 encoding/json gives an `any`, in place.
    pub(crate) fn make_json_generic(&mut self) {
        match self {
            Value::Int(n) => *self = Value::Float(*n as f64),
            Value::Uint(n) => *self = Value::Float(*n as f64),
            Value::Float32(f) => *self = Value::Float(f64::from(*f)),
            Value::Number(s) => {
                if let Some(f) = crate::num::parse_float(s) {
                    *self = Value::Float(f);
                }
            }
            Value::Array(a) => a.iter_mut().for_each(Value::make_json_generic),
            Value::Object(m) => m.values_mut().for_each(Value::make_json_generic),
            _ => {}
        }
    }

    /// What encoding/json calls this kind in an UnmarshalTypeError.
    pub(crate) fn kind(&self) -> String {
        match self {
            Value::Null => "null".into(),
            Value::Bool(_) => "bool".into(),
            Value::Int(n) => format!("number {n}"),
            Value::Uint(n) => format!("number {n}"),
            Value::Float(f) => format!("number {}", crate::num::json_text(*f)),
            Value::Float32(f) => format!("number {}", crate::num::json_text(f64::from(*f))),
            Value::Number(s) => format!("number {s}"),
            Value::String(_) => "string".into(),
            Value::Array(_) => "array".into(),
            Value::Object(_) => "object".into(),
        }
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Self {
        Value::String(s.to_string())
    }
}

impl From<String> for Value {
    fn from(s: String) -> Self {
        Value::String(s)
    }
}

impl From<bool> for Value {
    fn from(b: bool) -> Self {
        Value::Bool(b)
    }
}

impl From<i64> for Value {
    fn from(n: i64) -> Self {
        Value::Int(n)
    }
}

impl From<f64> for Value {
    fn from(f: f64) -> Self {
        Value::Float(f)
    }
}

impl From<Vec<Value>> for Value {
    fn from(a: Vec<Value>) -> Self {
        Value::Array(a)
    }
}

impl From<Map> for Value {
    fn from(m: Map) -> Self {
        Value::Object(m)
    }
}

/// Builds an object from (key, value) pairs; a later duplicate key wins.
pub fn object<K: AsRef<str>>(pairs: impl IntoIterator<Item = (K, Value)>) -> Value {
    Value::Object(
        pairs
            .into_iter()
            .map(|(k, v)| (Key::from(k.as_ref()), v))
            .collect(),
    )
}

/// A number spelled as text, written exactly as it is spelled (except that
/// "-0" is written as "0"): Go's json.Number. Decoding into one keeps the
/// digits a float64 would round.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Number(pub String);

/// Bytes, written as a base64 string the way encoding/json writes a []byte,
/// and read back from that string or from an array of numbers. A plain
/// `Vec<u8>` is a list of numbers instead.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Bytes(pub Vec<u8>);

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding, as encoding/base64.StdEncoding writes it.
pub(crate) fn base64_encode(b: &[u8]) -> String {
    let mut out = String::with_capacity(b.len().div_ceil(3) * 4);
    for chunk in b.chunks(3) {
        let n = match chunk.len() {
            3 => u32::from(chunk[0]) << 16 | u32::from(chunk[1]) << 8 | u32::from(chunk[2]),
            2 => u32::from(chunk[0]) << 16 | u32::from(chunk[1]) << 8,
            _ => u32::from(chunk[0]) << 16,
        };
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(B64[(n >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Standard base64 with padding, strict as encoding/json's decoder is
/// (it ignores \r and \n, and nothing else).
pub(crate) fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let clean: Vec<u8> = s.bytes().filter(|&c| c != b'\r' && c != b'\n').collect();
    if !clean.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(clean.len() / 4 * 3);
    for (ci, chunk) in clean.chunks(4).enumerate() {
        let last = ci == clean.len() / 4 - 1;
        let mut n = 0u32;
        let mut pad = 0;
        for (i, &c) in chunk.iter().enumerate() {
            let v = match c {
                b'A'..=b'Z' => c - b'A',
                b'a'..=b'z' => c - b'a' + 26,
                b'0'..=b'9' => c - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                b'=' if last && i >= 2 => {
                    pad += 1;
                    0
                }
                _ => return None,
            };
            if pad > 0 && c != b'=' {
                return None; // data after padding
            }
            n = n << 6 | u32::from(v);
        }
        let bytes = [(n >> 16) as u8, (n >> 8) as u8, n as u8];
        // StdEncoding is not Strict: bits below a final quantum are ignored.
        out.extend_from_slice(&bytes[..3 - pad]);
    }
    Some(out)
}
