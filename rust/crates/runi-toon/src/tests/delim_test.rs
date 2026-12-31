// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Ports delim_test.go.

use crate::encode::needs_quote;
use crate::tests::util::{Rng, canonical, json, rand_top_level};
use crate::{
    Options, Value, decode, decode_into, decode_strict, encode, encode_with, object, parse,
    toon_struct,
};

// ports delim_test.go: TestPropertyRoundTripsWithEveryDelimiter
#[test]
fn property_round_trips_with_every_delimiter() {
    let mut r = Rng::new(951, 952);
    for d in [',', '\t', '|'] {
        for _ in 0..3000 {
            let doc = rand_top_level(&mut r);
            let Ok(text) = encode_with(&doc, Options { delimiter: d }) else {
                continue; // the documented refusal: an empty list in a list
            };
            let back: Value = decode_strict(&text)
                .unwrap_or_else(|e| panic!("delimiter {d:?}: decode: {e}\n{text}"));
            assert_eq!(
                canonical(&back),
                canonical(&doc),
                "delimiter {d:?} changed the value\n{text}"
            );
        }
    }
}

// ports delim_test.go: TestHeadersDeclareTheDelimiter
#[test]
fn headers_declare_the_delimiter() {
    let doc = object([
        (
            "rows",
            Value::Array(vec![
                object([
                    ("id", Value::Int(1)),
                    ("note", Value::from("Verify, then approve")),
                ]),
                object([("id", Value::Int(2)), ("note", Value::from("ship"))]),
            ]),
        ),
        (
            "tags",
            Value::Array(vec!["a".into(), "b".into(), "c".into()]),
        ),
    ]);
    for (d, want) in [
        (
            ',',
            "rows[2]{id,note}:\n  1,\"Verify, then approve\"\n  2,ship\ntags[3]: a,b,c\n",
        ),
        (
            '\t',
            "rows[2\t]{id\tnote}:\n  1\tVerify, then approve\n  2\tship\ntags[3\t]: a\tb\tc\n",
        ),
        (
            '|',
            "rows[2|]{id|note}:\n  1|Verify, then approve\n  2|ship\ntags[3|]: a|b|c\n",
        ),
    ] {
        assert_eq!(
            encode_with(&doc, Options { delimiter: d }).unwrap(),
            want,
            "delimiter {d:?}"
        );
    }
}

// ports delim_test.go: TestQuotingFollowsTheDelimiter
#[test]
fn quoting_follows_the_delimiter() {
    for (s, delim, quote) in [
        ("a,b", b',', true),
        ("a,b", b'\t', false),
        ("a,b", b'|', false),
        ("a|b", b',', false),
        ("a|b", b'|', true),
        ("a|b", b'\t', false),
        ("a\tb", b'\t', true),
        ("a\tb", b',', true), // a tab is escaped everywhere
    ] {
        assert_eq!(
            needs_quote(s, delim),
            quote,
            "needs_quote({s:?}, {:?})",
            char::from(delim)
        );
    }
}

// ports delim_test.go: TestAnUnknownDelimiterIsRefused
#[test]
fn an_unknown_delimiter_is_refused() {
    let err = encode_with(&object([("a", Value::Int(1))]), Options { delimiter: ';' }).unwrap_err();
    assert!(err.is_invalid(), "';' was accepted as a delimiter: {err}");
}

// ports delim_test.go: TestEachHeaderHasItsOwnDelimiter
#[test]
fn each_header_has_its_own_delimiter() {
    let got = parse("outer[2|]:\n  - inner[2\t]: x,y\tz\n  - plain[2]: p|q,r\n").expect("parse");
    let want = object([(
        "outer",
        Value::Array(vec![
            object([("inner", Value::Array(vec!["x,y".into(), "z".into()]))]),
            object([("plain", Value::Array(vec!["p|q".into(), "r".into()]))]),
        ]),
    )]);
    assert_eq!(got, want);
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct IdName {
        id: i64 => json "id",
        name: String => json "name",
    }
}

// ports delim_test.go: TestRootArrays
#[test]
fn root_arrays() {
    let row = |a: (&str, i64), b: (&str, Value)| object([(a.0, Value::Int(a.1)), (b.0, b.1)]);
    let cases = [
        (
            "[3]: a,b,c\n",
            Value::Array(vec!["a".into(), "b".into(), "c".into()]),
        ),
        (
            "[2]{id,name}:\n  1,x\n  2,y\n",
            Value::Array(vec![
                row(("id", 1), ("name", "x".into())),
                row(("id", 2), ("name", "y".into())),
            ]),
        ),
        (
            "[2|]{a|b}:\n  1|2\n  3|4\n",
            Value::Array(vec![
                row(("a", 1), ("b", Value::Int(2))),
                row(("a", 3), ("b", Value::Int(4))),
            ]),
        ),
        (
            "[2]:\n  - x\n  - y\n",
            Value::Array(vec!["x".into(), "y".into()]),
        ),
        ("[0]:\n", Value::Array(vec![])),
    ];
    for (text, want) in cases {
        assert_eq!(
            parse(text).unwrap_or_else(|e| panic!("{text:?}: {e}")),
            want,
            "{text:?}"
        );
    }
    let rows: Vec<IdName> = decode("[2]{id,name}:\n  1,x\n  2,y\n").expect("decode into a slice");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].name, "y");
}

// ports delim_test.go: TestRootArrayRefusals
#[test]
fn root_array_refusals() {
    for text in [
        "[x]: 1\n",
        "[2: a,b\n",
        "[2]{a,b}:\n  1\n",
        "[2]: a\nextra: 1\n",
    ] {
        assert!(parse(text).is_err(), "{text:?} parsed");
    }
    assert!(
        decode_strict::<Value>("[3]: a,b\n").is_err(),
        "strict accepted a root array that miscounts"
    );
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct Z {
        z: f64 => json "z",
    }
}

// ports delim_test.go: TestNegativeZeroIsCanonical
#[test]
fn negative_zero_is_canonical() {
    let neg_zero = -0.0f64;
    let docs: Vec<Value> = vec![
        object([("z", Value::Float(neg_zero))]),
        object([("z", Value::Float32(neg_zero as f32))]),
        object([("z", Value::Number("-0".into()))]),
    ];
    for v in &docs {
        assert_eq!(encode(v).unwrap(), "z: 0\n", "{v:?}");
    }
    assert_eq!(encode(&Z { z: neg_zero }).unwrap(), "z: 0\n");
}

// ports delim_test.go: TestNonFiniteFloatsAreQuotedText
#[test]
fn non_finite_floats_are_quoted_text() {
    let got = encode(&object([
        ("a", Value::Float(f64::NAN)),
        ("b", Value::Float(f64::INFINITY)),
        ("c", Value::Float32(f32::NEG_INFINITY)),
    ]))
    .unwrap();
    assert_eq!(got, "a: \"NaN\"\nb: \"+Inf\"\nc: \"-Inf\"\n");
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct HoldsAny {
        a: Value => json "a",
    }
}

// ports delim_test.go: TestDecodeIntoAnInterfaceHoldingAPointer. A Go `any`
// holding a pointer is decoded THROUGH the pointer; a Value holds no pointers,
// so the document's value replaces what it held, as json does for an `any`
// holding anything else.
#[test]
fn decode_into_a_value_field_replaces_it() {
    let mut d = HoldsAny { a: Value::Int(5) };
    decode_into("a: 7\n", &mut d).unwrap();
    assert_eq!(d.a, Value::Float(7.0));
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    pub(crate) struct BenchFinding {
        pub(crate) id: i64 => json "id",
        pub(crate) severity: String => json "severity",
        pub(crate) file: String => json "file",
        pub(crate) line: i64 => json "line",
        pub(crate) score: f64 => json "score",
    }
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    pub(crate) struct BenchReport {
        pub(crate) findings: Vec<BenchFinding> => json "findings",
    }
}

/// bench_test.go: benchStructs.
pub(crate) fn bench_structs(n: usize) -> BenchReport {
    BenchReport {
        findings: (0..n)
            .map(|i| BenchFinding {
                id: i as i64,
                severity: ["low", "high", "medium"][i % 3].into(),
                file: format!("internal/pkg{}/file.go", i % 40),
                line: (i % 900) as i64,
                score: (i % 97) as f64 / 8.0,
            })
            .collect(),
    }
}

/// json.Marshal of benchStructs: fields in declaration order.
fn bench_json(r: &BenchReport) -> String {
    let rows: Vec<String> = r
        .findings
        .iter()
        .map(|f| {
            let mut score = String::new();
            crate::num::push_json_float(&mut score, f.score, false);
            format!(
                "{{\"id\":{},\"severity\":{},\"file\":{},\"line\":{},\"score\":{score}}}",
                f.id,
                json(&Value::from(f.severity.as_str())),
                json(&Value::from(f.file.as_str())),
                f.line
            )
        })
        .collect();
    format!("{{\"findings\":[{}]}}", rows.join(","))
}

// ports delim_test.go: TestTOONIsSmallerThanJSON
#[test]
fn toon_is_smaller_than_json() {
    let r = bench_structs(2000);
    let js = bench_json(&r);
    let comma = encode(&r).unwrap();
    let tab = encode_with(&r, Options { delimiter: '\t' }).unwrap();
    let ratio = |s: &str| s.len() as f64 / js.len() as f64;
    assert!(
        ratio(&comma) <= 0.52 && ratio(&tab) <= 0.52,
        "TOON is no longer about half the size of JSON: comma {:.2}, tab {:.2}",
        ratio(&comma),
        ratio(&tab)
    );
    assert_eq!(
        tab.len(),
        comma.len() + 1,
        "the only difference is the header declaring the tab"
    );
}

// ports delim_test.go: TestTabDelimiterSavesTheQuotesOnProse
#[test]
fn tab_delimiter_saves_the_quotes_on_prose() {
    let rows: Vec<Value> = (0..200)
        .map(|i| {
            object([
                ("id", Value::Int(i)),
                (
                    "summary",
                    Value::from("Checked the config, then restarted the worker"),
                ),
            ])
        })
        .collect();
    let doc = object([("steps", Value::Array(rows))]);
    let comma = encode(&doc).unwrap();
    let tab = encode_with(&doc, Options { delimiter: '\t' }).unwrap();
    assert_eq!(comma.len() - tab.len(), 2 * 200 - 1);
    assert!(!tab.contains('"'), "tab output still quotes something");
}
