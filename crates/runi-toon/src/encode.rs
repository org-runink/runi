// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The writer. Ports runi/toon's encode.go: keys in byte order, a uniform
//! list of objects as a table, scalars inline, everything else as a dash list.

use crate::num::{could_be_number, non_finite_text, parse_float, push_canonical_float};
use crate::{Error, Map, Value};

const INDENT_WIDTH: usize = 2;

/// Refuses the one shape the format cannot carry back unchanged, before
/// anything is written: an empty list directly inside a list, which a bare
/// dash would turn into an empty object.
pub(crate) fn check_encodable(v: &Value, in_list: bool) -> Result<(), Error> {
    match v {
        Value::Array(a) => {
            if in_list && a.is_empty() {
                return Err(Error::Encode(
                    "an empty list inside a list has no TOON representation, \
                     because a dash with nothing after it reads back as an empty object; \
                     wrap it in an object, or drop it"
                        .into(),
                ));
            }
            a.iter().try_for_each(|it| check_encodable(it, true))
        }
        Value::Object(m) => m.values().try_for_each(|it| check_encodable(it, false)),
        _ => Ok(()),
    }
}

pub(crate) fn encode_value(doc: &Value, delim: u8) -> Result<String, Error> {
    check_encodable(doc, false)?;
    let mut e = Encoder {
        out: String::new(),
        delim,
    };
    match doc {
        Value::Object(m) => e.write_map(m, 0),
        Value::Array(a) => e.write_list("", a, 0, true),
        // A scalar on its own is not a TOON document: the top level is a
        // mapping or a list, and a bare value has nowhere to attach.
        other => {
            return Err(Error::Encode(format!(
                "a document must be an object or an array, not {}",
                kind_name(other)
            )));
        }
    }
    Ok(e.out)
}

fn kind_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Int(_) => "int64",
        Value::Uint(_) => "uint64",
        Value::Float(_) => "float64",
        Value::Float32(_) => "float32",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

pub(crate) struct Encoder {
    pub(crate) out: String,
    pub(crate) delim: u8,
}

impl Encoder {
    fn pad(&mut self, depth: usize) {
        for _ in 0..depth * INDENT_WIDTH {
            self.out.push(' ');
        }
    }

    fn write_map(&mut self, m: &Map, depth: usize) {
        for (k, v) in m {
            self.write_field(k, v, depth, true);
        }
    }

    /// One key and its value at depth. with_pad is false for the first field
    /// of a dash item, whose indentation the "- " has already written.
    fn write_field(&mut self, key: &str, v: &Value, depth: usize, with_pad: bool) {
        if let Value::Array(a) = v {
            self.write_list(key, a, depth, with_pad);
            return;
        }
        if with_pad {
            self.pad(depth);
        }
        self.out.push_str(key);
        if let Value::Object(m) = v {
            self.out.push_str(":\n");
            self.write_map(m, depth + 1);
            return;
        }
        self.out.push_str(": ");
        self.write_scalar(v);
        self.out.push('\n');
    }

    /// key[n<delim>] -- the delimiter is declared only when it is not the
    /// default comma, which is how the spec spells it.
    fn write_header(&mut self, key: &str, n: usize) {
        use std::fmt::Write;
        self.out.push_str(key);
        self.out.push('[');
        let _ = write!(self.out, "{n}");
        if self.delim != b',' {
            self.out.push(char::from(self.delim));
        }
        self.out.push(']');
    }

    fn write_list(&mut self, key: &str, items: &[Value], depth: usize, with_pad: bool) {
        if with_pad {
            self.pad(depth);
        }
        let key = if key.is_empty() { "items" } else { key };
        if items.is_empty() {
            self.out.push_str(key);
            self.out.push_str("[0]:\n");
            return;
        }
        if let Some(fields) = tabular(items) {
            self.write_header(key, items.len());
            self.out.push('{');
            for (i, f) in fields.keys().enumerate() {
                if i > 0 {
                    self.out.push(char::from(self.delim));
                }
                self.out.push_str(f);
            }
            self.out.push_str("}:\n");
            for it in items {
                let Value::Object(row) = it else { continue };
                self.pad(depth + 1);
                // tabular() proved every row has exactly these keys, so the
                // row's own order is the header's.
                for (i, v) in row.values().enumerate() {
                    if i > 0 {
                        self.out.push(char::from(self.delim));
                    }
                    self.write_scalar(v);
                }
                self.out.push('\n');
            }
            return;
        }
        self.write_header(key, items.len());
        if items.iter().all(|v| !v.is_container()) {
            self.out.push_str(": ");
            for (i, it) in items.iter().enumerate() {
                if i > 0 {
                    self.out.push(char::from(self.delim));
                }
                self.write_scalar(it);
            }
            self.out.push('\n');
            return;
        }
        self.out.push_str(":\n");
        self.write_dash_items(items, depth + 1);
    }

    /// Items as "- " entries at depth, with no key header, so it serves both
    /// under a "key[n]:" line and under a bare dash.
    fn write_dash_items(&mut self, items: &[Value], depth: usize) {
        for it in items {
            self.pad(depth);
            match it {
                // A list directly inside a list: a bare dash opens the item
                // and the inner list is written one level in.
                Value::Array(a) => {
                    self.out.push_str("-\n");
                    self.write_dash_items(a, depth + 1);
                }
                Value::Object(m) if m.is_empty() => self.out.push_str("-\n"),
                Value::Object(m) => {
                    // Every field is rendered at the item's own depth, and the
                    // dash replaces the indent of the very first line.
                    self.out.push_str("- ");
                    for (i, (k, v)) in m.iter().enumerate() {
                        self.write_field(k, v, depth + 1, i > 0);
                    }
                }
                _ => {
                    self.out.push_str("- ");
                    self.write_scalar(it);
                    self.out.push('\n');
                }
            }
        }
    }

    pub(crate) fn write_scalar(&mut self, v: &Value) {
        use std::fmt::Write;
        match v {
            Value::Null => self.out.push_str("null"),
            Value::Bool(true) => self.out.push_str("true"),
            Value::Bool(false) => self.out.push_str("false"),
            Value::Int(n) => {
                let _ = write!(self.out, "{n}");
            }
            Value::Uint(n) => {
                let _ = write!(self.out, "{n}");
            }
            Value::Float(f) => self.write_float(*f, false),
            Value::Float32(f) => self.write_float(f64::from(*f), true),
            // The spec's canonical zero; every other spelling is the caller's.
            Value::Number(s) if s == "-0" => self.out.push('0'),
            Value::Number(s) => self.out.push_str(s),
            Value::String(s) => {
                if needs_quote(s, self.delim) {
                    write_quoted(&mut self.out, s);
                } else {
                    self.out.push_str(s);
                }
            }
            // Composites never reach a scalar position: tabular() and the
            // inline check route them elsewhere.
            Value::Array(_) | Value::Object(_) => write_quoted(&mut self.out, kind_name(v)),
        }
    }

    fn write_float(&mut self, f: f64, bits32: bool) {
        if !f.is_finite() {
            // No number spells these, so they are written as the text Go gives
            // them, quoted so they cannot be mistaken for a number.
            write_quoted(&mut self.out, non_finite_text(f));
            return;
        }
        push_canonical_float(&mut self.out, f, bits32);
    }
}

/// s as a double-quoted string with the JSON escapes TOON needs.
pub(crate) fn write_quoted(out: &mut String, s: &str) {
    out.push('"');
    let mut run = 0;
    for (i, c) in s.bytes().enumerate() {
        let esc = match c {
            b'"' => "\\\"",
            b'\\' => "\\\\",
            b'\n' => "\\n",
            b'\r' => "\\r",
            b'\t' => "\\t",
            _ => continue,
        };
        out.push_str(&s[run..i]);
        out.push_str(esc);
        run = i + 1;
    }
    out.push_str(&s[run..]);
    out.push('"');
}

/// The field names, when every item is an object with the same keys and only
/// scalar values -- the shape the row form exists for.
fn tabular(items: &[Value]) -> Option<&Map> {
    let Value::Object(first) = &items[0] else {
        return None;
    };
    if first.is_empty() || first.values().any(Value::is_container) {
        return None;
    }
    for it in &items[1..] {
        let Value::Object(m) = it else {
            return None;
        };
        if m.len() != first.len()
            || !m
                .iter()
                .zip(first.keys())
                .all(|((k, v), f)| k == f && !v.is_container())
        {
            return None;
        }
    }
    Some(first)
}

/// Whether s, written bare, would read back as something else. A value is
/// quoted when it contains the active delimiter and only then, which is what
/// makes the tab delimiter cheap for prose full of commas.
pub(crate) fn needs_quote(s: &str, delim: u8) -> bool {
    if s.is_empty() || s == "null" || s == "true" || s == "false" {
        return true;
    }
    if s.trim() != s {
        return true;
    }
    if s.bytes().any(|c| {
        matches!(
            c,
            b'"' | b':' | b'\n' | b'\r' | b'\t' | b'\\' | b'[' | b']' | b'{' | b'}'
        ) || c == delim
    }) {
        return true;
    }
    // Only ask the parser when the string could plausibly be a number.
    if could_be_number(s) && parse_float(s).is_some() {
        return true; // would read back as a number
    }
    s.starts_with("- ")
}
