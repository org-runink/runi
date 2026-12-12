// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::*;

// ports coverage_test.go: TestScanMismatchedNesting
#[test]
fn scan_mismatched_nesting() {
    let (vals, truncated) = scan(r#"prefix {"a": [}]} suffix"#);
    assert!(vals.is_empty(), "values = {vals:?}");
    assert!(truncated);
}

// ports coverage_test.go: TestScanStrayCloser
#[test]
fn scan_stray_closer() {
    let (vals, truncated) = scan(r#"a } b ] c {"ok":1}"#);
    assert!(vals.len() == 1 && vals[0].json == r#"{"ok":1}"#, "{vals:?}");
    assert!(!truncated, "a stray closer is not truncation");
}

// ports coverage_test.go: TestScanUnterminatedString
#[test]
fn scan_unterminated_string() {
    assert!(scan(r#"{"a":1} then "oops"#).1);
}

// ports coverage_test.go: TestScanOffsets
#[test]
fn scan_offsets() {
    let text = r#"xx {"a":1} yy"#;
    let (vals, _) = scan(text);
    assert_eq!(vals.len(), 1);
    assert_eq!(&text[vals[0].start..vals[0].end], vals[0].json);
    assert_eq!(vals[0].start, 3);
}

// ports coverage_test.go: TestScanEscapedQuote
#[test]
fn scan_escaped_quote() {
    let (vals, truncated) = scan(r#"{"a":"he said \"{\" to me"}"#);
    assert!(vals.len() == 1 && !truncated, "{vals:?} {truncated}");
}

// ports coverage_test.go: TestDecodeOne
#[test]
fn decode_one_() {
    // one value decodes
    let mut v = Verdict::default();
    assert_eq!(
        decode_one(r#"here it is: {"findings":["a","b"]}"#, &mut v),
        Ok(())
    );
    assert_eq!(v.findings.len(), 2);

    // truncated is refused: the outer object never closes, and the fragment
    // inside it has no findings key at all.
    let mut v = Verdict::default();
    assert_eq!(
        decode_one(
            r#"{"findings": [{"file": "a.go", "summary": "races"}"#,
            &mut v
        ),
        Err(Error::Truncated)
    );
    assert!(
        v.findings.is_empty(),
        "destination was written despite the error"
    );

    // two answers are refused
    let mut v = Verdict::default();
    assert!(matches!(
        decode_one(
            r#"{"findings":["a"]} ... on reflection: {"findings":[]}"#,
            &mut v
        ),
        Err(Error::Ambiguous(_))
    ));

    // nothing decodes
    let mut v = Verdict::default();
    assert_eq!(
        decode_one("no json here at all", &mut v),
        Err(Error::NoJson)
    );

    // needs a pointer: Go refuses a value and a nil pointer at run time; the
    // Rust signature takes `&mut T`, so both are compile errors (see the
    // `compile_fail` doctest on the crate). The Option destination is Go's
    // pointer field, and decodes.
    let mut p: Option<Verdict> = None;
    assert_eq!(decode_one(r#"{"findings":[]}"#, &mut p), Ok(()));
    assert_eq!(p, Some(Verdict::default()));
}

// ports coverage_test.go: TestDecodeOneUnwrapsASingletonArray
#[test]
fn decode_one_unwraps_a_singleton_array() {
    let mut d = Doc::default();
    assert_eq!(decode_one(r#"[{"name":"invoice"}]"#, &mut d), Ok(()));
    assert_eq!(d.name, "invoice");
    let mut d2 = Doc::default();
    assert!(
        decode_one(r#"[{"name":"a"},{"name":"b"}]"#, &mut d2).is_err(),
        "a two-element array was silently unwrapped"
    );
    let mut list: Vec<Doc> = Vec::new();
    assert_eq!(decode_one(r#"[{"name":"invoice"}]"#, &mut list), Ok(()));
    assert_eq!(list.len(), 1);
}

// ports coverage_test.go: TestDecodeOneLeavesTheDestinationAloneOnEveryError
// The destination is PRE-FILLED: a zero value that stayed zero would pass
// whether or not anything was written.
#[test]
fn decode_one_leaves_the_destination_alone_on_every_error() {
    let sentinel = Verdict {
        findings: vec!["untouched".into()],
        note: "untouched".into(),
    };
    for (name, text, want) in [
        (
            "ambiguous",
            r#"{"findings":["a"]} and later {"findings":["b","c"]}"#,
            Error::Ambiguous(2),
        ),
        (
            "truncated",
            r#"{"findings": [{"file":"a.go"}"#,
            Error::Truncated,
        ),
        ("no json", "nothing here", Error::NoJson),
    ] {
        let mut got = sentinel.clone();
        assert_eq!(decode_one(text, &mut got), Err(want), "{name}");
        assert_eq!(got, sentinel, "destination was written on {name}");
    }
    // And on success it IS written.
    let mut got = sentinel.clone();
    assert_eq!(
        decode_one(r#"{"findings":["real"],"note":"real"}"#, &mut got),
        Ok(())
    );
    assert!(got.note == "real" && got.findings == ["real"], "{got:?}");
}

// The error messages are the Go package's, word for word.
#[test]
fn error_messages_match_go() {
    assert_eq!(
        Error::NoJson.to_string(),
        "salvage: no JSON value in the text decoded into the destination"
    );
    assert_eq!(
        Error::Truncated.to_string(),
        "salvage: the text is truncated"
    );
    assert_eq!(
        Error::Ambiguous(2).to_string(),
        "salvage: more than one value decodes into the destination: 2 of them"
    );
}
