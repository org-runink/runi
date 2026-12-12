// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Shared by the ported tests: a small PRNG (Go's tests use math/rand/v2's
//! PCG; only the properties matter, never the particular values), the random
//! documents of property_test.go, and the encoding/json stand-ins the Go tests
//! compare through.

use crate::num::push_json_float;
use crate::{Map, Value, object};

/// splitmix64.
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(a: u64, b: u64) -> Rng {
        Rng(a.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ b)
    }
    pub(crate) fn u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    pub(crate) fn n(&mut self, n: usize) -> usize {
        (self.u64() % n as u64) as usize
    }
    pub(crate) fn i(&mut self, n: usize) -> i64 {
        self.n(n) as i64
    }
    pub(crate) fn f64(&mut self) -> f64 {
        (self.u64() >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// randScalar: a leaf of the kinds TOON carries, including the strings that
/// need quoting.
pub(crate) fn rand_scalar(r: &mut Rng) -> Value {
    match r.n(8) {
        0 => Value::Null,
        1 => Value::Bool(r.n(2) == 0),
        2 => Value::Number((r.i(100_000) - 50_000).to_string()),
        3 => Value::Number(format!("{}.{:02}", r.n(1000), r.n(100))),
        4 => Value::String(String::new()),
        5 => {
            let alphabet: Vec<char> = "ab,:\"\\\n\t\r {}[]-".chars().collect();
            let n = r.n(10);
            Value::String((0..n).map(|_| alphabet[r.n(alphabet.len())]).collect())
        }
        6 => Value::String(format!("plain{}", r.n(1000))),
        _ => Value::from(["true", "false", "null", "123", "1.5", "-", "  padded  "][r.n(7)]),
    }
}

/// randDoc: a document body.
pub(crate) fn rand_doc(r: &mut Rng, depth: usize) -> Value {
    if depth == 0 {
        return rand_scalar(r);
    }
    match r.n(4) {
        0 => {
            let n = r.n(4);
            let keys = &["id", "name", "qty"][..1 + r.n(3)];
            Value::Array(
                (0..n)
                    .map(|_| object(keys.iter().map(|k| (*k, rand_scalar(r)))))
                    .collect(),
            )
        }
        1 => {
            let n = r.n(4);
            Value::Array((0..n).map(|_| rand_doc(r, depth - 1)).collect())
        }
        _ => {
            let n = 1 + r.n(3);
            object((0..n).map(|i| (format!("k{i}"), rand_doc(r, depth - 1))))
        }
    }
}

/// randTopLevel: a mapping, which is what a TOON document is.
pub(crate) fn rand_top_level(r: &mut Rng) -> Value {
    let n = 1 + r.n(3);
    object((0..n).map(|i| (format!("k{i}"), rand_doc(r, 2))))
}

/// canonical: the document as encoding/json would give it back after a round
/// trip -- every number a float64 -- written as JSON, so two documents compare
/// by meaning.
pub(crate) fn canonical(v: &Value) -> String {
    let mut v = v.clone();
    v.make_json_generic();
    json(&v)
}

/// json.Marshal of a generic tree: keys sorted, encoding/json's float digits
/// and its string escaping (HTML characters and U+2028/U+2029 included).
pub(crate) fn json(v: &Value) -> String {
    let mut out = String::new();
    write_json(&mut out, v);
    out
}

fn write_json(out: &mut String, v: &Value) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Int(n) => out.push_str(&n.to_string()),
        Value::Uint(n) => out.push_str(&n.to_string()),
        Value::Float(f) => push_json_float(out, *f, false),
        Value::Float32(f) => push_json_float(out, f64::from(*f), true),
        Value::Number(s) => out.push_str(s),
        Value::String(s) => write_json_string(out, s),
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_json(out, x);
            }
            out.push(']');
        }
        Value::Object(m) => write_json_object(out, m),
    }
}

fn write_json_object(out: &mut String, m: &Map) {
    out.push('{');
    for (i, (k, x)) in m.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        write_json_string(out, k);
        out.push(':');
        write_json(out, x);
    }
    out.push('}');
}

pub(crate) fn write_json_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '<' | '>' | '&' | '\u{2028}' | '\u{2029}' => {
                out.push_str(&format!("\\u{:04x}", c as u32))
            }
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}
