// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Ports indent_test.go: a document's indentation unit is its own, and
//! consistency is still required.

use std::collections::BTreeMap;

use crate::{Error, Value, decode, parse};

type Doc = BTreeMap<String, Value>;

// ports indent_test.go: TestIndentUnitIsTheDocumentsOwn
#[test]
fn indent_unit_is_the_documents_own() {
    for (name, doc) in [
        ("two spaces", "outer:\n  key: value\nafter: tail\n"),
        ("three spaces", "outer:\n   key: value\nafter: tail\n"),
        ("four spaces", "outer:\n    key: value\nafter: tail\n"),
        ("eight spaces", "outer:\n        key: value\nafter: tail\n"),
        (
            "whole block shifted",
            "  outer:\n    key: value\n  after: tail\n",
        ),
        (
            "shifted by three, unit of three",
            "   outer:\n      key: value\n   after: tail\n",
        ),
    ] {
        let got: Doc = decode(doc).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(
            got["outer"].get("key"),
            Some(&Value::from("value")),
            "{name}"
        );
        assert_eq!(got["after"], Value::from("tail"), "{name}");
    }

    // whole_block_shifted_root_array
    let got = parse("  [2]: a,b\n").expect("parse");
    let items = got
        .as_array()
        .or_else(|| got.get("items").and_then(Value::as_array))
        .expect("a two-item root array");
    assert_eq!(items.len(), 2);
}

fn assert_syntax(name: &str, doc: &str) {
    match decode::<Value>(doc) {
        Ok(v) => panic!("{name}: accepted {doc:?} as {v:?}"),
        Err(Error::Syntax(_)) => {}
        Err(e) => panic!("{name}: got {e}, want a syntax error"),
    }
}

// ports indent_test.go: TestAnInconsistentIndentIsRefused
#[test]
fn an_inconsistent_indent_is_refused() {
    for (name, doc) in [
        ("steps 4 then 6", "a:\n    b:\n      c: 1\n"),
        ("steps 2 then 5", "a:\n  b:\n     c: 1\n"),
        ("sibling off the unit", "a:\n    b: 1\n      c: 2\nd: 3\n"),
        (
            "first line deeper than a later one",
            "    a: 1\n  b: 2\n       c: 3\n",
        ),
    ] {
        assert_syntax(name, doc);
    }
}

// ports indent_test.go: TestATwoLevelJumpKeepsTheEstablishedUnit
#[test]
fn a_two_level_jump_keeps_the_established_unit() {
    let got: Doc = decode("a:\n    b:\n        deep: 1\n").expect("decode");
    let b = got["a"].get("b").expect("a.b is not a mapping");
    assert_eq!(b.get("deep"), Some(&Value::Float(1.0)));
}

// ports indent_test.go: TestAFlatDocumentNeedsNoUnit
#[test]
fn a_flat_document_needs_no_unit() {
    let got: Doc = decode("a: 1\nb: 2\n").expect("decode");
    assert_eq!(got.len(), 2);
}

// ports indent_test.go: TestATabIsStillRefused
#[test]
fn a_tab_is_still_refused() {
    assert_syntax("tab", "outer:\n\tkey: value\n");
}

// ports indent_test.go: TestALevelSkipIsRefusedOnceTheUnitIsSet
#[test]
fn a_level_skip_is_refused_once_the_unit_is_set() {
    for (name, doc) in [
        ("value block skips a level", "x:\n  y: 1\nz:\n      w: 2\n"),
        ("array body skips a level", "x:\n  y: 1\nz[1]:\n      - a\n"),
    ] {
        assert_syntax(name, doc);
    }
}

// ports toon_test.go: TestMoreStructuralRefusals
#[test]
fn more_structural_refusals() {
    for (name, doc) in [
        (
            "dash item indented past its list",
            "a[2]:\n  - 1\n      - 2\n",
        ),
        (
            "duplicate key inside a dash item",
            "a[1]:\n  - x: 1\n    x: 2\n",
        ),
    ] {
        assert_syntax(name, doc);
    }
}

// ports toon_test.go: TestEveryEscape
#[test]
fn every_escape() {
    let got: Doc = decode("s: \"a\\bb\\fc\\u0041d\\/e\"\n").expect("decode");
    assert_eq!(got["s"], Value::from("a\u{8}b\u{c}cAd/e"));
    for bad in [
        "s: \"\\uZZZZ\"\n",
        "s: \"\\u00\"\n",
        "s: \"\\q\"\n",
        "s: \"abc\\\"\n",
    ] {
        assert!(decode::<Doc>(bad).is_err(), "accepted {bad:?}");
    }
    // A lone surrogate is not a character: U+FFFD, as Go's WriteRune writes.
    let got: Doc = decode("s: \"\\ud800\"\n").expect("decode");
    assert_eq!(got["s"], Value::from("\u{FFFD}"));
}

// ports toon_test.go: TestADeclaredCountWithNoBodyIsRefusedOnlyByStrict
#[test]
fn a_declared_count_with_no_body_is_refused_only_by_strict() {
    decode::<Value>("a[2]:\n").expect("Decode should take the values over the count");
    match crate::decode_strict::<Value>("a[2]:\n") {
        Err(Error::Syntax(_)) => {}
        other => panic!("got {other:?}, want a syntax error"),
    }
}
