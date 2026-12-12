// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Ports flatpostings_test.go: the one-pass build with counting-sort postings
//! must be indistinguishable from the reference build -- same ranking, same
//! scores to the bit -- over corpora chosen to hit every edge the layout could
//! get wrong.

use std::collections::HashMap;

use crate::testutil::{Rng, docs_of, reference_index, same_as_reference, stop, upper_fields};
use crate::{Document, Index, Options, hash_bytes};

fn optsets() -> Vec<(&'static str, Options)> {
    vec![
        ("defaults", Options::default()),
        (
            "no length norm",
            Options {
                no_length_norm: true,
                ..Options::default()
            },
        ),
        (
            "k1 and b set",
            Options {
                k1: 2.5,
                b: 0.3,
                ..Options::default()
            },
        ),
        (
            "stopwords",
            Options {
                stopwords: stop(&["alpha", "the", "café"]),
                ..Options::default()
            },
        ),
        (
            "custom tokeniser",
            Options {
                tokenise: Some(upper_fields()),
                ..Options::default()
            },
        ),
        (
            "custom tokeniser and stopwords",
            Options {
                tokenise: Some(upper_fields()),
                stopwords: stop(&["ALPHA"]),
                ..Options::default()
            },
        ),
    ]
}

// ports flatpostings_test.go: TestIndexFlatPostingsAgreesOnEdgeCasesXYZ
#[test]
fn flat_postings_agrees_on_edge_cases() {
    let long = "alpha beta gamma ".repeat(2000).trim().to_string();
    let cases: Vec<(&str, Vec<Document>, Vec<&str>)> = vec![
        ("empty corpus", vec![], vec!["alpha", ""]),
        ("empty corpus, not nil", Vec::new(), vec!["alpha"]),
        ("one empty document", docs_of(&[""]), vec!["", "alpha"]),
        ("all documents empty", docs_of(&["", "", ""]), vec!["alpha"]),
        (
            "empty among real",
            docs_of(&["alpha", "", "beta", ""]),
            vec!["alpha", "beta"],
        ),
        (
            "document of separators only",
            docs_of(&["   !!! ---", "alpha"]),
            vec!["alpha", "!!!"],
        ),
        (
            "single term documents",
            docs_of(&["alpha", "beta", "gamma"]),
            vec!["alpha", "beta", "delta"],
        ),
        (
            "one term, every document",
            docs_of(&["alpha", "alpha", "alpha", "alpha"]),
            vec!["alpha"],
        ),
        (
            "one term, exactly one document",
            docs_of(&["alpha", "beta", "beta", "beta"]),
            vec!["alpha", "beta"],
        ),
        (
            "term in half the corpus",
            docs_of(&["alpha x", "alpha y", "beta x", "beta y"]),
            vec!["alpha", "x"],
        ),
        (
            "duplicate identical documents",
            docs_of(&["alpha beta", "alpha beta", "alpha beta"]),
            vec!["alpha beta"],
        ),
        (
            "very long document",
            docs_of(&[&long, "alpha"]),
            vec!["alpha", "gamma"],
        ),
        (
            "repeated term in one document",
            docs_of(&["alpha alpha alpha alpha alpha", "alpha"]),
            vec!["alpha"],
        ),
        (
            "terms differing only by case",
            docs_of(&["Alpha ALPHA alpha aLpHa", "BETA beta"]),
            vec!["alpha", "ALPHA", "Beta"],
        ),
        (
            "case in the query only",
            docs_of(&["alpha beta"]),
            vec!["ALPHA", "Beta BETA"],
        ),
        (
            "non-ASCII documents",
            docs_of(&["le café naïve über", "日本語 テスト", "Ω ß İstanbul"]),
            vec!["café", "日本語", "ß"],
        ),
        (
            "ASCII and non-ASCII mixed",
            docs_of(&["the quick brown fox", "le café naïve", "quick café"]),
            vec!["quick", "café", "quick café"],
        ),
        (
            "non-ASCII after ASCII in one document",
            docs_of(&["hello wörld hello", "hello"]),
            vec!["hello", "wörld"],
        ),
        (
            "non-ASCII first in one document",
            docs_of(&["ürsula hello hello", "hello"]),
            vec!["hello", "ürsula"],
        ),
        (
            "non-ASCII separator run",
            docs_of(&["alpha — beta", "alpha"]),
            vec!["alpha", "beta"],
        ),
        (
            "digits and identifiers",
            docs_of(&["ERR-4021 v2 999", "ERR-4022 v2"]),
            vec!["err 4021", "v2", "4022"],
        ),
        (
            "duplicate document IDs",
            vec![
                Document::new("same", "alpha"),
                Document::new("same", "alpha beta"),
            ],
            vec!["alpha", "beta"],
        ),
        (
            "empty document ID",
            vec![Document::new("", "alpha"), Document::new("z", "alpha")],
            vec!["alpha"],
        ),
    ];
    for (name, docs, queries) in &cases {
        for (oname, opts) in optsets() {
            same_as_reference(&format!("{name} / {oname}"), docs, &opts, queries);
        }
    }
}

// ports flatpostings_test.go: TestIndexFlatPostingsEmptyVocabularyXYZ
#[test]
fn flat_postings_empty_vocabulary() {
    let opts = Options {
        stopwords: stop(&["alpha", "beta"]),
        ..Options::default()
    };
    let docs = docs_of(&["alpha beta", "beta alpha alpha"]);
    let ix = Index::new(&docs, opts.clone());
    assert_eq!(ix.len(), 2);
    for (i, n) in ix.lengths().iter().enumerate() {
        assert_eq!(*n, 0, "document {i}: every term is a stopword");
    }
    assert_eq!(ix.avg_len(), 0.0);
    assert!(ix.search("alpha beta", 0).is_empty());
    assert!(ix.term_id("alpha").is_none(), "a stopword was indexed");
    same_as_reference("all stopwords", &docs, &opts, &["alpha", "beta", "gamma"]);
}

// ports flatpostings_test.go: TestIndexFlatPostingsSurvivesRehashingXYZ
#[test]
fn flat_postings_survives_rehashing() {
    const TERMS: usize = 5000;
    let wide: Vec<String> = (0..TERMS).map(|i| format!("term{i:06}")).collect();
    let wide = wide.join(" ");
    let docs = docs_of(&[&wide, "term000000 term004999", "term002500 term002500"]);
    let queries = [
        "term000000",
        "term004999",
        "term002500",
        "term000000 term002500 term004999",
    ];
    same_as_reference("wide vocabulary", &docs, &Options::default(), &queries);

    let ix = Index::new(&docs, Options::default());
    assert_eq!(ix.term_ids().len(), TERMS);
    for id in 0..ix.term_count() {
        assert!(
            !ix.postings(id as u32).is_empty(),
            "term id {id} has no postings"
        );
    }
}

// ports flatpostings_test.go: TestIndexFlatPostingsHandlesHashCollisionsXYZ
#[test]
fn flat_postings_handles_hash_collisions() {
    let toks: Vec<String> = (0..400)
        .map(|i| format!("prefix{i:03}sameending"))
        .collect();
    let all = toks.join(" ");
    let docs = docs_of(&[
        &all,
        "prefix000sameending prefix399sameending",
        "prefix200sameending",
    ]);
    same_as_reference(
        "colliding suffixes",
        &docs,
        &Options::default(),
        &[
            "prefix000sameending",
            "prefix200sameending",
            "prefix399sameending",
            "sameending",
        ],
    );
}

// ports flatpostings_test.go: TestIndexFlatPostingsAgreesOnRandomCorporaXYZ
#[test]
fn flat_postings_agrees_on_random_corpora() {
    let mut r = Rng::new(905, 906);
    let words = [
        "alpha",
        "ALPHA",
        "Alpha",
        "beta",
        "gamma",
        "a",
        "1",
        "x9",
        "café",
        "über",
        "日本語",
        "err-4021",
        "the",
        "longertokenthaneightbytes",
        "longertokenthateightbytes",
        "",
        "   ",
        "!!!",
    ];
    for i in 0..2000 {
        let n = r.n(8);
        let docs: Vec<Document> = (0..n)
            .map(|j| {
                let w = r.n(10);
                let parts: Vec<&str> = (0..w).map(|_| words[r.n(words.len())]).collect();
                Document::new(format!("d{j}"), parts.join(" "))
            })
            .collect();
        let q1 = words[r.n(words.len())].to_string();
        let q2 = format!("{} {}", words[r.n(words.len())], words[r.n(words.len())]);
        let mut opts = Options::default();
        match r.n(4) {
            1 => opts.no_length_norm = true,
            2 => opts.stopwords = stop(&["alpha", "the"]),
            3 => {
                opts.k1 = 0.5 + r.f64() * 2.0;
                opts.b = 0.1 + r.f64() * 0.8;
            }
            _ => {}
        }
        same_as_reference(&format!("random corpus {i}"), &docs, &opts, &[&q1, &q2]);
    }
}

// ports flatpostings_test.go: TestIndexFlatPostingsQuickAgreesWithReferenceXYZ
// (testing/quick becomes generated arbitrary strings; Rust strings cannot hold
// the invalid UTF-8 quick also generates).
#[test]
fn flat_postings_quick_agrees_with_reference() {
    let mut r = Rng::new(1, 2);
    for _ in 0..2000 {
        let n = r.n(25);
        let docs: Vec<Document> = (0..n)
            .map(|i| Document::new(format!("d{i}"), r.any_string(20)))
            .collect();
        let q = r.any_string(10);
        for opts in [
            Options::default(),
            Options {
                no_length_norm: true,
                ..Options::default()
            },
            Options {
                stopwords: stop(&["a"]),
                ..Options::default()
            },
        ] {
            let got = Index::new(&docs, opts.clone());
            let want = reference_index(&docs, &opts);
            assert_eq!(got.term_ids().len(), want.term_ids().len());
            assert_eq!(got.lengths(), want.lengths());
            let gids = got.term_ids();
            for (term, wid) in want.term_ids() {
                let gid = gids[&term];
                assert_eq!(got.postings(gid), want.postings(wid));
            }
            let a = got.search(&q, 5);
            let b = want.search(&q, 5);
            assert_eq!(a.len(), b.len());
            for (x, y) in a.iter().zip(&b) {
                assert_eq!(x.id, y.id);
                assert_eq!(x.score.to_bits(), y.score.to_bits());
            }
        }
    }
}

// ports flatpostings_test.go: TestIndexFlatPostingsHashRoutesAgreeXYZ
#[test]
fn flat_postings_hash_routes_agree() {
    for s in [
        "",
        "a",
        "alpha",
        "term0001",
        "eightbyt",
        "ninebytes",
        "longertokenthaneightbytes",
        "0",
        "9999999999999999",
    ] {
        let mut h = 0u64;
        for &c in s.as_bytes() {
            h = h.rotate_left(8) ^ u64::from(c);
        }
        assert_eq!(hash_bytes(s.as_bytes()), h, "hash of {s:?}");
    }

    // No two tokens of eight bytes or fewer may share a hash at all.
    let mut seen: HashMap<u64, String> = HashMap::new();
    fn walk(prefix: String, depth: u32, seen: &mut HashMap<u64, String>) {
        let h = hash_bytes(prefix.as_bytes());
        if let Some(other) = seen.get(&h) {
            assert_eq!(other, &prefix, "{other:?} and {prefix:?} share hash {h:#x}");
        }
        seen.insert(h, prefix.clone());
        if depth == 0 {
            return;
        }
        for c in "aAz09_- ".chars() {
            walk(format!("{prefix}{c}"), depth - 1, seen);
        }
    }
    walk(String::new(), 5, &mut seen);

    // The same token reached through scan_ascii and through add_tokens must
    // come back as one id, not two.
    let ix = Index::new(
        &[
            Document::new("ascii", "shared alpha"),
            Document::new("unicode", "shared café"),
        ],
        Options::default(),
    );
    let id = ix.term_id("shared").expect("term indexed by neither route");
    assert_eq!(
        ix.postings(id).len(),
        2,
        "the two tokenising routes disagreed"
    );
}
