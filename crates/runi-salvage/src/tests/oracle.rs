// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Goldens from the Go package itself (salvage.Decode, Go 1.27): each
//! member shape of fast_test.go's table, and a few more, decoded into the
//! same struct by Go and by this crate, with the outcome and every field
//! printed the same way. bothWays only proves the two Rust paths agree; this
//! proves they agree with Go.

use super::fast::MEMBER_SHAPES;
use super::*;

/// Extra cases, beyond Go's table, aimed at encoding/json's own rules.
const EXTRA: &[(&str, &str)] = &[
    ("x surrogate pair", r#"{"s":"😀"}"#),
    ("x lone high", r#"{"s":"a\ud83db"}"#),
    ("x lone low", r#"{"s":"\ude00A"}"#),
    ("x high then bmp", r#"{"s":"\ud83dA"}"#),
    ("x escaped key", r#"{"opt":"y"}"#),
    ("x fold key", r#"{"OPT":"y","bare":"z"}"#),
    ("x list null", r#"{"list":[1],"list":null}"#),
    ("x any null", r#"{"any":[1],"any":null}"#),
    ("x any number", r#"{"any":1e400}"#),
    ("x neg zero uint", r#"{"u":-0}"#),
    ("x list dup", r#"{"list":[1,2,3],"list":[9]}"#),
    ("x tiny float", r#"{"f":1e-400}"#),
    ("x i8 neg edge", r#"{"i8":-129}"#),
    ("x list bad elem", r#"{"list":[1,"a"]}"#),
    ("x any nested", r#"{"any":{"b":[true,null,"q"],"a":-2.5}}"#),
    ("x singleton", r#"[{"s":"inside"}]"#),
    ("x scalar text", r#""just a string""#),
    ("x number text", "42"),
];

/// Go's output, one line per case: `case "<name>" err` or
/// `case "<name>" ok <fields>`.
const GO: &str = r#"
case "all scalars" ok S="x" B=true I=-5 I8=-128 U=7 U8=255 F=4097700000000000 F32=3e800000 List=[] Any=null Opt="" Bare=""
case "bad escape" err
case "bad literal" err
case "bad null" err
case "bad unicode" err
case "bare dot" err
case "bool for string" err
case "case-variant key" ok S="x" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "control character" err
case "cut after colon" err
case "cut mid key" err
case "cut off" err
case "duplicate key" ok S="" B=false I=2 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "empty exponent" err
case "empty object" ok S="" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "escape at end" err
case "escape in key" ok S="x" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "escape in value" ok S="say \"hi\"" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "exponent for int" err
case "exponent sign" err
case "false" ok S="" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "fenced" ok S="x" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "float32 overflow" err
case "fraction for int" err
case "huge float" err
case "huge int" err
case "ignored field" ok S="y" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "int overflow" err
case "junk after member" err
case "leading plus" err
case "leading zero" err
case "lone minus" err
case "max int64 plus one" err
case "min int64" ok S="" B=false I=-9223372036854775808 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "minus zero" ok S="" B=false I=0 I8=0 U=0 U8=0 F=8000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "missing colon" err
case "missing comma" err
case "negative uint" err
case "nested for a field" ok S="x" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[1 2] Any=null Opt="" Bare=""
case "newlines" ok S="x" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "nineteen digits" ok S="" B=false I=1234567890123456789 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "not a value" err
case "null member" ok S="" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "null over a value" ok S="kept" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "number for bool" err
case "number for string" err
case "object for a field" ok S="x" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any={"deep":1} Opt="" Bare=""
case "prose around it" ok S="x" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "short unicode" err
case "single quotes" err
case "string for number" err
case "tagged option" ok S="" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="x" Bare=""
case "trailing comma" err
case "trailing dot" err
case "trailing prose" ok S="x" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "twenty digits" ok S="" B=false I=0 I8=0 U=12345678901234567890 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "two values" ok S="first" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "uint overflow" err
case "unexported name" ok S="x" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "unicode escape" ok S="é" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "unknown array" ok S="x" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "unknown bool" ok S="x" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "unknown null" ok S="x" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "unknown number" ok S="x" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "unknown object" ok S="x" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "unknown scalar" ok S="x" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "unquoted key" err
case "untagged field" ok S="" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare="x"
case "whitespace" ok S="x" B=false I=1 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "x any nested" ok S="" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any={"a":-2.5,"b":[true,null,"q"]} Opt="" Bare=""
case "x any null" ok S="" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "x any number" err
case "x escaped key" ok S="" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="y" Bare=""
case "x fold key" ok S="" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="y" Bare="z"
case "x high then bmp" ok S="�A" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "x i8 neg edge" err
case "x list bad elem" err
case "x list dup" ok S="" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[9] Any=null Opt="" Bare=""
case "x list null" ok S="" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "x lone high" ok S="a�b" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "x lone low" ok S="�A" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "x neg zero uint" err
case "x number text" err
case "x scalar text" err
case "x singleton" err
case "x surrogate pair" ok S="😀" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
case "x tiny float" ok S="" B=false I=0 I8=0 U=0 U8=0 F=0000000000000000 F32=00000000 List=[] Any=null Opt="" Bare=""
"#;

/// The Go test program's show(): the same fields, printed the same way.
fn show(v: &Scalars) -> String {
    let list: Vec<String> = v.list.iter().map(i64::to_string).collect();
    format!(
        "S={:?} B={} I={} I8={} U={} U8={} F={:016x} F32={:08x} List=[{}] Any={} Opt={:?} Bare={:?}",
        v.s,
        v.b,
        v.i,
        v.i8,
        v.u,
        v.u8,
        v.f.to_bits(),
        v.f32.to_bits(),
        list.join(" "),
        v.any.to_json(),
        v.opt,
        v.bare
    )
}

#[test]
fn decode_matches_go() {
    let mut seen = 0;
    for (name, text) in MEMBER_SHAPES.iter().chain(EXTRA) {
        let key = format!("case {name:?} ");
        let line = GO
            .lines()
            .find(|l| l.starts_with(&key))
            .unwrap_or_else(|| panic!("no Go golden for {name}"));
        let want = &line[key.len()..];
        for fast in [true, false] {
            let mut v = Scalars::default();
            let got = match decode_with(text, &mut v, false, fast) {
                Ok(()) => format!("ok {}", show(&v)),
                Err(_) => "err".to_owned(),
            };
            assert_eq!(got, want, "{name} (fast path {fast}) for {text:?}");
        }
        seen += 1;
    }
    assert_eq!(
        seen,
        GO.lines().filter(|l| l.starts_with("case ")).count(),
        "a Go golden has no case here"
    );
}

/// Decode into `any`, Go's goldens: (text, decodes, Go's json.Marshal of it).
#[test]
fn decode_any_matches_go() {
    for (text, ok, want) in [
        (r#"{"a":1}"#, true, r#"{"a":1}"#),
        (r#"[1,"x",{"b":null}]"#, true, r#"[1,"x",{"b":null}]"#),
        (
            r#"{"k":{"z":1,"a":[]}} trailing"#,
            true,
            r#"{"k":{"a":[],"z":1}}"#,
        ),
        ("true", true, "true"),
        (r#" "s" "#, true, r#""s""#),
        (r#"{"a":1e400}"#, false, "null"),
    ] {
        let mut v = Json::Null;
        assert_eq!(decode(text, &mut v).is_ok(), ok, "{text:?}");
        assert_eq!(v.to_json(), want, "{text:?}");
    }
}
