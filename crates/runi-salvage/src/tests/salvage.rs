// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use std::collections::BTreeMap;

use super::*;

fn card(title: &str, impact: f64) -> Card {
    Card {
        title: title.into(),
        impact,
    }
}

// ports salvage_test.go: TestDecodeRealisticReplies
#[test]
fn decode_realistic_replies() {
    let want = card("Reroute lane 4", 1200.0);
    for (name, reply) in [
        ("bare", r#"{"title":"Reroute lane 4","impact":1200}"#),
        (
            "fenced",
            "```json\n{\"title\":\"Reroute lane 4\",\"impact\":1200}\n```",
        ),
        (
            "fence, no tag",
            "```\n{\"title\":\"Reroute lane 4\",\"impact\":1200}\n```",
        ),
        (
            "preamble",
            "Sure! Here is the card:\n{\"title\":\"Reroute lane 4\",\"impact\":1200}",
        ),
        (
            "closing remark",
            "{\"title\":\"Reroute lane 4\",\"impact\":1200}\nLet me know if you need more.",
        ),
        (
            "brace in prose",
            "Use {braces} carefully. {\"title\":\"Reroute lane 4\",\"impact\":1200}",
        ),
        (
            "brace in string",
            "Result: {\"title\":\"Reroute lane 4\",\"impact\":1200,\"note\":\"} not the end {\"}",
        ),
        (
            "escaped quote",
            r#"{"title":"Reroute lane 4","impact":1200,"note":"say \"}\" twice"}"#,
        ),
        (
            "surrounding ws",
            "\n\t  {\"title\":\"Reroute lane 4\",\"impact\":1200}  \n",
        ),
    ] {
        let mut got = Card::default();
        assert_eq!(decode(reply, &mut got), Ok(()), "{name}");
        assert_eq!(got, want, "{name}");
    }
}

// ports salvage_test.go: TestDecodeSkipsValuesThatDoNotFit
#[test]
fn decode_skips_values_that_do_not_fit() {
    let reply = r#"First the scores: [1, 2, 3]. Then {"impact": "high"} (wrong type), then {"title":"B","impact":7}."#;
    let mut got = Card::default();
    assert_eq!(decode(reply, &mut got), Ok(()));
    assert_eq!(got, card("B", 7.0));
    let mut nums: Vec<i64> = Vec::new();
    assert_eq!(decode(reply, &mut nums), Ok(()));
    assert_eq!(nums, [1, 2, 3]);
}

// ports salvage_test.go: TestDecodeReplacesOnlyOnSuccess
#[test]
fn decode_replaces_only_on_success() {
    let mut got = card("kept", 1.0);
    assert_eq!(decode(r#"{"title": 5}"#, &mut got), Err(Error::NoJson));
    assert_eq!(
        got,
        card("kept", 1.0),
        "a failed decode changed the destination"
    );
    assert_eq!(decode(r#"{"title":"new"}"#, &mut got), Ok(()));
    assert_eq!(got, card("new", 0.0), "success must replace, not merge");
}

// ports salvage_test.go: TestDecodeStrictRejectsOtherShapes
#[test]
fn decode_strict_rejects_other_shapes() {
    let reply = r#"{"title":"x","impact":1,"severity":"high"} {"title":"y","impact":2}"#;
    let (mut loose, mut strict) = (Card::default(), Card::default());
    assert!(
        decode(reply, &mut loose).is_ok() && loose.title == "x",
        "decode ignores unknown fields"
    );
    assert!(
        decode_strict(reply, &mut strict).is_ok() && strict.title == "y",
        "strict must skip the value with an unknown field"
    );
    assert_eq!(
        decode_strict(r#"{"other":1}"#, &mut strict),
        Err(Error::NoJson)
    );
}

// ports salvage_test.go: TestDecodeDoesNotRepair
#[test]
fn decode_does_not_repair() {
    for (name, reply) in [
        ("trailing comma", r#"{"title":"x","impact":1,}"#),
        ("single quotes", r#"{'title':'x'}"#),
        ("unquoted key", r#"{title:"x"}"#),
        ("comment", r#"{"title":"x" /* note */}"#),
        ("cut off", r#"Here: {"title":"x","impact":"#),
        ("no json", "I could not produce a card for this."),
        ("empty", ""),
    ] {
        let mut got = Card::default();
        assert_eq!(
            decode(reply, &mut got),
            Err(Error::NoJson),
            "{name}: {got:?}"
        );
    }
}

// ports salvage_test.go: TestDecodeNeedsAPointer
// Go refuses nil, a struct value and a nil pointer at run time. The Rust
// signature takes `&mut T`, so every one of those is a compile error; the
// doctest below is the check:
//
// ```compile_fail
// let c = runi_salvage::Json::Null;
// runi_salvage::decode(r#"{"title":"x"}"#, c).unwrap();
// ```
// (crate-level doctest `needs_a_mutable_reference` in lib.rs.)
#[test]
fn decode_needs_a_pointer() {
    let mut v = Json::Null;
    assert_eq!(decode(r#"{"title":"x"}"#, &mut v), Ok(()));
}

// ports salvage_test.go: TestDecodeTrailingDataGoesToTheCandidate
#[test]
fn decode_trailing_data_goes_to_the_candidate() {
    let mut got: BTreeMap<String, i64> = BTreeMap::new();
    assert_eq!(decode(r#"{"a":1} and also {"b":2}"#, &mut got), Ok(()));
    assert!(got["a"] == 1 && got.len() == 1, "{got:?}");
}

// ports salvage_test.go: TestCandidates
#[test]
fn candidates_() {
    let text = "a {\"x\":{\"y\":[1,{\"z\":2}]}} b [3,4] c {unclosed d \"{\" {\"s\":\"]\"}";
    // "{unclosed" never closes, so it swallows the rest of the text,
    // INCLUDING the balanced {"s":"]"} inside it.
    assert_eq!(candidates(text), [r#"{"x":{"y":[1,{"z":2}]}}"#, "[3,4]"]);
    assert!(candidates("no brackets at all").is_empty());
}

// ports salvage_test.go: TestFirst
#[test]
fn first_() {
    assert_eq!(first("x {bad} [1,2] {\"a\":1}"), Some("[1,2]"));
    assert_eq!(first("{bad} {also: bad}"), None);
}

/// Arbitrary text never panics, every candidate is a substring that opens
/// and closes with a matching pair, and decode never panics.
fn fuzz_candidates_one(s: &str) {
    for c in candidates(s) {
        assert!(
            s.contains(c) && c.len() >= 2,
            "candidate {c:?} is not a substring"
        );
        let b = c.as_bytes();
        let (o, e) = (b[0], b[b.len() - 1]);
        assert!(
            (o == b'{' && e == b'}') || (o == b'[' && e == b']'),
            "candidate {c:?}"
        );
    }
    let mut v = Json::Null;
    let _ = decode(s, &mut v);
}

// ports salvage_test.go: FuzzCandidates (seed corpus + generated inputs)
#[test]
fn fuzz_candidates() {
    for s in [
        "",
        "{",
        "}",
        "{\"a\":\"}\"}",
        "[[[]]",
        "x {\"a\":[1,2]} y",
        "\"\\\"{",
        "{\"a\":\"\\\\\"}",
    ] {
        fuzz_candidates_one(s);
    }
    let alphabet: Vec<char> = "{}[]\":,\\ abtrue0-1.eé\n".chars().collect();
    let mut r = Rng(0xca1d);
    for _ in 0..3000 {
        let s: String = (0..r.int_n(40))
            .map(|_| alphabet[r.int_n(alphabet.len())])
            .collect();
        fuzz_candidates_one(&s);
    }
}
