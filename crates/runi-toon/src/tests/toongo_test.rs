// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! toon-go parity: tests/fixtures/toongo/golden.json is what toon-go
//! (v0.0.0-20251202084852-7ca0e27c4e8c, Go 1.26.8) does with each document of
//! its corpus, generically (Decode) and into a typed struct (Unmarshal); the
//! generator is gen.go.txt next to it. parse_toongo and decode_toongo_into must
//! give the same tree, the same struct and the same error text for every case,
//! and the default decode must keep its own (encoding/json) behaviour on the
//! cases where the two differ.

use crate::num::push_json_float;
use crate::tests::util::{json, write_json_string};
use crate::{Error, Map, Value, decode_into, decode_toongo_into, parse, parse_toongo, toon_struct};

const GOLDEN: &str = include_str!("../../tests/fixtures/toongo/golden.json");

toon_struct! {
    #[derive(Clone, Debug, Default, PartialEq)]
    struct Sub {
        title: String => toon "title" json "title",
    }
}

toon_struct! {
    #[derive(Clone, Debug, Default, PartialEq)]
    struct Rec {
        name: String => toon "name" json "name",
        count: isize => toon "count" json "count",
        ok: bool => toon "ok" json "ok",
        tags: Vec<String> => toon "tags" json "tags",
        note: Option<String> => toon "note" json "note",
        any: Value => toon "any" json "any",
        sub: Sub => toon "sub" json "sub",
        // Go's untagged field `Plain`: toon-go looks it up by the Go name.
        plain: String => json "Plain",
    }
}

/// The struct as Go's json.Marshal prints the Go mirror (a nil slice is null).
fn rec_json(r: &Rec) -> String {
    let mut m = Map::new();
    let s = |x: &str| Value::String(x.to_string());
    m.insert("name".into(), s(&r.name));
    m.insert("count".into(), Value::Int(r.count as i64));
    m.insert("ok".into(), Value::Bool(r.ok));
    m.insert(
        "tags".into(),
        if r.tags.is_empty() {
            Value::Null
        } else {
            Value::Array(r.tags.iter().map(|t| s(t)).collect())
        },
    );
    m.insert("note".into(), r.note.as_deref().map_or(Value::Null, s));
    m.insert("any".into(), r.any.clone());
    let mut sub = Map::new();
    sub.insert("title".into(), s(&r.sub.title));
    m.insert("sub".into(), Value::Object(sub));
    m.insert("Plain".into(), s(&r.plain));
    json(&Value::Object(m))
}

/// A golden value, printed as Go's json.Marshal prints it (keys sorted).
fn canon(v: &serde_json::Value) -> String {
    let mut out = String::new();
    write_canon(&mut out, v);
    out
}

fn write_canon(out: &mut String, v: &serde_json::Value) {
    use serde_json::Value as J;
    match v {
        J::Null => out.push_str("null"),
        J::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        J::Number(n) => push_json_float(out, n.as_f64().unwrap_or(f64::NAN), false),
        J::String(s) => write_json_string(out, s),
        J::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canon(out, x);
            }
            out.push(']');
        }
        J::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_json_string(out, k);
                out.push(':');
                write_canon(out, &m[k]);
            }
            out.push('}');
        }
    }
}

struct Case {
    name: String,
    doc: String,
    decode_ok: Option<String>,
    decode_err: Option<String>,
    rec: String,
    rec_err: Option<String>,
}

fn cases() -> Vec<Case> {
    let g: serde_json::Value = serde_json::from_str(GOLDEN).expect("golden.json");
    let s = |v: &serde_json::Value| v.as_str().map(str::to_string);
    g.as_array()
        .expect("a list")
        .iter()
        .map(|c| Case {
            name: s(&c["name"]).unwrap_or_default(),
            doc: s(&c["doc"]).unwrap_or_default(),
            decode_ok: c["decode"].get("ok").map(|o| canon(&o["value"])),
            decode_err: s(&c["decode"]["err"]),
            rec: canon(&c["unmarshal"]["ok"]),
            rec_err: s(&c["unmarshal"]["err"]),
        })
        .collect()
}

fn outcome<T>(r: &Result<T, Error>) -> Option<String> {
    r.as_ref().err().map(ToString::to_string)
}

#[test]
fn matches_toon_go_on_every_case() {
    let cases = cases();
    assert!(cases.len() >= 40, "{} cases", cases.len());
    let mut failures = Vec::new();
    for c in &cases {
        match (&c.decode_ok, parse_toongo(&c.doc)) {
            (Some(want), Ok(got)) if json(&got) == *want => {}
            (None, Err(_)) if c.decode_err.is_some() => {}
            (want, got) => failures.push(format!(
                "{} decode: got {:?}, want {want:?} / {:?}",
                c.name,
                got.map(|v| json(&v)),
                c.decode_err
            )),
        }
        let mut r = Rec::default();
        let res = decode_toongo_into(&c.doc, &mut r);
        if rec_json(&r) != c.rec || outcome(&res) != c.rec_err {
            failures.push(format!(
                "{} unmarshal: got {} {:?}, want {} {:?}",
                c.name,
                rec_json(&r),
                outcome(&res),
                c.rec,
                c.rec_err
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The default reader keeps encoding/json's rules: it differs from toon-go on
/// exactly the documented cases (duplicate keys refused, the spaces and tabs
/// around a value or after a dash kept, a key matched case-insensitively,
/// null accepted for any field, a bare `key:` read as null), and agrees
/// everywhere else.
#[test]
fn default_mode_differs_only_where_documented() {
    let mut differ = Vec::new();
    for c in cases() {
        let generic = parse(&c.doc).map(|mut v| {
            v.make_json_generic();
            json(&v)
        });
        let mut r = Rec::default();
        let res = decode_into(&c.doc, &mut r);
        let same_generic = match (&generic, &c.decode_ok) {
            (Ok(g), Some(w)) => g == w,
            (Err(_), None) => true,
            _ => false,
        };
        let same_typed = rec_json(&r) == c.rec && res.is_err() == c.rec_err.is_some();
        if !(same_generic && same_typed) {
            differ.push(c.name);
        }
    }
    let want = [
        "dup-top",
        "dup-typed",
        "dup-nested",
        "dup-in-list-item",
        "dup-array-key",
        "dup-object-then-scalar",
        "dup-scalar-then-object",
        "space-around",
        "space-tabs",
        "space-list-items",
        "space-key",
        "space-empty-value",
        "case-upper",
        "case-all-caps",
        "case-untagged-lower",
        "case-nested",
        "case-nested-inner",
        "null-string",
        "null-int",
        "null-bool",
        "null-slice",
        "null-struct",
        "null-in-array",
        "null-first-error-stops",
        "null-after-good",
    ];
    assert_eq!(differ, want);
}

#[test]
fn go_v_float_prints_as_go() {
    use crate::typed::go_v_float;
    for (f, want) in [
        (2.5, "2.5"),
        (3.0, "3"),
        (-0.5, "-0.5"),
        (1e21, "1e+21"),
        (1e20, "100000000000000000000"),
        (1e-5, "1e-05"),
        (0.0001, "0.0001"),
        (123456.789, "123456.789"),
        (-1.25e-7, "-1.25e-07"),
        (0.0, "0"),
    ] {
        assert_eq!(go_v_float(f), want, "{f}");
    }
}
