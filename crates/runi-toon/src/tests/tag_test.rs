// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Ports tag_test.go: a struct tagged for TOON and nothing else maps by its
//! DECLARED name; a json tag wins when both are present.

use std::collections::BTreeMap;

use crate::{Value, decode, encode, toon_struct};

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct ToonOnly {
        current_thought_field: String => toon "current_thought",
        has_action_field: bool => toon "has_action",
        final_result: BTreeMap<String, Value> => toon "final_result_json",
    }
}

// ports tag_test.go: TestAToonTagMapsWhenThereIsNoJSONTag
#[test]
fn a_toon_tag_maps_when_there_is_no_json_tag() {
    let doc = "current_thought: thinking\nhas_action: true\nfinal_result_json:\n  k: v\n";
    let got: ToonOnly = decode(doc).expect("decode");
    assert_eq!(got.current_thought_field, "thinking");
    assert!(got.has_action_field);
    assert_eq!(got.final_result.get("k"), Some(&Value::from("v")));
}

// ports tag_test.go: TestAToonTaggedStructRoundTrips
#[test]
fn a_toon_tagged_struct_round_trips() {
    let input = ToonOnly {
        current_thought_field: "x".into(),
        has_action_field: true,
        ..ToonOnly::default()
    };
    let text = encode(&input).expect("encode");
    let back: ToonOnly = decode(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
    assert_eq!(back.current_thought_field, "x", "{text:?}");
    assert!(back.has_action_field, "{text:?}");
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct Both {
        v: String => json "from_json" toon "from_toon",
    }
}

// ports tag_test.go: TestAJSONTagWinsOverAToonTag
#[test]
fn a_json_tag_wins_over_a_toon_tag() {
    let by_json: Both = decode("from_json: yes\n").expect("decode");
    assert_eq!(by_json.v, "yes", "the json tag must win");
    // A SEPARATE destination, so the check cannot read its own earlier result.
    if let Ok(by_toon) = decode::<Both>("from_toon: yes\n") {
        assert_ne!(
            by_toon.v, "yes",
            "the toon name was accepted although a json tag is present"
        );
    }
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    #[allow(non_snake_case)]
    struct EmptyJson {
        V: String => json "" toon "from_toon",
    }
}

// ports tag_test.go: TestAnEmptyJSONTagDoesNotFallThroughToToon
#[test]
fn an_empty_json_tag_does_not_fall_through_to_toon() {
    // With json "" the name is invalid, so the field maps by its own name.
    let got: EmptyJson = decode("V: yes\n").expect("decode");
    assert_eq!(got.V, "yes", "an empty json tag maps by field name");
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    #[allow(non_snake_case)]
    struct Skipped {
        kept: String => toon "kept",
        Ignored: String => toon "-",
    }
}

// ports tag_test.go: TestAToonDashSkipsTheField
#[test]
fn a_toon_dash_skips_the_field() {
    let got: Skipped = decode("kept: a\nIgnored: b\n").expect("decode");
    assert_eq!(got.kept, "a");
    assert_eq!(got.Ignored, "", "toon \"-\" must skip");
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct Opt {
        v: String => toon "v,omitempty",
    }
}

// ports tag_test.go: TestToonTagOptionsParse
#[test]
fn toon_tag_options_parse() {
    let text = encode(&Opt::default()).expect("encode");
    assert_eq!(
        text, "",
        "omitempty from a toon tag left the empty field in"
    );
    let back: Opt = decode(&text).expect("decode");
    assert_eq!(back, Opt::default());
}
