// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::*;
use crate::fast::*;
use crate::json::{DecodeError, hex4, scan_number, skip_space};

/// The table of fast_test.go: TestFastPathAgreesWithEncodingJSON. Shared
/// with the Go-golden test (oracle.rs).
pub(crate) const MEMBER_SHAPES: &[(&str, &str)] = &[
    ("empty object", "{}"),
    (
        "all scalars",
        r#"{"s":"x","b":true,"i":-5,"i8":-128,"u":7,"u8":255,"f":1.5e3,"f32":0.25}"#,
    ),
    ("false", r#"{"b":false}"#),
    ("null member", r#"{"s":null,"i":null}"#),
    ("null over a value", r#"{"s":"kept","s":null}"#),
    ("unknown scalar", r#"{"other":"ignored","s":"x"}"#),
    (
        "unknown object",
        r#"{"other":{"a":[1,2,{"b":null}]},"s":"x"}"#,
    ),
    ("unknown array", r#"{"other":[],"s":"x"}"#),
    ("unknown bool", r#"{"other":true,"s":"x"}"#),
    ("unknown null", r#"{"other":null,"s":"x"}"#),
    ("unknown number", r#"{"other":-1.5e-3,"s":"x"}"#),
    ("duplicate key", r#"{"i":1,"i":2}"#),
    ("whitespace", "{ \"s\" : \"x\" , \"i\" : 1 }"),
    ("newlines", "{\n\t\"s\": \"x\"\n}"),
    ("prose around it", r#"Sure! {"s":"x"} Hope that helps."#),
    ("fenced", "```json\n{\"s\":\"x\"}\n```"),
    ("trailing prose", r#"{"s":"x"} and that is all"#),
    ("two values", r#"{"s":"first"} ... {"s":"second"}"#),
    // Shapes the fast path refuses and hands back.
    ("escape in value", r#"{"s":"say \"hi\""}"#),
    ("escape in key", r#"{"s":"x"}"#),
    ("unicode escape", r#"{"s":"é"}"#),
    ("nested for a field", r#"{"list":[1,2],"s":"x"}"#),
    ("object for a field", r#"{"any":{"deep":1},"s":"x"}"#),
    ("case-variant key", r#"{"S":"x"}"#),
    ("number for string", r#"{"s":1}"#),
    ("string for number", r#"{"i":"1"}"#),
    ("bool for string", r#"{"s":true}"#),
    ("number for bool", r#"{"b":1}"#),
    ("fraction for int", r#"{"i":1.5}"#),
    ("exponent for int", r#"{"i":1e2}"#),
    ("int overflow", r#"{"i8":300}"#),
    ("uint overflow", r#"{"u8":300}"#),
    ("negative uint", r#"{"u":-1}"#),
    ("huge int", r#"{"i":123456789012345678901234567890}"#),
    ("huge float", r#"{"f":1e400}"#),
    ("float32 overflow", r#"{"f32":1e300}"#),
    ("nineteen digits", r#"{"i":1234567890123456789}"#),
    ("twenty digits", r#"{"u":12345678901234567890}"#),
    ("min int64", r#"{"i":-9223372036854775808}"#),
    ("max int64 plus one", r#"{"i":9223372036854775808}"#),
    ("minus zero", r#"{"f":-0.0}"#),
    ("ignored field", r#"{"-":"x","s":"y"}"#),
    ("tagged option", r#"{"opt":"x"}"#),
    ("untagged field", r#"{"Bare":"x"}"#),
    ("unexported name", r#"{"tiny":5,"s":"x"}"#),
    // Malformed: both paths must refuse.
    ("trailing comma", r#"{"s":"x",}"#),
    ("missing colon", r#"{"s" "x"}"#),
    ("missing comma", r#"{"s":"x" "i":1}"#),
    ("unquoted key", r#"{s:"x"}"#),
    ("single quotes", r#"{'s':'x'}"#),
    ("cut off", r#"{"s":"x""#),
    ("cut mid key", r#"{"s"#),
    ("cut after colon", r#"{"s":"#),
    ("bad literal", r#"{"b":tru}"#),
    ("bad null", r#"{"s":nul}"#),
    ("control character", "{\"s\":\"a\tb\"}"),
    ("bad escape", r#"{"s":"a\qb"}"#),
    ("short unicode", r#"{"s":"\u00"}"#),
    ("bad unicode", r#"{"s":"\u00zz"}"#),
    ("escape at end", r#"{"s":"a\"#),
    ("leading zero", r#"{"i":01}"#),
    ("leading plus", r#"{"i":+1}"#),
    ("bare dot", r#"{"f":.5}"#),
    ("trailing dot", r#"{"f":1.}"#),
    ("empty exponent", r#"{"f":1e}"#),
    ("exponent sign", r#"{"f":1e+}"#),
    ("lone minus", r#"{"i":-}"#),
    ("not a value", r#"{"s":%}"#),
    ("junk after member", r#"{"s":"x";"i":1}"#),
];

// ports fast_test.go: TestFastPathAgreesWithEncodingJSON
#[test]
fn fast_path_agrees_with_encoding_json() {
    for (_, text) in MEMBER_SHAPES {
        let _ = both_ways::<Scalars>(text);
    }
}

// ports fast_test.go: TestFastPathValues
#[test]
fn fast_path_values() {
    let mut got = Scalars::default();
    let text = r#"Here: {"s":"ok","b":true,"i":-5,"i8":-128,"u":7,"u8":255,"f":2.5,"f32":0.5}"#;
    assert!(fast_path(text, &mut got), "the fast path declined");
    let want = Scalars {
        s: "ok".into(),
        b: true,
        i: -5,
        i8: -128,
        u: 7,
        u8: 255,
        f: 2.5,
        f32: 0.5,
        ..Scalars::default()
    };
    assert_eq!(got, want);
}

// ports fast_test.go: TestFastPathCopiesStrings
// Go must copy the span or every decoded string keeps the whole reply alive.
// A Rust String always owns its bytes; the check that it is a copy rather
// than the reply's memory is that its buffer lies outside the reply's.
#[test]
fn fast_path_copies_strings() {
    let reply = "prose ".repeat(200) + r#"{"s":"small"}"#;
    let mut got = Scalars::default();
    assert!(fast_path(&reply, &mut got));
    assert_eq!(got.s, "small");
    let r = reply.as_ptr() as usize..reply.as_ptr() as usize + reply.len();
    assert!(
        !r.contains(&(got.s.as_ptr() as usize)),
        "the value is the reply's memory"
    );
}

/// Go's counted: an UnmarshalJSON of its own, deliberately not what a plain
/// decode gives. The Rust form is a hand-written Decode.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Counted {
    n: i64,
}

impl Decode for Counted {
    fn decode(&mut self, p: &mut Parser<'_>) -> Result<(), DecodeError> {
        let mut n = 0i64;
        n.decode(p)?;
        self.n = n + 100;
        Ok(())
    }
}

#[derive(Debug, Default)]
struct Holder {
    c: Counted,
    s: String,
}

impl Object for Holder {
    const FIELDS: &'static [&'static str] = &["c", "s"];
    fn field(&mut self, i: usize) -> Slot<'_> {
        match i {
            0 => Slot::Other(&mut self.c),
            _ => Slot::Str(&mut self.s),
        }
    }
}

/// Go's embedded struct lifts `A` into the outer one. Rust has no
/// embedding; the analogue is a schema that lists the inner field as its
/// own.
#[derive(Debug, Default)]
struct Embedded {
    a: i64,
}

#[derive(Debug, Default)]
struct Outer {
    inner: Embedded,
    b: i64,
}

impl Object for Outer {
    const FIELDS: &'static [&'static str] = &["A", "b"];
    fn field(&mut self, i: usize) -> Slot<'_> {
        match i {
            0 => Slot::I64(&mut self.inner.a),
            _ => Slot::I64(&mut self.b),
        }
    }
}

/// Go's `json:"a,string"`: a number carried in a string. The Rust form is a
/// field type with a decoder of its own.
#[derive(Debug, Default)]
struct StringInt(i64);

impl Decode for StringInt {
    fn decode(&mut self, p: &mut Parser<'_>) -> Result<(), DecodeError> {
        if p.null()? {
            return Ok(());
        }
        self.0 = p.string()?.parse().map_err(|_| DecodeError::Type)?;
        Ok(())
    }
}

#[derive(Debug, Default)]
struct Opt {
    a: StringInt,
}

impl Object for Opt {
    const FIELDS: &'static [&'static str] = &["a"];
    fn field(&mut self, _: usize) -> Slot<'_> {
        Slot::Other(&mut self.a)
    }
}

macro_rules! one_field {
    ($name:ident, $key:expr) => {
        #[derive(Debug, Default)]
        struct $name {
            a: i64,
        }
        impl Object for $name {
            const FIELDS: &'static [&'static str] = &[$key];
            fn field(&mut self, _: usize) -> Slot<'_> {
                Slot::I64(&mut self.a)
            }
        }
    };
}

one_field!(Greek, "Ωmega");
one_field!(Odd, "a b");
one_field!(Blank, "A");

#[derive(Debug, Default)]
struct Dup {
    a: i64,
    b: i64,
}

impl Object for Dup {
    const FIELDS: &'static [&'static str] = &["x", "x"];
    fn field(&mut self, i: usize) -> Slot<'_> {
        if i == 0 {
            Slot::I64(&mut self.a)
        } else {
            Slot::I64(&mut self.b)
        }
    }
}

#[derive(Debug)]
struct Wide {
    f: [i64; 33],
}

impl Default for Wide {
    fn default() -> Self {
        Wide { f: [0; 33] }
    }
}

impl Object for Wide {
    const FIELDS: &'static [&'static str] = &[
        "F01", "F02", "F03", "F04", "F05", "F06", "F07", "F08", "F09", "F10", "F11", "F12", "F13",
        "F14", "F15", "F16", "F17", "F18", "F19", "F20", "F21", "F22", "F23", "F24", "F25", "F26",
        "F27", "F28", "F29", "F30", "F31", "F32", "F33",
    ];
    fn field(&mut self, i: usize) -> Slot<'_> {
        Slot::I64(&mut self.f[i])
    }
}

// ports fast_test.go: TestFastPathDeclinesAndStillDecodes
#[test]
fn fast_path_declines_and_still_decodes() {
    // not a struct
    both_ways::<std::collections::BTreeMap<String, i64>>(r#"{"a":1}"#).expect("map");
    both_ways::<Json>(r#"{"a":1}"#).expect("any");
    both_ways::<Vec<i64>>("[1,2]").expect("list");
    // embedded field
    both_ways::<Outer>(r#"{"A":1,"b":2}"#).expect("embedded");
    // string option
    both_ways::<Opt>(r#"{"a":"12"}"#).expect("string option");
    // two fields one name: neither answers to it, and the fast path declines
    const { assert!(!Dup::FAST) };
    both_ways::<Dup>(r#"{"x":1}"#).expect("two fields one name");
    let mut d = Dup::default();
    decode(r#"{"x":1}"#, &mut d).expect("dup");
    assert_eq!((d.a, d.b), (0, 0), "a doubly-listed name answered to a key");
    // unicode field name, a tag needing encoding/json's rules
    const { assert!(!Greek::FAST && !Odd::FAST) };
    both_ways::<Greek>(r#"{"Ωmega":1}"#).expect("unicode name");
    both_ways::<Odd>(r#"{"a b":1}"#).expect("odd tag");
    both_ways::<Blank>(r#"{"A":1}"#).expect("empty tag name");
    // custom unmarshaler, and a field with one
    let mut c = Counted::default();
    decode(r#"{"a":1}"#, &mut c).expect_err("an object is not an int");
    let _ = both_ways::<Counted>(r#"{"a":1}"#);
    both_ways::<Counted>("1").expect("custom");
    decode("1", &mut c).expect("custom");
    assert_eq!(c.n, 101, "the custom decoder did not run");
    both_ways::<Holder>(r#"{"c":1,"s":"x"}"#).expect("field with custom");
    both_ways::<Holder>(r#"{"s":"x"}"#).expect("field with custom");
    // Go's fast path skips null for such a field, while UnmarshalJSON("null")
    // runs on the general path (here: n = 100). The Rust fast path declines
    // null for every field it does not fill, so the two agree.
    both_ways::<Holder>(r#"{"c":null,"s":"x"}"#).expect("null for a custom field");
    // too many fields
    const { assert!(!Wide::FAST) };
    const { assert!(Scalars::FAST && Card::FAST) };
    both_ways::<Wide>(r#"{"F01":1}"#).expect("wide");
    // too many members
    let many = |member: &str| format!("{{{}}}", vec![member; MAX_FAST_ASSIGN + 2].join(","));
    for member in [r#""i":1"#, r#""s":"x""#, r#""b":true"#, r#""f":1.5"#] {
        let text = many(member);
        let mut v = Scalars::default();
        assert!(
            !fast_path(&text, &mut v),
            "the fast path held more than it may"
        );
        both_ways::<Scalars>(&text).expect("many members");
    }
    // deeper than the fast path walks
    let deep = "[".repeat(MAX_FAST_DEPTH + 2) + &"]".repeat(MAX_FAST_DEPTH + 2);
    both_ways::<Scalars>(&format!(r#"{{"other":{deep},"s":"x"}}"#)).expect("deep");
    // an array comes first
    let _ = both_ways::<Scalars>(r#"[{"s":"in a list"}]"#);
    both_ways::<Scalars>(r#"[1,2] then {"s":"x"}"#).expect("array first");
    // no object at all
    let _ = both_ways::<Scalars>("nothing here");
    let _ = both_ways::<Scalars>("");
}

// ports fast_test.go: TestFastPathThroughDecodeOne
#[test]
fn fast_path_through_decode_one() {
    let mut v = Scalars::default();
    assert_eq!(decode_one(r#"the answer: {"s":"x","i":3}"#, &mut v), Ok(()));
    assert!(v.s == "x" && v.i == 3);
    let mut v2 = Scalars::default();
    assert!(matches!(
        decode_one(r#"{"s":"a"} or {"s":"b"}"#, &mut v2),
        Err(Error::Ambiguous(_))
    ));
    assert_eq!(
        v2,
        Scalars::default(),
        "destination written before refusing"
    );
    let mut v3 = Scalars::default();
    assert_eq!(decode_one(r#"[{"s":"inside"}]"#, &mut v3), Ok(()));
    assert_eq!(v3.s, "inside");
}

// ports fast_test.go: TestFastPathIsNotTakenByDecodeStrict
#[test]
fn fast_path_is_not_taken_by_decode_strict() {
    let mut v = Scalars::default();
    assert_eq!(
        decode_strict(r#"{"s":"x","other":1}"#, &mut v),
        Err(Error::NoJson)
    );
    assert_eq!(decode_strict(r#"{"s":"x"}"#, &mut v), Ok(()));
    assert_eq!(v.s, "x");
}

// ports fast_test.go: TestOrdinaryReplyTakesTheFastPath (the "taken" half;
// the bytes half is in tests/alloc.rs, which counts allocations)
#[test]
fn ordinary_reply_takes_the_fast_path() {
    let reply = "Sure — here is the result you asked for.\n\n```json\n".to_owned()
        + r#"{"id":7,"verdict":"pass","score":0.37,"notes":"line 7 of the reply"}"#
        + "\n```\n\nLet me know if you need anything else.";
    let mut direct = BenchVerdict::default();
    assert!(
        fast_path(&reply, &mut direct),
        "the fast path declined an ordinary model reply"
    );
    let want = BenchVerdict {
        id: 7,
        verdict: "pass".into(),
        score: 0.37,
        notes: "line 7 of the reply".into(),
    };
    assert_eq!(direct, want);
}

/// randMember: a JSON value drawn towards the ones that decide something.
pub(crate) fn rand_member(r: &mut Rng, depth: usize) -> String {
    match r.int_n(12) {
        0 => "null".into(),
        1 => "true".into(),
        2 => "false".into(),
        3 => [
            "0",
            "-0",
            "1",
            "-1",
            "127",
            "128",
            "255",
            "256",
            "-128",
            "-129",
            "1.5",
            "1e2",
            "1e400",
            "-1e-3",
            "9223372036854775807",
            "9223372036854775808",
            "-9223372036854775808",
            "12345678901234567890",
            "01",
            "1.",
            ".5",
            "+1",
            "1e",
        ][r.int_n(23)]
        .into(),
        4..=6 => format!("\"{}\"", property::rand_string(r)),
        7 => format!(
            "\"{}\"",
            [r#"a\"b"#, "é", r"\q", r"\\", "\x01", r"\u00"][r.int_n(6)]
        ),
        8 if depth > 0 => format!(
            "[{},{}]",
            rand_member(r, depth - 1),
            rand_member(r, depth - 1)
        ),
        9 if depth > 0 => format!(r#"{{"k":{}}}"#, rand_member(r, depth - 1)),
        8 | 9 => "1".into(),
        10 => "[]".into(),
        _ => "{}".into(),
    }
}

// ports fast_test.go: TestPropertyFastPathMatchesEncodingJSON
#[test]
fn property_fast_path_matches_encoding_json() {
    let mut r = Rng(53);
    let keys = [
        "s", "b", "i", "i8", "u", "u8", "f", "f32", "list", "any", "S", "I", "opt", "Bare",
        "other", "", "-", "tiny", r"opt",
    ];
    for _ in 0..4000 {
        let mut b = String::from("{");
        for _ in 0..r.int_n(5) {
            if b.len() > 1 {
                b.push(',');
            }
            b.push('"');
            b.push_str(keys[r.int_n(keys.len())]);
            b.push_str("\":");
            b.push_str(&rand_member(&mut r, 2));
        }
        b.push('}');
        let text = property::rand_string(&mut r) + &b + &property::rand_string(&mut r);
        let _ = both_ways::<Scalars>(&text);
    }
}

// ports fast_test.go: FuzzFastPath (seed corpus + generated inputs). Go's
// seed with a raw 0xff byte has no Rust form: a &str is always UTF-8.
#[test]
fn fuzz_fast_path() {
    let seeds = [
        r#"{"s":"x"}"#,
        r#"prose {"i":1} prose"#,
        r#"{"s":"é"}"#,
        r#"{"S":1}"#,
        r#"{"other":{"a":[1,{"b":2}]},"b":true}"#,
        "{",
        "{}",
        r#"[{"s":"x"}]"#,
        r#"{"i":1e2}"#,
        r#"{"f":1.5}"#,
        "{\"s\":\"\x01\"}",
    ];
    for s in seeds {
        let _ = both_ways::<Scalars>(s);
        let _ = both_ways::<Json>(s);
    }
    let pieces = [
        "{", "}", "[", "]", "\"", ":", ",", "\"s\"", "\"i\"", "\"f32\"", "1", "-0", "1e9", "true",
        "null", "\"x\"", " ", "\\", "é",
    ];
    let mut r = Rng(0xfa57);
    for _ in 0..3000 {
        let s: String = (0..r.int_n(16))
            .map(|_| pieces[r.int_n(pieces.len())])
            .collect();
        let _ = both_ways::<Scalars>(&s);
        let _ = both_ways::<Json>(&s);
    }
}

// ports fast_test.go: TestParserEdges
#[test]
fn parser_edges() {
    assert_eq!(scan_number(b"", 0), None, "an empty number was accepted");
    assert_eq!(
        skip_value(b"1", 0, MAX_FAST_DEPTH + 1),
        None,
        "nesting past the limit was accepted"
    );
    assert_eq!(skip_value(b"", 0, 0), None, "an empty value was accepted");
    for s in [
        "[1",
        "[1,",
        "[1 2]",
        "[,]",
        r#"{"a":1"#,
        r#"{"a""#,
        r#"{"a":"#,
        r#"{"a":1 2}"#,
        "{1:2}",
        "{\"a\x01\":1}",
        "[[1]",
        "[tru]",
        "[fals]",
        "[nul]",
        r#"{"a":tru}"#,
    ] {
        assert_eq!(
            skip_value(s.as_bytes(), 0, 0),
            None,
            "skip_value accepted {s:?}"
        );
    }
    for s in [
        "[]",
        "[1,2]",
        r#"[[1],{"a":[true,false,null]}]"#,
        "{}",
        r#"{"a" : 1 , "b" : "c"}"#,
        r#""x""#,
        "-1.5e+3",
        "0",
    ] {
        assert_eq!(
            skip_value(s.as_bytes(), 0, 0),
            Some(s.len()),
            "skip_value({s:?})"
        );
    }
    assert!(hex4(b"00ff") && hex4(b"AbCd") && !hex4(b"00g0"), "hex4");
    assert!(
        !plain_name("") && plain_name("a_b-c.d9") && !plain_name("a b"),
        "plain_name"
    );
    assert_eq!(skip_space(b"   ", 0), 3);
}

// ports fast_test.go: TestPropertyIntegerParsingMatchesStrconv
// The Rust standard library's integer parsing stands in for strconv.
#[test]
fn property_integer_parsing_matches_std() {
    let mut r = Rng(55);
    let lits = [
        "0",
        "-0",
        "1",
        "-1",
        "9",
        "10",
        "99",
        "100",
        "127",
        "128",
        "-128",
        "-129",
        "255",
        "256",
        "32767",
        "-32768",
        "65535",
        "2147483647",
        "-2147483648",
        "4294967295",
        "9223372036854775807",
        "-9223372036854775808",
        "9223372036854775808",
        "18446744073709551615",
        "18446744073709551616",
        "1234567890123456789",
        "12345678901234567890",
        "1.5",
        "1e2",
        "1E-2",
        "-1.5e+3",
        "0.0",
    ];
    for _ in 0..20_000 {
        let mut lit = lits[r.int_n(lits.len())].to_owned();
        if r.int_n(4) == 0 {
            lit = "9".repeat(1 + r.int_n(22));
            if r.int_n(2) == 0 {
                lit = format!("-{lit}");
            }
        }
        if scan_number(lit.as_bytes(), 0) != Some(lit.len()) {
            continue;
        }
        let want_i = [
            lit.parse::<i8>().ok().map(i64::from),
            lit.parse::<i16>().ok().map(i64::from),
            lit.parse::<i32>().ok().map(i64::from),
            lit.parse::<i64>().ok(),
        ];
        let want_u = [
            lit.parse::<u8>().ok().map(u64::from),
            lit.parse::<u16>().ok().map(u64::from),
            lit.parse::<u32>().ok().map(u64::from),
            lit.parse::<u64>().ok(),
        ];
        for (k, bits) in [8, 16, 32, 64].into_iter().enumerate() {
            assert_eq!(
                parse_int(&lit, bits),
                want_i[k],
                "parse_int({lit:?}, {bits})"
            );
            assert_eq!(
                parse_uint(&lit, bits),
                want_u[k],
                "parse_uint({lit:?}, {bits})"
            );
        }
    }
}

// ports fast_test.go: TestFloatBitsRoundTrip
#[test]
fn float_bits_round_trip() {
    for f in [0.0, -0.0, 1.5, f64::MAX, f64::from_bits(1)] {
        assert_eq!(f64::from_bits(f.to_bits()).to_bits(), f.to_bits());
    }
}
