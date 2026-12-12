// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Ports bm25_test.go and example_test.go.

use std::sync::Arc;

use crate::testutil::{stop, upper_fields};
use crate::{Document, Index, Options, simple_tokenise};

pub(crate) fn corpus() -> Vec<Document> {
    vec![
        Document::new("a", "the cat sat on the mat"),
        Document::new("b", "the dog sat on the log"),
        Document::new("c", "cats and dogs living together"),
        Document::new(
            "d",
            "a treatise on the feeding habits of the domestic cat, at length, covering the cat in detail",
        ),
        Document::new("e", "quantum chromodynamics"),
    ]
}

// ports bm25_test.go: TestSearchRanksTheObviousAnswerFirst
#[test]
fn search_ranks_the_obvious_answer_first() {
    let ix = Index::new(&corpus(), Options::default());
    let got = ix.search("cat", 0);
    assert!(
        !got.is_empty(),
        "no results for a term that is in the corpus"
    );
    assert!(
        got[0].id == "a" || got[0].id == "d",
        "top hit for \"cat\" = {:?}",
        got[0].id
    );
    assert!(
        got.iter().all(|r| r.id != "e"),
        "a document sharing no terms was returned"
    );
}

// ports bm25_test.go: TestRarerTermsOutrankCommonOnes
#[test]
fn rarer_terms_outrank_common_ones() {
    let ix = Index::new(&corpus(), Options::default());
    let rare = ix.search("quantum", 1);
    let common = ix.search("the", 1);
    assert!(!rare.is_empty() && !common.is_empty());
    assert!(
        rare[0].score > common[0].score,
        "rare {} common {}",
        rare[0].score,
        common[0].score
    );
}

fn padded() -> Vec<Document> {
    vec![
        Document::new("short", "widget"),
        Document::new("long", format!("widget {}", "filler ".repeat(200))),
    ]
}

// ports bm25_test.go: TestLengthNormalisationPenalisesPadding
#[test]
fn length_normalisation_penalises_padding() {
    let ix = Index::new(&padded(), Options::default());
    let got = ix.search("widget", 0);
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].id, "short", "the shorter document must rank higher");
}

// ports bm25_test.go: TestBZeroDisablesLengthNormalisation
#[test]
fn b_zero_disables_length_normalisation() {
    let docs = padded();
    let ix = Index::new(
        &docs,
        Options {
            no_length_norm: true,
            ..Options::default()
        },
    );
    let got = ix.search("widget", 0);
    assert_eq!(got.len(), 2);
    assert!(
        (got[0].score - got[1].score).abs() <= 1e-12,
        "{} vs {}",
        got[0].score,
        got[1].score
    );

    // And the default value must NOT disable it: that was a real bug.
    let def = Index::new(&docs, Options::default());
    let dg = def.search("widget", 0);
    assert!(
        (dg[0].score - dg[1].score).abs() >= 1e-9,
        "Options::default() disabled length normalisation"
    );
}

// ports bm25_test.go: TestIDFNeverGoesNegative
#[test]
fn idf_never_goes_negative() {
    let docs: Vec<Document> = (0..10)
        .map(|i| Document::new(char::from(b'a' + i).to_string(), "ubiquitous term here"))
        .collect();
    let ix = Index::new(&docs, Options::default());
    assert!(ix.idf("ubiquitous") >= 0.0);
    for r in ix.search("ubiquitous", 0) {
        assert!(r.score >= 0.0, "document {:?} scored {}", r.id, r.score);
    }
}

// ports bm25_test.go: TestTermsExplainTheScore
#[test]
fn terms_explain_the_score() {
    let ix = Index::new(&corpus(), Options::default());
    let got = ix.search("cat mat", 0);
    assert!(!got.is_empty());
    let top = &got[0];
    assert!(!top.terms.is_empty(), "a result must be explainable");
    let mut sum = 0.0;
    for &(term, c) in &top.terms {
        assert!(term == "cat" || term == "mat", "Terms contains {term:?}");
        sum += c;
    }
    assert!((sum - top.score).abs() <= 1e-9);
}

// ports bm25_test.go: TestTopKAndOrderingAreStable
#[test]
fn top_k_and_ordering_are_stable() {
    let ix = Index::new(&corpus(), Options::default());
    let all = ix.search("the", 0);
    let top2 = ix.search("the", 2);
    assert_eq!(top2.len(), 2);
    for i in 0..2 {
        assert_eq!(
            top2[i].id, all[i].id,
            "top-k disagrees with the full ranking at {i}"
        );
    }
    assert_eq!(ix.search("the", 999).len(), all.len(), "oversized k");
    for _ in 0..20 {
        let again = ix.search("sat on", 0);
        let other = ix.search("sat on", 0);
        for j in 0..again.len() {
            assert_eq!(
                again[j].id, other[j].id,
                "ranking is not stable across calls"
            );
        }
    }
}

// ports bm25_test.go: TestEmptyCasesReturnNothing
#[test]
fn empty_cases_return_nothing() {
    let ix = Index::new(&corpus(), Options::default());
    assert!(ix.search("", 0).is_empty());
    assert!(ix.search("   !!! ", 0).is_empty());
    assert!(ix.search("zzzznotpresent", 0).is_empty());

    let empty = Index::new(&[], Options::default());
    assert_eq!(empty.len(), 0);
    assert!(empty.search("anything", 0).is_empty());
}

// ports bm25_test.go: TestEmptyDocumentsAreIndexedButNeverMatch
#[test]
fn empty_documents_are_indexed_but_never_match() {
    let ix = Index::new(
        &[Document::new("blank", ""), Document::new("real", "content")],
        Options::default(),
    );
    assert_eq!(ix.len(), 2, "an empty document is still a document");
    assert!(ix.search("content", 0).iter().all(|r| r.id != "blank"));
}

// ports bm25_test.go: TestSimpleTokenise
#[test]
fn simple_tokenise_golden() {
    let got = simple_tokenise("ERR-4021: Widget v2 failed, twice!");
    assert_eq!(got, ["err", "4021", "widget", "v2", "failed", "twice"]);
    assert!(simple_tokenise("").is_empty());
}

// Go's unicode tables, not Rust's: Rust's Alphabetic admits combining marks
// and letter numbers that Go's IsLetter does not, its is_numeric admits more
// than Nd, and its to_lowercase maps İ to two runes where Go's ToLower maps it
// to one. Pinned against Go 1.27's SimpleTokenise output.
#[test]
fn simple_tokenise_follows_go_unicode() {
    let cases: &[(&str, &[&str])] = &[
        ("İstanbul", &["istanbul"]),
        ("ΣΑΣ", &["σασ"]),
        ("le café naïve über", &["le", "café", "naïve", "über"]),
        ("日本語 テスト", &["日本語", "テスト"]),
        ("Ω ß", &["ω", "ß"]),
        ("a\u{0345}b", &["a", "b"]), // a combining mark is not a letter
        ("x\u{2160}y", &["x", "y"]), // ROMAN NUMERAL ONE is Nl, not Nd
        ("v\u{0661}2", &["v\u{0661}2"]), // ARABIC-INDIC DIGIT ONE is Nd
        ("ǅemal", &["ǆemal"]),       // a title-case letter lowers to one rune
        ("\u{1d7d8}", &["\u{1d7d8}"]), // MATHEMATICAL DOUBLE-STRUCK DIGIT ZERO
        ("\u{212a}", &["k"]),        // KELVIN SIGN lowers to ASCII k
    ];
    for (input, want) in cases {
        assert_eq!(simple_tokenise(input), *want, "{input:?}");
    }
}

// ports bm25_test.go: TestExactIdentifiersAreDistinguished
#[test]
fn exact_identifiers_are_distinguished() {
    let docs = [
        Document::new("4021", "ERR-4021 disk controller timeout"),
        Document::new("4022", "ERR-4022 network controller timeout"),
    ];
    let ix = Index::new(&docs, Options::default());
    let got = ix.search("ERR-4022", 1);
    assert!(!got.is_empty());
    assert_eq!(got[0].id, "4022");
}

// ports bm25_test.go: TestStopwordsAreRemovedFromBothSides
#[test]
fn stopwords_are_removed_from_both_sides() {
    let ix = Index::new(
        &corpus(),
        Options {
            stopwords: stop(&["the", "on"]),
            ..Options::default()
        },
    );
    assert!(
        ix.search("the", 0).is_empty(),
        "a stopword query returned hits"
    );
    assert!(ix.term_id("the").is_none(), "a stopword was indexed");
    assert!(
        !ix.search("cat", 0).is_empty(),
        "stopwords broke ordinary search"
    );
}

// ports bm25_test.go: TestCustomTokeniserAppliesToQueriesToo
#[test]
fn custom_tokeniser_applies_to_queries_too() {
    let ix = Index::new(
        &[Document::new("x", "hello world")],
        Options {
            tokenise: Some(upper_fields()),
            ..Options::default()
        },
    );
    let got = ix.search("hello", 0);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].id, "x");
}

// ports bm25_test.go: TestInvalidOptionsFallBackToDefaults
#[test]
fn invalid_options_fall_back_to_defaults() {
    for (k1, b) in [(-1.0, 0.0), (0.0, 0.0), (0.0, -0.5), (0.0, 1.5), (0.0, 0.0)] {
        let ix = Index::new(
            &corpus(),
            Options {
                k1,
                b,
                ..Options::default()
            },
        );
        assert!(ix.k1() > 0.0);
        assert!((0.0..=1.0).contains(&ix.b()));
        assert!(!ix.search("cat", 1).is_empty());
    }
}

// ports bm25_test.go: TestRepeatedTermsSaturate
#[test]
fn repeated_terms_saturate() {
    let docs = [
        Document::new("one", format!("widget {}", "pad ".repeat(9))),
        Document::new("ten", "widget ".repeat(10)),
    ];
    let ix = Index::new(&docs, Options::default());
    let got = ix.search("widget", 0);
    assert_eq!(got.len(), 2);
    let one = got.iter().find(|r| r.id == "one").map_or(0.0, |r| r.score);
    let ten = got.iter().find(|r| r.id == "ten").map_or(0.0, |r| r.score);
    assert!(ten > one, "ten={ten} one={one}");
    assert!(ten <= 10.0 * one, "saturation is not happening");
}

// ports bm25_test.go: TestZeroIndexIsEmpty
#[test]
fn zero_index_is_empty() {
    let ix = Index::default();
    assert!(ix.search("anything at all", 5).is_empty());
    assert_eq!(ix.len(), 0);
}

// ports example_test.go: Example
#[test]
fn example() {
    let docs = [
        Document::new(
            "kb-1",
            "Payment failed with ERR-4021: card declined by issuer",
        ),
        Document::new(
            "kb-2",
            "ERR-4022 means the payment gateway timed out; retry later",
        ),
        Document::new("kb-3", "How to update the card on file for a subscription"),
        Document::new("kb-4", "Shipping times for international orders"),
    ];
    let ix = Index::new(&docs, Options::default());
    let out: Vec<String> = ix
        .search("err-4021 card declined", 2)
        .iter()
        .map(|r| format!("{} {:.3}", r.id, r.score))
        .collect();
    assert_eq!(out, ["kb-1 3.705", "kb-2 0.646"]);
}

// ports example_test.go: ExampleIndex_Search
#[test]
fn example_index_search() {
    let ix = Index::new(
        &[
            Document::new("a", "sensor offline after firmware update"),
            Document::new("b", "firmware update schedule for gateways"),
            Document::new("c", "battery replacement for outdoor sensor units"),
        ],
        Options::default(),
    );
    let top = &ix.search("sensor firmware", 1)[0];
    let mut terms: Vec<String> = top
        .terms
        .iter()
        .map(|(t, c)| format!("  {t} {c:.3}"))
        .collect();
    terms.sort();
    assert_eq!(top.id, "a");
    assert_eq!(terms, ["  firmware 0.482", "  sensor 0.482"]);
}

// The default tokeniser handed in explicitly takes the general path; it must
// still be the same function.
#[test]
fn explicit_simple_tokeniser_is_accepted() {
    let ix = Index::new(
        &corpus(),
        Options {
            tokenise: Some(Arc::new(simple_tokenise)),
            ..Options::default()
        },
    );
    assert!(!ix.search("cat", 0).is_empty());
}
