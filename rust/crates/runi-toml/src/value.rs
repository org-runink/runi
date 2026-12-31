// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The document as values.

use crate::datetime::{Date, DateTime, OffsetDateTime, Time};
use std::collections::HashMap;

/// One TOML value.
///
/// Integers are `i64` and floats `f64`, as the specification requires; a
/// number that does not fit is an error when it is read, never a silent wrap
/// or rounding.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    String(String),
    Integer(i64),
    Float(f64),
    Boolean(bool),
    /// `1979-05-27T07:32:00Z`.
    OffsetDateTime(OffsetDateTime),
    /// `1979-05-27T07:32:00`, with no offset.
    DateTime(DateTime),
    /// `1979-05-27`.
    Date(Date),
    /// `07:32:00`.
    Time(Time),
    Array(Vec<Value>),
    Table(Table),
}

impl Value {
    /// The name of this value's shape, for messages.
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::String(_) => "a string",
            Value::Integer(_) => "an integer",
            Value::Float(_) => "a float",
            Value::Boolean(_) => "a boolean",
            Value::OffsetDateTime(_) => "an offset date-time",
            Value::DateTime(_) => "a local date-time",
            Value::Date(_) => "a local date",
            Value::Time(_) => "a local time",
            Value::Array(_) => "an array",
            Value::Table(_) => "a table",
        }
    }

    /// The string, if this is one.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(s) => Some(s),
            _ => None,
        }
    }
    /// The integer, if this is one.
    pub fn as_integer(&self) -> Option<i64> {
        match self {
            Value::Integer(n) => Some(*n),
            _ => None,
        }
    }
    /// The float, if this is one. An integer is **not** converted: TOML
    /// distinguishes them, and so does this.
    pub fn as_float(&self) -> Option<f64> {
        match self {
            Value::Float(f) => Some(*f),
            _ => None,
        }
    }
    /// The boolean, if this is one.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Boolean(b) => Some(*b),
            _ => None,
        }
    }
    /// The array, if this is one.
    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Array(a) => Some(a),
            _ => None,
        }
    }
    /// The table, if this is one.
    pub fn as_table(&self) -> Option<&Table> {
        match self {
            Value::Table(t) => Some(t),
            _ => None,
        }
    }

    /// Follows a dotted path, as the document writes it: `get("a.b.c")`.
    ///
    /// Only bare path segments are understood; a key containing a dot cannot
    /// be reached this way, so walk the tables for those.
    pub fn get(&self, path: &str) -> Option<&Value> {
        let mut cur = self;
        for part in path.split('.') {
            cur = cur.as_table()?.get(part)?;
        }
        Some(cur)
    }
}

/// A TOML table, keeping the order the document wrote its keys in.
///
/// Order is preserved because a configuration file read back in a different
/// order is harder to diff and to reason about. Lookup is a scan for a small
/// table and an index above a threshold, so it is O(1) either way in
/// practice.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Table {
    keys: Vec<String>,
    vals: Vec<Value>,
    index: Option<HashMap<String, usize>>,
}

/// The size at which a table starts keeping a map from key to position;
/// below it a scan is cheaper than the map's allocation.
const INDEX_AT: usize = 12;

impl Table {
    /// An empty table.
    pub fn new() -> Self {
        Self::default()
    }
    /// How many keys it holds.
    pub fn len(&self) -> usize {
        self.keys.len()
    }
    /// Whether it holds no keys.
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }
    /// The position of `k`, if it is there.
    pub(crate) fn position(&self, k: &str) -> Option<usize> {
        match &self.index {
            Some(m) => m.get(k).copied(),
            None => self.keys.iter().position(|x| x == k),
        }
    }
    /// The value for `k`.
    pub fn get(&self, k: &str) -> Option<&Value> {
        self.position(k).map(|i| &self.vals[i])
    }
    /// Whether `k` is there.
    pub fn contains_key(&self, k: &str) -> bool {
        self.position(k).is_some()
    }
    /// Appends `k`, which the caller has checked is not there yet.
    pub(crate) fn push(&mut self, k: String, v: Value) {
        self.keys.push(k.clone());
        self.vals.push(v);
        let n = self.keys.len();
        if n == INDEX_AT {
            let mut m = HashMap::with_capacity(2 * INDEX_AT);
            for (i, x) in self.keys.iter().enumerate() {
                m.insert(x.clone(), i);
            }
            self.index = Some(m);
        } else if n > INDEX_AT
            && let Some(m) = &mut self.index
        {
            m.insert(k, n - 1);
        }
    }
    /// The keys, in the order the document wrote them.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.keys.iter().map(|s| s.as_str())
    }
    /// Every key and value, in document order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.keys.iter().map(|s| s.as_str()).zip(self.vals.iter())
    }
    /// Follows a dotted path from this table.
    pub fn get_path(&self, path: &str) -> Option<&Value> {
        let mut it = path.split('.');
        let first = it.next()?;
        let mut cur = self.get(first)?;
        for part in it {
            cur = cur.as_table()?.get(part)?;
        }
        Some(cur)
    }
}

impl<'a> IntoIterator for &'a Table {
    type Item = (&'a str, &'a Value);
    type IntoIter = std::iter::Zip<
        std::iter::Map<std::slice::Iter<'a, String>, fn(&String) -> &str>,
        std::slice::Iter<'a, Value>,
    >;
    fn into_iter(self) -> Self::IntoIter {
        let f: fn(&String) -> &str = String::as_str;
        self.keys.iter().map(f).zip(self.vals.iter())
    }
}
