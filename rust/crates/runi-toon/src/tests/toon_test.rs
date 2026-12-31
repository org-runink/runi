// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Ports toon_test.go.

use std::collections::BTreeMap;

use crate::encode::Encoder;
use crate::num::could_be_number;
use crate::{
    Error, FromToon, Map, Number, ToToon, Value, decode, decode_strict, encode, object, parse,
    toon_struct,
};

type Doc = BTreeMap<String, Value>;

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct ShapePart {
        sku: String => json "sku",
        qty: i64 => json "qty",
    }
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct ShapeStep {
        label: String => json "label",
        done: bool => json "done",
    }
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct ShapeNested {
        depth: i64 => json "depth",
        // Go's `Flag *string` has no tag and maps by its field name.
        flag: Option<String>,
    }
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct Shape {
        name: String => json "name",
        tags: Vec<String> => json "tags",
        parts: Vec<ShapePart> => json "parts",
        steps: Vec<ShapeStep> => json "steps",
        nested: ShapeNested => json "nested",
    }
}

// ports toon_test.go: TestDecodeTheShapeTheFormatExistsFor
#[test]
fn decode_the_shape_the_format_exists_for() {
    let input = "name: \"a scalar\"
tags[3]: red,green,blue
parts[2]{sku,qty}:
  A-1,4
  B-2,9
steps:
  - label: \"first\"
    done: true
  - label: \"second\"
    done: false
nested:
  depth: 2
  flag: null
";
    let got: Shape = decode(input).expect("decode");
    assert_eq!(got.name, "a scalar");
    assert_eq!(got.tags, ["red", "green", "blue"]);
    assert_eq!(got.parts.len(), 2);
    assert_eq!(got.parts[0].sku, "A-1");
    assert_eq!(got.parts[1].qty, 9);
    assert_eq!(got.steps.len(), 2);
    assert_eq!(got.steps[0].label, "first");
    assert!(!got.steps[1].done);
    assert_eq!(got.nested.depth, 2);
    assert_eq!(got.nested.flag, None);
}

// ports toon_test.go: TestDecodeAcceptsACodeFence
#[test]
fn decode_accepts_a_code_fence() {
    for input in [
        "```toon\nk: 1\n```",
        "```\nk: 1\n```",
        "\n\n```toon\nk: 1\n```\n\n",
        "k: 1\n",
    ] {
        let got: Doc = decode(input).unwrap_or_else(|e| panic!("{input:?}: {e}"));
        assert_eq!(got["k"], Value::Float(1.0), "{input:?}");
    }
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct OnlyF {
        f: Vec<String> => json "f",
    }
}

// ports toon_test.go: TestDecodeTakesTheValuesOverTheCount
#[test]
fn decode_takes_the_values_over_the_count() {
    let got: OnlyF = decode("f[5]: a,b,c\n").expect("decode");
    assert_eq!(
        got.f,
        ["a", "b", "c"],
        "want the three values that are there"
    );
    let err = decode_strict::<OnlyF>("f[5]: a,b,c\n").expect_err("strict accepted a miscount");
    assert_eq!(err.syntax().map(|s| s.line), Some(1), "{err}");
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct Sops {
        sops: Vec<String> => json "sops",
    }
}

// ports toon_test.go: TestQuotedCommasAreNotSeparators
#[test]
fn quoted_commas_are_not_separators() {
    let got: Sops = decode("sops[2]: \"Verify, then approve\",\"Audit\"\n").expect("decode");
    assert_eq!(got.sops.len(), 2);
    assert_eq!(got.sops[0], "Verify, then approve");
}

// ports toon_test.go: TestEmptyArraysAreNotFailures
#[test]
fn empty_arrays_are_not_failures() {
    for input in ["rules[0]:\n", "objects[0]{label,material}:\n"] {
        let got: Doc = decode(input).unwrap_or_else(|e| panic!("{input:?}: {e}"));
        for v in got.values() {
            assert_eq!(*v, Value::Array(vec![]), "{input:?}");
        }
    }
}

// ports toon_test.go: TestScalarTypes
#[test]
fn scalar_types() {
    let got: Doc =
        decode("i: 42\nf: 1.5\nt: true\nf2: false\nn: null\nbare: hello\nempty:\nneg: -7\n")
            .expect("decode");
    let want = [
        ("i", Value::Float(42.0)),
        ("f", Value::Float(1.5)),
        ("t", Value::Bool(true)),
        ("f2", Value::Bool(false)),
        ("n", Value::Null),
        ("bare", Value::from("hello")),
        ("empty", Value::Null),
        ("neg", Value::Float(-7.0)),
    ];
    for (k, w) in want {
        assert_eq!(got[k], w, "{k}");
    }
}

// ports toon_test.go: TestEscapes
#[test]
fn escapes() {
    let got: Doc = decode("s: \"a\\\"b\\\\c\\nd\\te\\u0041\"\n").expect("decode");
    assert_eq!(got["s"], Value::from("a\"b\\c\nd\teA"));
}

// ports toon_test.go: TestStructuralErrorsAreRefused
#[test]
fn structural_errors_are_refused() {
    let cases = [
        ("row with the wrong column count", "p[2]{a,b}:\n  1,2,3\n"),
        ("indent that matches no block", "a: 1\n    b: 2\n"),
        ("tab indent", "a:\n\tb: 2\n"),
        ("unterminated string", "s: \"never closed\n"),
        ("no colon", "just some prose\n"),
        ("array length is not a number", "a[x]: 1\n"),
        ("array declaration missing bracket", "a[2: 1\n"),
        ("tabular with no fields", "a[1]{}:\n  1\n"),
        ("bad escape", "s: \"a\\qb\"\n"),
        ("trailing backslash", "s: \"a\\\"\n"),
        ("short unicode escape", "s: \"a\\u12\"\n"),
        ("duplicate key", "a: 1\na: 2\n"),
        ("empty key", ": 1\n"),
        ("list where a key belongs", "a: 1\n- 2\n"),
    ];
    for (name, input) in cases {
        let err = decode::<Doc>(input).expect_err(name);
        let se = err
            .syntax()
            .unwrap_or_else(|| panic!("{name}: {err} is not a syntax error"));
        assert!(se.line >= 1, "{name}: line {}", se.line);
        assert!(se.to_string().contains("toon: line"), "{name}: {se}");
    }
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct RtMeta {
        depth: i64 => json "depth",
        ok: bool => json "ok",
    }
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct RtDoc {
        name: String => json "name",
        tags: Vec<String> => json "tags",
        parts: Vec<ShapePart> => json "parts",
        meta: RtMeta => json "meta",
    }
}

// ports toon_test.go: TestRoundTrip
#[test]
fn round_trip() {
    let input = RtDoc {
        name: "with, a comma".into(),
        tags: vec!["a".into(), "b".into()],
        parts: vec![
            ShapePart {
                sku: "A-1".into(),
                qty: 4,
            },
            ShapePart {
                sku: "B-2".into(),
                qty: 9,
            },
        ],
        meta: RtMeta { depth: 3, ok: true },
    };
    let text = encode(&input).expect("encode");
    let back: RtDoc = decode(&text).unwrap_or_else(|e| panic!("decode {text:?}: {e}"));
    assert_eq!(back, input, "{text}");
    assert!(
        text.contains("parts[2]{qty,sku}:"),
        "uniform objects were not written as rows:\n{text}"
    );
}

// ports toon_test.go: TestEncodeQuotesWhatWouldReadBackWrong
#[test]
fn encode_quotes_what_would_read_back_wrong() {
    for s in [
        "", "true", "false", "null", "42", "1.5", " padded ", "a,b", "a\"b", "a:b", "a\nb",
        "- dash",
    ] {
        let m: BTreeMap<String, String> = [("k".to_string(), s.to_string())].into();
        let text = encode(&m).expect("encode");
        let back: BTreeMap<String, String> =
            decode(&text).unwrap_or_else(|e| panic!("{text:?}: {e}"));
        assert_eq!(back["k"], s, "via {:?}", text.trim());
    }
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct Unmarshalable {
        f: f64,
    }
}

// ports toon_test.go: TestEncodeRefusesABareScalar (a Go chan, which json
// cannot marshal, becomes a typed NaN, which neither can)
#[test]
fn encode_refuses_a_bare_scalar() {
    assert!(
        encode(&42i64).is_err(),
        "encoded a bare scalar as a document"
    );
    assert!(
        encode(&Unmarshalable { f: f64::NAN }).is_err(),
        "encoded an unmarshalable value"
    );
}

// ports toon_test.go: TestParseWithoutAType
#[test]
fn parse_without_a_type() {
    let got = parse("a: 1\nb[2]: x,y\n").expect("parse");
    let m = got.as_object().expect("a map");
    assert_eq!(m["a"], Value::Int(1));
    assert_eq!(m["b"].as_array().map(<[Value]>::len), Some(2));
}

// ports toon_test.go: TestEmptyInput
#[test]
fn empty_input() {
    for input in ["", "\n\n", "```\n```"] {
        assert_eq!(
            parse(input).expect(input),
            Value::Object(Map::new()),
            "{input:?}"
        );
    }
}

// ports toon_test.go: TestEncodeNonUniformObjectsAsADashList
#[test]
fn encode_non_uniform_objects_as_a_dash_list() {
    let input = object([(
        "steps",
        Value::Array(vec![
            object([("label", Value::from("first")), ("done", Value::Bool(true))]),
            object([("label", Value::from("second"))]),
        ]),
    )]);
    let text = encode(&input).expect("encode");
    assert!(
        !text.contains('{'),
        "mixed shapes were written as rows:\n{text}"
    );
    assert!(text.contains("- "), "expected a dash list:\n{text}");
    let back: Doc = decode(&text).expect("decode");
    let steps = back["steps"].as_array().expect("steps");
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[0].get("label"), Some(&Value::from("first")));
    assert_eq!(steps[0].get("done"), Some(&Value::Bool(true)));
    assert_eq!(steps[1].get("label"), Some(&Value::from("second")));
}

// ports toon_test.go: TestEncodeNestedShapes
#[test]
fn encode_nested_shapes() {
    let item = |s: &str| object([("inner", object([("deep", Value::from(s))]))]);
    let input = object([("outer", Value::Array(vec![item("value"), item("other")]))]);
    let text = encode(&input).expect("encode");
    let back: Doc = decode(&text).expect("decode");
    let outer = back["outer"].as_array().expect("outer");
    assert_eq!(outer.len(), 2, "{text}");
    let deep = outer[0].get("inner").and_then(|i| i.get("deep"));
    assert_eq!(deep, Some(&Value::from("value")), "{text}");
}

// ports toon_test.go: TestEncodeEmptyShapes
#[test]
fn encode_empty_shapes() {
    let text = encode(&object([
        ("none", Value::Array(vec![])),
        ("blank", Value::Object(Map::new())),
    ]))
    .expect("encode");
    assert!(
        text.contains("none[0]:"),
        "empty array not declared:\n{text}"
    );
    let back: Doc = decode(&text).expect("decode");
    assert_eq!(back["none"], Value::Array(vec![]));
}

// ports toon_test.go: TestEncodeTopLevelList
#[test]
fn encode_top_level_list() {
    let row = |a: i64, b: i64| object([("a", Value::Int(a)), ("b", Value::Int(b))]);
    let text = encode(&Value::Array(vec![row(1, 2), row(3, 4)])).expect("encode");
    assert!(
        text.contains("items[2]{a,b}:"),
        "top-level list not named or not tabular:\n{text}"
    );
    let back: Doc = decode(&text).expect("decode");
    assert_eq!(back["items"].as_array().map(<[Value]>::len), Some(2));
}

// ports toon_test.go: TestEncodeScalarListsInline
#[test]
fn encode_scalar_lists_inline() {
    let text = encode(&object([(
        "tags",
        Value::Array(vec!["a".into(), "b".into(), "c".into()]),
    )]))
    .expect("encode");
    assert!(
        text.contains("tags[3]: a,b,c"),
        "scalar list not inline:\n{text}"
    );
}

// ports toon_test.go: TestEncodeListOfEmptyObjects
#[test]
fn encode_list_of_empty_objects() {
    let text = encode(&object([(
        "xs",
        Value::Array(vec![Value::Object(Map::new()), Value::Object(Map::new())]),
    )]))
    .expect("encode");
    assert!(
        !text.contains('{'),
        "empty objects were written as rows:\n{text}"
    );
}

// ports toon_test.go: TestDecodeTopLevelDashList
#[test]
fn decode_top_level_dash_list() {
    let got = parse("- 1\n- 2\n- three\n").expect("parse");
    let l = got.as_array().expect("a list");
    assert_eq!(l.len(), 3);
    assert_eq!(l[2], Value::from("three"));
}

// ports toon_test.go: TestDecodeDashItemWithIndentedBlock
#[test]
fn decode_dash_item_with_indented_block() {
    let got = parse("xs:\n  -\n    a: 1\n  -\n    a: 2\n").expect("parse");
    let xs = got.get("xs").and_then(Value::as_array).expect("xs");
    assert_eq!(xs.len(), 2);
    assert_eq!(xs[0].get("a"), Some(&Value::Int(1)));
}

// ports toon_test.go: TestArrayBodyMustBeListItems
#[test]
fn array_body_must_be_list_items() {
    assert!(
        decode::<Doc>("xs[1]:\n  a: 1\n").is_err(),
        "accepted a mapping as an array body"
    );
}

// ports toon_test.go: TestEncodeMixedList
#[test]
fn encode_mixed_list() {
    let text = encode(&object([(
        "xs",
        Value::Array(vec!["plain".into(), object([("k", Value::from("v"))])]),
    )]))
    .expect("encode");
    assert!(
        text.contains("- plain"),
        "scalar item not written with a dash:\n{text}"
    );
    let back: Doc = decode(&text).expect("decode");
    let xs = back["xs"].as_array().expect("xs");
    assert_eq!(xs.len(), 2);
    assert_eq!(xs[0], Value::from("plain"));
}

// ports toon_test.go: TestEncodeRejectsRowsWithAMissingField
#[test]
fn encode_rejects_rows_with_a_missing_field() {
    let text = encode(&object([(
        "xs",
        Value::Array(vec![
            object([("a", Value::Int(1)), ("b", Value::Int(2))]),
            object([("a", Value::Int(3)), ("c", Value::Int(4))]),
        ]),
    )]))
    .expect("encode");
    assert!(
        !text.contains('{'),
        "items with different fields were written as rows:\n{text}"
    );
}

// ports toon_test.go: TestEncodeNullAndBackslash
#[test]
fn encode_null_and_backslash() {
    let text = encode(&object([
        ("n", Value::Null),
        ("s", Value::from("back\\slash")),
    ]))
    .expect("encode");
    assert!(text.contains("n: null"), "nil not written as null:\n{text}");
    let back: Doc = decode(&text).expect("decode");
    assert_eq!(back["n"], Value::Null);
    assert_eq!(back["s"], Value::from("back\\slash"));
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct StringOpt {
        a: i64 => json "a,string",
    }
}

// ports toon_test.go: TestEncodeReportsAFailedConversion,
// TestUnreachableGuards (jsonToValue half), TestMarshalDocFailureIsReported
// and TestJSONToValueRejectsBrokenInput. Those exercise the hand-over to
// encoding/json that ",string" forces in Go; there is no JSON route here, so a
// ",string" field is refused outright, both ways, rather than half-handled.
#[test]
fn a_string_option_is_refused_not_half_handled() {
    assert!(matches!(
        encode(&StringOpt { a: 1 }),
        Err(Error::Unsupported(_))
    ));
    assert!(matches!(
        decode::<StringOpt>("a: 1\n"),
        Err(Error::Unsupported(_))
    ));
}

// ports toon_test.go: TestEncodeListOfLists
#[test]
fn encode_list_of_lists() {
    let grid = Value::Array(vec![
        Value::Array(vec![Value::Int(1), Value::Int(2)]),
        Value::Array(vec![Value::Int(3), Value::Int(4)]),
    ]);
    let text = encode(&object([("grid", grid)])).expect("encode");
    decode::<Doc>(&text).unwrap_or_else(|e| panic!("list-of-lists renders as:\n{text}\n{e}"));
}

// ports toon_test.go: TestNestedListsSurviveEncoding
#[test]
fn nested_lists_survive_encoding() {
    let n = |s: &str| Value::Number(s.into());
    let grid = Value::Array(vec![
        Value::Array(vec![n("1"), n("2")]),
        Value::Array(vec![n("3"), n("4")]),
    ]);
    let text = encode(&object([("grid", grid)])).expect("encode");
    let back: Doc = decode(&text).unwrap_or_else(|e| panic!("decode: {e}\n{text}"));
    let rows = back["grid"].as_array().expect("grid came back as a list");
    assert_eq!(rows.len(), 2, "{text}");
    for (i, row) in rows.iter().enumerate() {
        let cells = row
            .as_array()
            .unwrap_or_else(|| panic!("row {i} came back as {row:?}\n{text}"));
        assert_eq!(cells.len(), 2, "{text}");
    }
}

// ports toon_test.go: TestAnEmptyListInsideAListIsRefused
#[test]
fn an_empty_list_inside_a_list_is_refused() {
    let nested = object([("a", Value::Array(vec![Value::Array(vec![])]))]);
    assert!(encode(&nested).is_err(), "an empty nested list was encoded");
    let text = encode(&object([("a", Value::Array(vec![]))])).expect("encode");
    let back: Doc = decode(&text).expect("decode");
    assert_eq!(back["a"], Value::Array(vec![]));
}

// ports toon_test.go: TestAnEmptyObjectReadsBackAsNull
#[test]
fn an_empty_object_reads_back_as_null() {
    let text = encode(&object([("a", Value::Object(Map::new()))])).expect("encode");
    assert_eq!(text, "a:\n");
    let back: Doc = decode(&text).expect("decode");
    assert_eq!(back["a"], Value::Null);
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct Id64 {
        id: i64 => json "id",
    }
}

// ports toon_test.go: TestLargeIntegersNeedParseNotDecode
#[test]
fn large_integers_need_parse_not_decode() {
    const BIG: &str = "9007199254740993"; // 2^53 + 1
    let text = format!("id: {BIG}\n");
    let doc = parse(&text).expect("parse");
    assert_eq!(
        doc.get("id"),
        Some(&Value::Int(9_007_199_254_740_993)),
        "Parse keeps every digit"
    );
    let typed: Id64 = decode(&text).expect("decode");
    assert_eq!(
        typed.id.to_string(),
        BIG,
        "a typed destination is exact too"
    );
    let loose: Doc = decode(&text).expect("decode");
    match loose["id"] {
        Value::Float(f) => assert_ne!(format!("{f:.0}"), BIG, "expected a rounded float64"),
        ref other => panic!("expected a float64, got {other:?}"),
    }
}

// ports toon_test.go: TestATopLevelListGainsAnItemsKey
#[test]
fn a_top_level_list_gains_an_items_key() {
    let text = encode(&Value::Array(vec![object([(
        "id",
        Value::Number("1".into()),
    )])]))
    .expect("encode");
    let back: Value = decode(&text).unwrap_or_else(|e| panic!("decode: {e}\n{text}"));
    let m = back.as_object().expect("a top-level list decodes as a map");
    assert!(m.contains_key("items"), "want an \"items\" key, got {m:?}");
}

// ports toon_test.go: TestUnreachableGuards (formatScalar half) and
// TestFormatScalarRejectsUnmarshalableFloat: what has no TOON spelling is
// written as quoted text, never as something that reads back as structure.
#[test]
fn unreachable_guards_quote() {
    for v in [
        Value::Array(vec![Value::Int(1)]),
        Value::Object(Map::new()),
        Value::Float(f64::NAN),
    ] {
        let mut e = Encoder {
            out: String::new(),
            delim: b',',
        };
        e.write_scalar(&v);
        assert!(e.out.starts_with('"'), "{v:?} rendered as {:?}", e.out);
    }
}

// ports toon_test.go: TestNativeNumbersRenderLikeJSON (expected text is
// json.Marshal's, from Go 1.27)
#[test]
fn native_numbers_render_like_json() {
    let cases: Vec<(&str, Value, &str)> = vec![
        ("i", (-7i64).to_toon().unwrap(), "-7"),
        ("i8", (-8i8).to_toon().unwrap(), "-8"),
        ("i16", (-300i16).to_toon().unwrap(), "-300"),
        ("i32", (-70000i32).to_toon().unwrap(), "-70000"),
        ("i64", (-(1i64 << 40)).to_toon().unwrap(), "-1099511627776"),
        ("u", 7usize.to_toon().unwrap(), "7"),
        ("u8", 255u8.to_toon().unwrap(), "255"),
        ("u16", 65535u16.to_toon().unwrap(), "65535"),
        ("u32", (1u32 << 31).to_toon().unwrap(), "2147483648"),
        (
            "u64",
            (1u64 << 62).to_toon().unwrap(),
            "4611686018427387904",
        ),
        ("f32", 1.5f32.to_toon().unwrap(), "1.5"),
        ("f64", (-2.25f64).to_toon().unwrap(), "-2.25"),
        ("big", 1e21f64.to_toon().unwrap(), "1e+21"),
        ("small", 1e-7f64.to_toon().unwrap(), "1e-7"),
    ];
    for (k, v, want) in cases {
        let text = encode(&object([(k, v)])).expect("encode");
        assert_eq!(text.trim(), format!("{k}: {want}"), "{k}");
    }
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct Tagged {
        renamed: i64 => json "renamed",
        skipped: String => json "-",
    }
}

// ports toon_test.go: TestFastPathDeclinesNonGenericValues (the fast-path half
// is Go's genericTree, which has no analogue: a typed value always goes
// through ToToon)
#[test]
fn tags_are_applied() {
    let text = encode(&Tagged {
        renamed: 9,
        skipped: "hidden".into(),
    })
    .expect("encode");
    assert!(
        text.contains("renamed: 9"),
        "json tag not applied: {text:?}"
    );
    assert!(
        !text.contains("hidden"),
        "json:\"-\" field leaked: {text:?}"
    );
}

// ports toon_test.go: TestDecodeIntoEachGenericDestination
#[test]
fn decode_into_each_generic_destination() {
    const MAPPING: &str = "a: 1\nb: two\n";
    const LIST: &str = "- 1\n- 2\n";

    let got: Value = decode(MAPPING).expect("into any");
    assert_eq!(got.get("b"), Some(&Value::from("two")));
    assert_eq!(
        got.get("a"),
        Some(&Value::Float(1.0)),
        "a must come back as float64(1)"
    );

    let got: Vec<Value> = decode(LIST).expect("into []any");
    assert_eq!(got.len(), 2);
    assert_eq!(got[0], Value::Float(1.0));

    let err = decode::<Vec<Value>>(MAPPING).expect_err("a mapping decoded into a slice");
    assert!(matches!(err, Error::Type(_)), "{err}");
    let err = decode::<Doc>(LIST).expect_err("a list decoded into a map");
    assert!(matches!(err, Error::Type(_)), "{err}");
}

// ports toon_test.go: TestWriteScalarCoversEveryKind
#[test]
fn write_scalar_covers_every_kind() {
    let cases: Vec<(Value, &str)> = vec![
        (Value::Null, "null"),
        (Value::Bool(true), "true"),
        (Value::Bool(false), "false"),
        (Value::Int(0), "0"),
        (Value::Int(7), "7"),
        (Value::Int(-7), "-7"),
        (Value::Int(-128), "-128"),
        (Value::Int(32767), "32767"),
        (Value::Int(-2147483648), "-2147483648"),
        (Value::Int(i64::MAX), "9223372036854775807"),
        (Value::Int(i64::MIN), "-9223372036854775808"),
        (Value::from("plain"), "plain"),
        (Value::from("needs,quote"), "\"needs,quote\""),
        (Value::from(""), "\"\""),
        (Value::from("1.5"), "\"1.5\""),
        (Value::Uint(42), "42"),
        (Value::Float(2.5), "2.5"),
        (Value::from("with\nnewline"), "\"with\\nnewline\""),
        (Value::from("with\"quote"), "\"with\\\"quote\""),
        (Value::from("with\\backslash"), "\"with\\\\backslash\""),
        (Value::from("with\ttab"), "\"with\\ttab\""),
        (Value::from("with\rreturn"), "\"with\\rreturn\""),
    ];
    for (v, want) in cases {
        let mut e = Encoder {
            out: String::new(),
            delim: b',',
        };
        e.write_scalar(&v);
        assert_eq!(e.out, want, "{v:?}");
    }
}

// ports toon_test.go: TestCouldBeNumberFilter
#[test]
fn could_be_number_filter() {
    for s in [
        "0", "9", "-1", "+1", ".5", "Inf", "inf", "Infinity", "NaN", "nan",
    ] {
        assert!(could_be_number(s), "{s:?}");
    }
    for s in [
        "",
        "abc",
        "high",
        "internal/pkg1/file.go",
        "true",
        "e5",
        "x1",
        "/2",
        "I",
        "N",
        "info",
        "nope",
        "infinit",
    ] {
        assert!(!could_be_number(s), "{s:?}");
    }
}

// A typed destination behind a generic one: Number keeps digits, Vec<u8> is a
// list of numbers, and the merge helpers work through Box.
#[test]
fn number_and_box_destinations() {
    let mut n = Number::default();
    let mut cx = crate::Cx::new(false);
    n.merge_toon(Value::Int(9_007_199_254_740_993), &mut cx);
    assert_eq!(n.0, "9007199254740993");
    let mut b: Box<i64> = Box::new(0);
    b.merge_toon(Value::Int(5), &mut cx);
    assert_eq!(*b, 5);
    assert!(cx.finish().is_ok());
}
