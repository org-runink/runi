// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Cross-implementation goldens: the Go package's own output (Go 1.27.4,
//! runi commit 4f50fd3) for one document that reaches every writer branch, in
//! all three delimiters, and its Parse of three awkward inputs, as
//! json.Marshal printed them. The Rust writer must produce the same bytes and
//! the Rust reader the same tree.

use crate::tests::util::json;
use crate::{Map, Options, Value, encode_with, object, parse};

const GO: [&str; 5] = [
    "empty: \"\"\nmixed[5]:\n  - plain\n  - k: v\n    sub:\n      a: 1\n  -\n    - 1\n    - 2\n  -\n    - x: 1\n  -\nname: \"a, b: c\"\nnested:\n  deep:\n    k: null\n    list[0]:\n  obj:\nnums[10]: -7,9223372036854775808,1.5,1e+21,1e-7,0.1,0,12.50,0,123456789.125\nplain: hello world\nrows[2]{id,note,ok}:\n  1,\"Verify, then approve\",true\n  2,ship|it,false\nweird[2]: \"NaN\",\"-Inf\"\nwords[11]: \"true\",\"12\",1e400,\"0x1p-2\",\"inf\",info,\"- x\",\" pad\",naïve,\"tab\\there\",pipe|x\n",
    "empty: \"\"\nmixed[5\t]:\n  - plain\n  - k: v\n    sub:\n      a: 1\n  -\n    - 1\n    - 2\n  -\n    - x: 1\n  -\nname: \"a, b: c\"\nnested:\n  deep:\n    k: null\n    list[0]:\n  obj:\nnums[10\t]: -7\t9223372036854775808\t1.5\t1e+21\t1e-7\t0.1\t0\t12.50\t0\t123456789.125\nplain: hello world\nrows[2\t]{id\tnote\tok}:\n  1\tVerify, then approve\ttrue\n  2\tship|it\tfalse\nweird[2\t]: \"NaN\"\t\"-Inf\"\nwords[11\t]: \"true\"\t\"12\"\t1e400\t\"0x1p-2\"\t\"inf\"\tinfo\t\"- x\"\t\" pad\"\tnaïve\t\"tab\\there\"\tpipe|x\n",
    "empty: \"\"\nmixed[5|]:\n  - plain\n  - k: v\n    sub:\n      a: 1\n  -\n    - 1\n    - 2\n  -\n    - x: 1\n  -\nname: \"a, b: c\"\nnested:\n  deep:\n    k: null\n    list[0]:\n  obj:\nnums[10|]: -7|9223372036854775808|1.5|1e+21|1e-7|0.1|0|12.50|0|123456789.125\nplain: hello world\nrows[2|]{id|note|ok}:\n  1|Verify, then approve|true\n  2|\"ship|it\"|false\nweird[2|]: \"NaN\"|\"-Inf\"\nwords[11|]: \"true\"|\"12\"|1e400|\"0x1p-2\"|\"inf\"|info|\"- x\"|\" pad\"|naïve|\"tab\\there\"|\"pipe|x\"\n",
    "{\"a\":{\"b\":[{\"x\":1,\"y\":\"q|r\"},{\"x\":-350,\"y\":null}],\"c\":\"é\\n\"},\"d\":[\"x y\",2,\"\"],\"e\":[[1,\"two\"],{\"k\":\"v\",\"m\":{\"n\":16}}]}",
    "[{\"a\":1000,\"b\":\"1e400\"},{\"a\":5,\"b\":0}]",
];

fn doc() -> Value {
    let s = |x: &str| Value::from(x);
    object([
        ("name", s("a, b: c")),
        ("plain", s("hello world")),
        ("empty", s("")),
        (
            "words",
            Value::Array(
                [
                    "true",
                    "12",
                    "1e400",
                    "0x1p-2",
                    "inf",
                    "info",
                    "- x",
                    " pad",
                    "naïve",
                    "tab\there",
                    "pipe|x",
                ]
                .into_iter()
                .map(Value::from)
                .collect(),
            ),
        ),
        (
            "nums",
            Value::Array(vec![
                Value::Int(-7),
                Value::Uint(1 << 63),
                Value::Float(1.5),
                Value::Float(1e21),
                Value::Float(1e-7),
                Value::Float32(0.1),
                Value::Number("-0".into()),
                Value::Number("12.50".into()),
                Value::Float(-0.0),
                Value::Float(123456789.125),
            ]),
        ),
        (
            "nested",
            object([
                (
                    "deep",
                    object([("k", Value::Null), ("list", Value::Array(vec![]))]),
                ),
                ("obj", Value::Object(Map::new())),
            ]),
        ),
        (
            "rows",
            Value::Array(vec![
                object([
                    ("id", Value::Int(1)),
                    ("note", s("Verify, then approve")),
                    ("ok", Value::Bool(true)),
                ]),
                object([
                    ("id", Value::Int(2)),
                    ("note", s("ship|it")),
                    ("ok", Value::Bool(false)),
                ]),
            ]),
        ),
        (
            "mixed",
            Value::Array(vec![
                s("plain"),
                object([("k", s("v")), ("sub", object([("a", Value::Int(1))]))]),
                Value::Array(vec![Value::Int(1), Value::Int(2)]),
                Value::Array(vec![object([("x", Value::Int(1))])]),
                Value::Object(Map::new()),
            ]),
        ),
        (
            "weird",
            Value::Array(vec![
                Value::Float(f64::NAN),
                Value::Float(f64::NEG_INFINITY),
            ]),
        ),
    ])
}

#[test]
fn encode_matches_go_byte_for_byte() {
    for (i, d) in [',', '\t', '|'].into_iter().enumerate() {
        let got = encode_with(&doc(), Options { delimiter: d }).unwrap();
        assert_eq!(got, GO[i], "delimiter {d:?}");
    }
}

#[test]
fn parse_matches_go() {
    let inputs = [
        "```toon\n  a:\n    b[2|]{x|y}:\n      1|\"q|r\"\n      -3.5e2|null\n    c: \"\\u00e9\\n\"\n  d[3\t]: x y\t 2 \t\"\"\n  e:\n    -\n      - 1\n      - two\n    - k: v\n      m:\n        n: 0x10p0\n```",
        "[2]{a,b}:\n  1_000,1e400\n  +5,-0\n",
    ];
    for (i, text) in inputs.iter().enumerate() {
        let got = parse(text).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(json(&got), GO[3 + i], "{text:?}");
    }
    // Go printed this one with %#v, as json.Marshal refuses infinities.
    let got =
        parse("x: Infinity\ny: -inf\nz: +NaN\nw: 18446744073709551616\nv: 9223372036854775807\n")
            .unwrap();
    let want = object([
        ("v", Value::Int(i64::MAX)),
        ("w", Value::Float(1.844_674_407_370_955_2e19)),
        ("x", Value::Float(f64::INFINITY)),
        ("y", Value::Float(f64::NEG_INFINITY)),
        ("z", Value::from("+NaN")),
    ]);
    assert_eq!(got, want);
}
